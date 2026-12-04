//! Sends one Provider HTTP attempt without applying retry policy.

use tokio_util::sync::CancellationToken;

use crate::{Error, Result};

use super::CallRecorder;

#[derive(Debug)]
pub(crate) enum Attempt {
    Response(reqwest::Response),
    Cancelled,
}

pub(crate) async fn send_once<F>(
    label: &str,
    build: F,
    cancellation: &CancellationToken,
    recorder: Option<&CallRecorder>,
) -> Result<Attempt>
where
    F: FnOnce() -> reqwest::RequestBuilder,
{
    let response = tokio::select! {
        _ = cancellation.cancelled() => return Ok(Attempt::Cancelled),
        response = build().send() => response,
    }?;
    if let Some(recorder) = recorder {
        recorder
            .response_headers(response.status().as_u16())
            .await?;
    }
    if response.status().is_success() {
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        if content_type.to_ascii_lowercase().starts_with("text/html") {
            return Err(super::upstream_relay_failure_error(label));
        }
        return Ok(Attempt::Response(response));
    }
    let status = response.status();
    if status == reqwest::StatusCode::PAYLOAD_TOO_LARGE {
        return Err(super::request_too_large_error(label));
    }
    let bytes = tokio::select! {
        _ = cancellation.cancelled() => return Ok(Attempt::Cancelled),
        bytes = response.bytes() => bytes,
    }?;
    let body = String::from_utf8_lossy(&bytes);
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
        if let Some(error) = super::provider_event_error(label, &value) {
            return Err(error);
        }
    }
    if super::is_embedded_http_413(&body) {
        return Err(super::request_too_large_error(label));
    }
    if super::is_html_error_page(&body) {
        return Err(super::upstream_relay_failure_error(label));
    }
    Err(Error::Provider(format!("{label} {status}: {body}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn server(response: &'static [u8]) -> String {
        server_response(response.to_vec()).await
    }

    async fn server_response(response: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 1024];
            let _ = socket.read(&mut request).await;
            socket.write_all(&response).await.unwrap();
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn non_success_status_is_one_failed_attempt() {
        let url =
            server(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\n\r\ndown").await;
        let client = reqwest::Client::new();
        let error = send_once("test", || client.get(&url), &CancellationToken::new(), None)
            .await
            .unwrap_err();
        assert!(
            matches!(error, Error::Provider(message) if message.contains("503") && message.contains("down"))
        );
    }

    #[tokio::test]
    async fn response_body_transport_failure_is_one_failed_attempt() {
        let url =
            server(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 100\r\n\r\nshort").await;
        let client = reqwest::Client::new();
        let error = send_once("test", || client.get(&url), &CancellationToken::new(), None)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Http(_)));
    }

    #[tokio::test]
    async fn request_transport_failure_is_one_failed_attempt() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let url = format!("http://{address}");
        let client = reqwest::Client::new();
        let error = send_once("test", || client.get(&url), &CancellationToken::new(), None)
            .await
            .unwrap_err();
        assert!(matches!(error, Error::Http(_)));
    }

    #[tokio::test]
    async fn http_413_returns_actionable_non_context_error() {
        let url = server(
            b"HTTP/1.1 413 Payload Too Large\r\nContent-Length: 100\r\n\r\nrequest too large",
        )
        .await;
        let client = reqwest::Client::new();
        let error = send_once(
            "Anthropic",
            || client.get(&url),
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_err();

        assert!(matches!(error, Error::Provider(message)
                if message.contains("413")
                    && message.contains(super::super::REQUEST_TOO_LARGE_MARKER)
                    && message.contains("Reduce the number or resolution of images")
                    && !message.contains("payload too large")));
    }

    #[tokio::test]
    async fn embedded_http_413_is_normalized_even_when_relay_returns_gateway_error() {
        let body = r#"{"error":{"message":"HTTP 413: request payload too large; 6 images"}}"#;
        let response = format!(
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let url = server_response(response.into_bytes()).await;
        let client = reqwest::Client::new();
        let error = send_once(
            "Anthropic",
            || client.get(&url),
            &CancellationToken::new(),
            None,
        )
        .await
        .unwrap_err();

        assert!(matches!(error, Error::Provider(message)
                if message.contains("413")
                    && message.contains(super::super::REQUEST_TOO_LARGE_MARKER)
                    && !message.contains("payload too large")));
    }
}
