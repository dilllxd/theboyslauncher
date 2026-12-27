//! Microsoft returns the browser to a loopback listener. A browser may open
//! speculative connections before it sends the real redirect.
use anyhow::Result;
use shared::{MicrosoftAuthCallback, MicrosoftAuthStart, MicrosoftTokenExchangePlan};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

async fn accept(listener: Option<&TcpListener>) -> std::io::Result<TcpStream> {
    match listener {
        Some(listener) => listener.accept().await.map(|(stream, _)| stream),
        None => std::future::pending().await,
    }
}

async fn request_path(input: impl AsyncRead + Unpin) -> Option<String> {
    let mut line = String::new();
    BufReader::new(input.take(8192))
        .read_line(&mut line)
        .await
        .ok()?;
    let request = line.strip_suffix("\r\n")?.strip_prefix("GET ")?;
    let (path, version) = request.split_once(' ')?;
    (path.starts_with("/?") && matches!(version, "HTTP/1.0" | "HTTP/1.1")).then(|| path.to_owned())
}

pub(super) async fn receive(
    v4: Option<&TcpListener>,
    v6: Option<&TcpListener>,
    flow: &MicrosoftAuthStart,
) -> Result<MicrosoftTokenExchangePlan> {
    loop {
        let mut stream = tokio::select! {
            r = accept(v4) => r?,
            r = accept(v6) => r?,
        };
        let Ok(path) = timeout(Duration::from_secs(5), request_path(&mut stream)).await else {
            continue;
        };
        let result = path.map(|path| {
            launcher_core::plan_microsoft_token_exchange(MicrosoftAuthCallback {
                callback_url: format!("http://localhost:53682{path}"),
                expected_state: flow.state.clone(),
                code_verifier: flow.code_verifier.clone(),
                client_id: flow.client_id.clone(),
            })
        });
        let (outcome, status, body) = match result {
            Some(Ok(plan)) => (
                Some(Ok(plan)),
                "200 OK",
                "You can return to TheBoysLauncher to finish signing in.",
            ),
            Some(Err(error)) if error.is::<launcher_core::MicrosoftSignInCancelled>() => (
                Some(Err(error)),
                "200 OK",
                "Sign-in cancelled. You can return to TheBoysLauncher.",
            ),
            _ => (
                None,
                "400 Bad Request",
                "Return to TheBoysLauncher and try signing in again.",
            ),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n{body}",
            body.len()
        );
        // Closing the browser tab must not invalidate a verified redirect.
        let _ = stream.write_all(response.as_bytes()).await;
        if let Some(result) = outcome {
            return result;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_a_split_request_but_rejects_truncated_or_oversized_lines() {
        let (mut writer, reader) = tokio::io::duplex(4);
        let (sent, path) = tokio::join!(
            writer.write_all(b"GET /?code=abc HTTP/1.1\r\n"),
            request_path(reader)
        );
        sent.unwrap();
        assert_eq!(path.as_deref(), Some("/?code=abc"));
        assert_eq!(request_path(&b"GET /?code=abc HTTP/1.1"[..]).await, None);
        let long = format!("GET /?code={} HTTP/1.1\r\n", "a".repeat(8192));
        assert_eq!(request_path(long.as_bytes()).await, None);
    }

    #[tokio::test]
    async fn only_a_matching_denial_ends_the_sign_in_attempt() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let flow = launcher_core::start_microsoft_auth_flow("test-client").unwrap();
        let browser = async {
            for (state, status) in [("wrong", "400"), (flow.state.as_str(), "200")] {
                let mut socket = TcpStream::connect(addr).await.unwrap();
                let request = format!("GET /?error=access_denied&error_description=private-detail&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n");
                socket.write_all(request.as_bytes()).await.unwrap();
                let mut reply = String::new();
                socket.read_to_string(&mut reply).await.unwrap();
                assert!(reply.starts_with(&format!("HTTP/1.1 {status}")));
                assert!(!reply.contains("private-detail"));
            }
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(receive(Some(&listener), None, &flow), browser)
        })
        .await
        .unwrap();
        let error = result.unwrap_err();
        assert!(error.is::<launcher_core::MicrosoftSignInCancelled>());
        assert!(!error.to_string().contains("private-detail"));
    }

    #[tokio::test]
    async fn ignores_unrelated_connections_and_replies_without_echoing_codes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let flow = launcher_core::start_microsoft_auth_flow("test-client").unwrap();
        let browser = async {
            drop(TcpStream::connect(addr).await.unwrap());
            for (state, status) in [("wrong", "400"), (flow.state.as_str(), "200")] {
                let mut socket = TcpStream::connect(addr).await.unwrap();
                let request = format!(
                    "GET /?code=test-secret&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
                );
                socket.write_all(request.as_bytes()).await.unwrap();
                let mut reply = String::new();
                socket.read_to_string(&mut reply).await.unwrap();
                let (head, body) = reply.split_once("\r\n\r\n").unwrap();
                assert!(head.starts_with(&format!("HTTP/1.1 {status}")));
                assert!(head.contains(&format!("Content-Length: {}", body.len())));
                assert!(!reply.contains("test-secret"));
            }
        };
        let (plan, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(receive(Some(&listener), None, &flow), browser)
        })
        .await
        .unwrap();
        assert!(plan.is_ok());
    }
}
