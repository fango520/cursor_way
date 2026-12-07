//! Selects local handling or the configured official Cursor upstream.
use std::time::Instant;

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::Extension,
    http::{header, Request, Response},
};

use crate::local_app::{CursorCaptureDiagnostics, CursorCaptureFields, CursorCaptureStage};
use crate::Result;

const CURSOR_UPSTREAM: &str = "https://api2.cursor.sh";
pub const UPSTREAM_URL_HEADER: &str = "x-server-upstream-url";
pub const CAPTURE_REQUEST_ID_HEADER: &str = "x-server-capture-request-id";

#[derive(Clone)]
pub struct CursorProxy {
    clients: crate::network::NetworkClients,
    capture: CursorCaptureDiagnostics,
    upstream: String,
}

pub struct BufferedResponse {
    pub status: axum::http::StatusCode,
    pub headers: axum::http::HeaderMap,
    pub body: Bytes,
}

impl BufferedResponse {
    pub fn into_response(self) -> Response<Body> {
        let body = self.body.clone();
        self.with_body(body)
    }

    pub fn with_body(mut self, body: Bytes) -> Response<Body> {
        self.headers.insert(
            header::CONTENT_LENGTH,
            body.len()
                .to_string()
                .parse()
                .expect("body length is always a valid header value"),
        );
        let mut response = Response::new(Body::from(body));
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers;
        response
    }
}

impl CursorProxy {
    pub fn cursor(
        clients: crate::network::NetworkClients,
        capture: CursorCaptureDiagnostics,
    ) -> Self {
        Self {
            clients,
            capture,
            upstream: CURSOR_UPSTREAM.into(),
        }
    }

    async fn client(&self) -> Result<reqwest::Client> {
        self.clients.cursor_client().await
    }
}

pub async fn forward(
    Extension(proxy): Extension<CursorProxy>,
    request: Request<Body>,
) -> Result<Response<Body>> {
    forward_request(&proxy, request, None).await
}

pub(crate) async fn forward_to_service(
    proxy: &CursorProxy,
    request: Request<Body>,
    service_url: &str,
) -> Result<Response<Body>> {
    forward_request(proxy, request, Some(service_url)).await
}

async fn forward_request(
    proxy: &CursorProxy,
    request: Request<Body>,
    service_url: Option<&str>,
) -> Result<Response<Body>> {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |value| value.as_str())
        .to_owned();
    let safe_path = capture_path(&path);
    let request_id = capture_request_id(&parts.headers);
    let url = match service_url {
        Some(service_url) => format!("{}{}", service_url.trim_end_matches('/'), path),
        None => upstream_url(&parts.headers, &proxy.upstream, &path)?,
    };

    let mut headers = parts.headers;
    headers.remove(UPSTREAM_URL_HEADER);
    headers.remove(CAPTURE_REQUEST_ID_HEADER);
    headers.remove(header::HOST);
    remove_hop_by_hop_headers(&mut headers);

    let upstream_host = reqwest::Url::parse(&url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    let route = if service_url.is_some() {
        "internal_service"
    } else {
        "cursor_upstream"
    };
    let capture_fields = CursorCaptureFields {
        request_id: request_id.as_deref(),
        host: upstream_host.as_deref(),
        method: Some(parts.method.as_str()),
        path: Some(safe_path),
        route: Some(route),
        ..Default::default()
    };
    proxy
        .capture
        .record(CursorCaptureStage::BackendForwardStarted, capture_fields);

    let client = match proxy.client().await {
        Ok(client) => client,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    detail: Some("client_configuration"),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            return Err(error);
        }
    };
    let upstream = client
        .request(parts.method.clone(), url)
        .headers(headers)
        .body(reqwest::Body::wrap_stream(body.into_data_stream()))
        .send()
        .await;

    let upstream = match upstream {
        Ok(response) => response,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    detail: Some(reqwest_error_detail(&error)),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            tracing::error!(
                method = %parts.method,
                path,
                elapsed_ms = started.elapsed().as_millis(),
                %error,
                "Cursor upstream request failed"
            );
            return Err(error.into());
        }
    };

    let status = upstream.status();
    proxy.capture.record(
        CursorCaptureStage::BackendResponse,
        CursorCaptureFields {
            status: Some(status.as_u16()),
            elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
            ..capture_fields
        },
    );
    let mut response_headers = upstream.headers().clone();
    remove_hop_by_hop_headers(&mut response_headers);
    let mut response = Response::new(Body::from_stream(upstream.bytes_stream()));
    *response.status_mut() = status;
    *response.headers_mut() = response_headers;

    tracing::info!(
        method = %parts.method,
        path,
        %status,
        elapsed_ms = started.elapsed().as_millis(),
        "forwarded Cursor backend request"
    );
    Ok(response)
}

