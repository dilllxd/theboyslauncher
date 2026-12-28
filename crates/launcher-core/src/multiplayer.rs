//! Java Edition server status. Only contact the address the player selected.
//! https://minecraft.wiki/w/Java_Edition_protocol/Server_List_Ping
use anyhow::{ensure, Result};
use hickory_resolver::{
    proto::rr::{rdata::SRV, RData},
    TokioResolver,
};
use serde::Deserialize;
use shared::ServerLaunchTarget;
use std::{net::Ipv6Addr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

pub fn address(server: &ServerLaunchTarget) -> String {
    let host = server.address.trim();
    let mut result = if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if let Some(port) = server.port {
        result.push_str(&format!(":{port}"));
    }
    result
}

pub fn parse(value: &str) -> Result<ServerLaunchTarget> {
    let value = value.trim();
    let (host, port) = if value.parse::<Ipv6Addr>().is_ok() || value.ends_with(']') {
        (value, None)
    } else if let Some((host, port)) = value.rsplit_once(':') {
        ensure!(port.bytes().all(|b| b.is_ascii_digit()), "Invalid port");
        (host, Some(port.parse::<u16>()?))
    } else {
        (value, None)
    };
    if let Some(ip) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        ip.parse::<Ipv6Addr>()?;
    } else if host.parse::<Ipv6Addr>().is_err() {
        ensure!(
            host.strip_suffix('.')
                .unwrap_or(host)
                .split('.')
                .all(|s| !s.is_empty()
                    && s.len() <= 63
                    && !s.starts_with('-')
                    && !s.ends_with('-')
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')),
            "Invalid server name"
        );
    }
    let target = ServerLaunchTarget {
        name: None,
        address: host.into(),
        port,
    };
    crate::server_launch_arguments(&target)?;
    Ok(target)
}

fn varint(mut value: usize, bytes: &mut Vec<u8>) {
    while value >= 128 {
        bytes.push(value as u8 | 128);
        value >>= 7;
    }
    bytes.push(value as u8);
}

fn request(host: &str, port: u16) -> Vec<u8> {
    // Handshake, protocol -1, then only the status request. A pipelined
    // latency ping can produce a pong before a proxy finishes its status reply.
    let mut body = vec![0, 255, 255, 255, 255, 15];
    varint(host.len(), &mut body);
    body.extend_from_slice(host.as_bytes());
    body.extend_from_slice(&port.to_be_bytes());
    body.push(1);
    let mut data = Vec::new();
    varint(body.len(), &mut data);
    data.extend(body);
    data.extend([1, 0]);
    data
}

async fn length(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<usize> {
    let mut length = 0;
    for shift in [0, 7, 14] {
        let b = stream.read_u8().await?;
        length |= ((b & 127) as usize) << shift;
        if b < 128 {
            return Ok(length);
        }
    }
    anyhow::bail!("Invalid status length")
}

#[derive(Deserialize)]
struct Response {
    players: Option<Players>,
}
#[derive(Deserialize)]
struct Players {
    online: Option<u32>,
}

async fn response(mut stream: impl tokio::io::AsyncRead + Unpin) -> Result<Option<u32>> {
    let size = length(&mut stream).await?;
    ensure!((2..=131072).contains(&size), "Invalid status size");
    let mut frame = stream.take(size as u64);
    ensure!(frame.read_u8().await? == 0, "Unexpected status packet");
    let n = length(&mut frame).await?;
    ensure!(n as u64 == frame.limit(), "Invalid status payload");
    let mut data = vec![0; n];
    frame.read_exact(&mut data).await?;
    Ok(serde_json::from_slice::<Response>(&data)?
        .players
        .and_then(|p| p.online))
}

#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("Check the server address")]
    Address,
    #[error("Couldn’t look up the server address")]
    Lookup,
    #[error("Couldn’t connect to the server")]
    Connect,
    #[error("The server didn’t return its status")]
    Status,
    #[error("The server check timed out")]
    Timeout,
}

const DEFAULT_PORT: u16 = 25565;

fn service_name(host: &str, port: u16) -> Option<String> {
    let name = host.trim_end_matches('.');
    (port == DEFAULT_PORT && name.contains('.') && name.parse::<std::net::IpAddr>().is_err())
        .then(|| format!("_minecraft._tcp.{name}."))
}

fn service_target(records: impl Iterator<Item = SRV>) -> Result<Option<(String, u16)>, CheckError> {
    let Some(record) = records.min_by_key(|r| r.priority) else {
        return Ok(None);
    };
    if record.target.is_root() || record.port == 0 {
        return Err(CheckError::Lookup);
    }
    Ok(Some((record.target.to_ascii(), record.port)))
}

async fn endpoint(host: &str, port: u16) -> Result<(String, u16), CheckError> {
    let direct = (host.to_owned(), port);
    let Some(name) = service_name(host, port) else {
        return Ok(direct);
    };
    let resolver = TokioResolver::builder_tokio()
        .and_then(|b| b.build())
        .map_err(|_| CheckError::Lookup)?;
    let lookup = match resolver.srv_lookup(name).await {
        Ok(records) => records,
        Err(e) if e.is_no_records_found() => return Ok(direct),
        Err(_) => return Err(CheckError::Lookup),
    };
    let records = lookup.answers().iter().filter_map(|r| match &r.data {
        RData::SRV(srv) => Some(srv.clone()),
        _ => None,
    });
    Ok(service_target(records)?.unwrap_or(direct))
}

/// A successful response can omit the player count. Never retain the MOTD,
/// sample player names or arbitrary server-supplied text.
pub async fn online_players(server: &ServerLaunchTarget) -> Result<Option<u32>, CheckError> {
    let target = parse(&address(server)).map_err(|_| CheckError::Address)?;
    let host = target.address.trim_matches(['[', ']']);
    let port = target.port.unwrap_or(DEFAULT_PORT);
    tokio::time::timeout(Duration::from_secs(4), async {
        // SRV selects the TCP destination only. Keep the original virtual
        // host in the handshake and never rewrite the saved Quick Join address.
        let destination = endpoint(host, port).await?;
        let mut stream = TcpStream::connect(destination)
            .await
            .map_err(|_| CheckError::Connect)?;
        stream
            .write_all(&request(host, port))
            .await
            .map_err(|_| CheckError::Connect)?;
        response(stream).await.map_err(|_| CheckError::Status)
    })
    .await
    .map_err(|_| CheckError::Timeout)?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn server_addresses() {
        for host in [
            "play.example.com",
            "localhost:25565",
            "[::1]:123",
            "127.0.0.1",
        ] {
            assert_eq!(address(&parse(host).unwrap()), host);
        }
        assert_eq!(address(&parse("::1").unwrap()), "[::1]");
        for bad in [
            "",
            "a:0",
            "host:65536",
            "a:2:3",
            "--demo",
            "[bad]",
            "a:b",
            "user@host",
            "https://x",
            "x..y",
            "x..",
            "host:",
            "a b",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn minecraft_service_lookup_preserves_explicit_ports_and_local_addresses() {
        assert_eq!(
            service_name("play.example.org.", DEFAULT_PORT).as_deref(),
            Some("_minecraft._tcp.play.example.org.")
        );
        assert_eq!(service_name("play.example.org", 25566), None);
        for host in ["localhost", "127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert_eq!(service_name(host, DEFAULT_PORT), None);
        }
    }

    #[test]
    fn choose_preferred_service_and_respect_unavailable_records() {
        let backup = SRV::new(10, 0, 1234, "backup.example.org.".parse().unwrap());
        let primary = SRV::new(0, 0, 3210, "primary.example.org.".parse().unwrap());
        assert_eq!(
            service_target([backup, primary].into_iter()).unwrap(),
            Some(("primary.example.org.".into(), 3210))
        );
        assert_eq!(service_target(std::iter::empty()).unwrap(), None);
        let disabled = SRV::new(0, 0, 0, ".".parse().unwrap());
        assert!(service_target(std::iter::once(disabled)).is_err());
    }

    fn frame(raw: &[u8]) -> Vec<u8> {
        let mut json = vec![0];
        varint(raw.len(), &mut json);
        json.extend(raw);
        let mut out = vec![];
        varint(json.len(), &mut out);
        out.extend(json);
        out
    }
    #[tokio::test]
    async fn local_server_returns_only_count() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target = parse(&listener.local_addr().unwrap().to_string()).unwrap();
        let port = target.port.unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 22];
            stream.read_exact(&mut bytes).await.unwrap();
            assert_eq!(&bytes[..8], &[19, 0, 255, 255, 255, 255, 15, 9]);
            assert_eq!(&bytes[8..17], b"127.0.0.1");
            assert_eq!(&bytes[17..19], &port.to_be_bytes());
            assert_eq!(&bytes[19..], &[1, 1, 0]);
            assert_eq!(request("127.0.0.1", port), bytes);
            stream
                .write_all(&frame(
                    br#"{"players":{"online":7},"description":"ignored"}"#,
                ))
                .await
                .unwrap();
        });
        assert_eq!(online_players(&target).await.unwrap(), Some(7));
        server.await.unwrap();
    }
    #[tokio::test]
    async fn hidden_counts_and_invalid_frames() {
        assert_eq!(response(frame(b"{}").as_slice()).await.unwrap(), None);
        for bad in [
            &[128, 128, 128][..],
            &[255, 255, 127],
            &[2, 1, 0],
            &[3, 0, 7, 0],
            &[3, 0, 1],
        ] {
            assert!(response(bad).await.is_err());
        }
    }
}
