//! Small cached resources. Limit the bytes actually read, even without Content-Length.
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    path::Path,
};

pub fn read(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

pub async fn body(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>> {
    ensure!(response.status().is_success(), "Couldn't retrieve the file");
    ensure!(
        response.content_length().is_none_or(|n| n <= limit as u64),
        "File too large"
    );
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(chunk.len() <= limit - bytes.len(), "File too large");
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile> {
    let dir = path.parent().context("Missing destination folder")?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    Ok(tmp)
}

pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    stage(path, bytes)?.persist(path).map_err(|err| err.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn chunked_body_cannot_bypass_the_cache_limit() -> Result<()> {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", socket.local_addr()?);
        let server = tokio::spawn(async move {
            let (mut peer, _) = socket.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(peer.read_u8().await.unwrap());
            }
            peer.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").await.unwrap();
        });
        let response = reqwest::Client::builder()
            .no_proxy()
            .build()?
            .get(url)
            .send()
            .await?;
        assert_eq!(response.content_length(), None);
        assert_eq!(
            body(response, 4).await.unwrap_err().to_string(),
            "File too large"
        );
        server.await?;
        Ok(())
    }
}