pub async fn forward_buffered(
    proxy: &CursorProxy,
    request: Request<Body>,
) -> Result<BufferedResponse> {
    let started = Instant::now();
    let (parts, body) = request.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |value| value.as_str());
    let safe_path = capture_path(path);
    let request_id = capture_request_id(&parts.headers);
    let url = upstream_url(&parts.headers, &proxy.upstream, path)?;
    let upstream_host = reqwest::Url::parse(&url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned));
    let capture_fields = CursorCaptureFields {
        request_id: request_id.as_deref(),
        host: upstream_host.as_deref(),
        method: Some(parts.method.as_str()),
        path: Some(safe_path),
        route: Some("cursor_upstream"),
        ..Default::default()
    };
    let mut headers = parts.headers;
    headers.remove(UPSTREAM_URL_HEADER);
    headers.remove(CAPTURE_REQUEST_ID_HEADER);
    headers.remove(header::HOST);
    remove_hop_by_hop_headers(&mut headers);
    headers.insert(
        "connect-accept-encoding",
        axum::http::HeaderValue::from_static("identity"),
    );
    headers.insert(
        header::ACCEPT_ENCODING,
        axum::http::HeaderValue::from_static("identity"),
    );
    let body = match to_bytes(body, usize::MAX).await {
        Ok(body) => body,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    detail: Some("request_body_read"),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            return Err(crate::Error::Protocol(format!(
                "cannot read request body: {error}"
            )));
        }
    };
    proxy
        .capture
        .record(CursorCaptureStage::BackendForwardStarted, capture_fields);
    let client = match proxy.client().await {
        Ok(client) => client,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    detail: Some("client_configuration"),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            return Err(error);
        }
    };
    let upstream = client
        .request(parts.method.clone(), url)
        .headers(headers)
        .body(body)
        .send()
        .await;
    let upstream = match upstream {
        Ok(upstream) => upstream,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    detail: Some(reqwest_error_detail(&error)),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            return Err(error.into());
        }
    };
    let status = upstream.status();
    let mut headers = upstream.headers().clone();
    remove_hop_by_hop_headers(&mut headers);
    let body = match upstream.bytes().await {
        Ok(body) => body,
        Err(error) => {
            proxy.capture.record(
                CursorCaptureStage::BackendError,
                CursorCaptureFields {
                    status: Some(status.as_u16()),
                    detail: Some("response_body_read"),
                    elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
                    ..capture_fields
                },
            );
            return Err(error.into());
        }
    };
    proxy.capture.record(
        CursorCaptureStage::BackendResponse,
        CursorCaptureFields {
            status: Some(status.as_u16()),
            elapsed_ms: Some(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64),
            ..capture_fields
        },
    );
    Ok(BufferedResponse {
        status,
        headers,
        body,
    })
}

fn upstream_url(headers: &axum::http::HeaderMap, fallback: &str, path: &str) -> Result<String> {
    let Some(value) = headers.get(UPSTREAM_URL_HEADER) else {
        return Ok(format!("{fallback}{path}"));
    };
    let value = value
        .to_str()
        .map_err(|error| crate::Error::Protocol(format!("invalid upstream URL header: {error}")))?;
    let url = reqwest::Url::parse(value)
        .map_err(|error| crate::Error::Protocol(format!("invalid upstream URL: {error}")))?;
    let host = url.host_str().unwrap_or_default();
    if url.scheme() != "https" || !crate::local_app::proxy_host_allowed(host) {
        return Err(crate::Error::Protocol(
            "upstream URL must target a Cursor HTTPS host".into(),
        ));
    }
    Ok(url.into())
}

fn capture_path(path_and_query: &str) -> &str {
    path_and_query.split('?').next().unwrap_or("/")
}

fn capture_request_id(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get(CAPTURE_REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

fn reqwest_error_detail(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_body() {
        "request_body_read"
    } else if error.is_request() {
        "request"
    } else {
        "other"
    }
}

fn remove_hop_by_hop_headers(headers: &mut axum::http::HeaderMap) {
    let connection_headers = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for name in connection_headers {
        headers.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
    ] {
        headers.remove(name);
    }
    headers.remove("keep-alive");
}

#[cfg(test)]
mod tests {
    use super::capture_path;

    #[test]
    fn capture_path_omits_query_parameters() {
        assert_eq!(
            capture_path("/agent.v1.AgentService/RunSSE?token=private"),
            "/agent.v1.AgentService/RunSSE"
        );
    }
}
