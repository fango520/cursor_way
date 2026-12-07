//! Configures the local application proxy.
use std::{net::SocketAddr, sync::Arc};

use hudsucker::{
    certificate_authority::RcgenAuthority,
    hyper::{Method, Request, Response, StatusCode, Uri},
    rustls::crypto::aws_lc_rs,
    Body, HttpContext, HttpHandler, Proxy, RequestOrResponse,
};
use tokio::{net::TcpListener, task::JoinHandle};
use tokio_util::sync::CancellationToken;

use parking_lot::RwLock;

use crate::{
    api::cursor::proxy::{CAPTURE_REQUEST_ID_HEADER, UPSTREAM_URL_HEADER},
    cursor::services::tab::is_tab_path,
    cursor::TransportRegistry,
    local_app::{CursorCaptureDiagnostics, CursorCaptureFields, CursorCaptureStage},
    store::TabMode,
    Error, Result,
};

use super::{ca::LoadedCa, run_inference_ws};

#[derive(Default)]
pub struct ProxyRuntime {
    url: Option<String>,
    port: Option<u16>,
    stop: Option<CancellationToken>,
    task: Option<JoinHandle<()>>,
}

impl ProxyRuntime {
    pub fn running(&self) -> bool {
        self.task.as_ref().is_some_and(|task| !task.is_finished())
    }
    pub fn url(&self) -> Option<String> {
        self.running().then(|| self.url.clone()).flatten()
    }
    pub fn port(&self) -> Option<u16> {
        if self.running() {
            self.port
        } else {
            None
        }
    }

    pub async fn start(
        &mut self,
        backend: SocketAddr,
        ca: LoadedCa,
        requested_port: u16,
        tab_mode: Arc<RwLock<TabMode>>,
        capture: CursorCaptureDiagnostics,
        registry: TransportRegistry,
    ) -> Result<(String, u16)> {
        if let Some(url) = self.url() {
            return Ok((url, self.port.unwrap_or_default()));
        }
        let listener = bind_proxy_listener(requested_port).await?;
        let address = listener.local_addr()?;
        let stop = CancellationToken::new();
        let shutdown = stop.clone();
        let authority = RcgenAuthority::new(ca.issuer, 1_000, aws_lc_rs::default_provider());
        let proxy = Proxy::builder()
            .with_listener(listener)
            .with_ca(authority)
            .with_rustls_connector(aws_lc_rs::default_provider())
            .with_http_handler(CursorRelay {
                backend,
                tab_mode,
                capture,
                registry,
                shutdown: stop.clone(),
                connect_host: None,
                response_request: None,
            })
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .build()
            .map_err(|error| Error::Store(format!("build Cursor proxy: {error}")))?;
        self.stop = Some(stop);
        self.url = Some(format!("http://{address}"));
        self.port = Some(address.port());
        self.task = Some(tokio::spawn(async move {
            if let Err(error) = proxy.start().await {
                tracing::error!(%error, "Cursor proxy stopped unexpectedly");
            }
        }));
        Ok((self.url.clone().unwrap(), address.port()))
    }

    pub async fn stop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.cancel();
        }
        if let Some(task) = self.task.take() {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(5), task).await;
        }
        self.url = None;
        self.port = None;
    }
}

async fn bind_proxy_listener(requested_port: u16) -> Result<TcpListener> {
    let requested = SocketAddr::from(([127, 0, 0, 1], requested_port));
    match TcpListener::bind(requested).await {
        Ok(listener) => Ok(listener),
        Err(error) if requested_port != 0 => {
            tracing::warn!(%requested, %error, "configured proxy port unavailable; selecting a random port");
            Ok(TcpListener::bind("127.0.0.1:0").await?)
        }
        Err(error) => Err(error.into()),
    }
}

#[derive(Clone)]
struct CursorRelay {
    backend: SocketAddr,
    tab_mode: Arc<RwLock<TabMode>>,
    capture: CursorCaptureDiagnostics,
    registry: TransportRegistry,
    shutdown: CancellationToken,
    connect_host: Option<String>,
    response_request: Option<CapturedRequest>,
}

#[derive(Clone)]
struct CapturedRequest {
    request_id: String,
    host: String,
    method: String,
    path: String,
    route: &'static str,
}

impl HttpHandler for CursorRelay {
    async fn handle_request(
        &mut self,
        _ctx: &HttpContext,
        mut request: Request<Body>,
    ) -> RequestOrResponse {
        let original = request.uri().clone();
        let host = request_host(&request);
        if request.method() == Method::CONNECT {
            if let Some(host) = host.filter(|host| is_cursor_host(host)) {
                self.connect_host = Some(host.to_owned());
                self.capture.record(
                    CursorCaptureStage::ConnectReceived,
                    CursorCaptureFields {
                        host: Some(host),
                        method: Some(Method::CONNECT.as_str()),
                        ..Default::default()
                    },
                );
            }
            return request.into();
        }

        if let Some(host) = host.filter(|host| is_cursor_host(host)) {
            if run_inference_ws::matches(&request) {
                let request_id = uuid::Uuid::new_v4().to_string();
                let host = host.to_owned();
                let capture_fields = CursorCaptureFields {
                    request_id: Some(&request_id),
                    host: Some(&host),
                    method: Some(Method::GET.as_str()),
                    path: Some(run_inference_ws::PATH),
                    route: Some("local_run_inference"),
                    ..Default::default()
                };
                self.capture
                    .record(CursorCaptureStage::DecryptedRequest, capture_fields);
                let response = run_inference_ws::upgrade(
                    &mut request,
                    self.registry.clone(),
                    self.shutdown.clone(),
                    self.capture.clone(),
                    request_id.clone(),
                );
                self.capture.record(
                    CursorCaptureStage::ProxyResponse,
                    CursorCaptureFields {
                        status: Some(response.status().as_u16()),
                        ..capture_fields
                    },
                );
                return response.into();
            }
            let tab_mode = *self.tab_mode.read();
            let route = if should_route_locally(original.path(), tab_mode) {
                "local_backend"
            } else {
                "tab_direct"
            };
            let path = original.path().to_owned();
            let request_id = uuid::Uuid::new_v4().to_string();
            let captured = CapturedRequest {
                request_id: request_id.clone(),
                host: host.to_owned(),
                method: request.method().to_string(),
                path: path.clone(),
                route,
            };
            self.capture.record(
                CursorCaptureStage::DecryptedRequest,
                CursorCaptureFields {
                    request_id: Some(&request_id),
                    host: Some(host),
                    method: Some(request.method().as_str()),
                    path: Some(&path),
                    route: Some(route),
                    ..Default::default()
                },
            );
            if route == "local_backend" {
                request.headers_mut().insert(
                    CAPTURE_REQUEST_ID_HEADER,
                    request_id
                        .parse()
                        .expect("generated UUID is a valid header value"),
                );
                if let Ok(value) = original.to_string().parse() {
                    request.headers_mut().insert(UPSTREAM_URL_HEADER, value);
                }
                if let Some(uri) =
                    local_route_uri(request.method(), &original, self.backend, tab_mode)
                {
                    *request.uri_mut() = uri;
                }
            }
            self.response_request = Some(captured);
        }
        request.into()
    }

    async fn should_intercept_connect(
        &mut self,
        _ctx: &HttpContext,
        request: &Request<Body>,
    ) -> bool {
        let host = request.uri().authority().map(|authority| authority.host());
        let intercept = host.is_some_and(is_cursor_host);
        if let Some(host) = host.filter(|host| is_cursor_host(host)) {
            self.connect_host = Some(host.to_owned());
            self.capture.record(
                CursorCaptureStage::ConnectInterception,
                CursorCaptureFields {
                    host: Some(host),
                    method: Some(Method::CONNECT.as_str()),
                    route: Some("intercepted"),
                    ..Default::default()
                },
            );
        }
        intercept
    }

    async fn should_intercept_tls(
        &mut self,
        _ctx: &HttpContext,
        hello: hudsucker::rustls::server::ClientHello<'_>,
    ) -> bool {
        let sni = hello.server_name();
        let connect_host = self.connect_host.as_deref();
        let cursor_connection =
            connect_host.is_some_and(is_cursor_host) || sni.is_some_and(is_cursor_host);
        let intercept = sni.is_some_and(is_cursor_host);
        if cursor_connection {
            self.capture.record(
                CursorCaptureStage::TlsClientHello,
                CursorCaptureFields {
                    host: sni
                        .filter(|host| is_cursor_host(host))
                        .or(connect_host.filter(|host| is_cursor_host(host))),
                    route: Some(if intercept { "intercepted" } else { "tunneled" }),
                    detail: Some(if sni.is_some() {
                        "sni_received"
                    } else {
                        "sni_missing"
                    }),
                    ..Default::default()
                },
            );
        }
        intercept
    }

    async fn handle_response(
        &mut self,
        _ctx: &HttpContext,
        response: Response<Body>,
    ) -> Response<Body> {
        if let Some(request) = &self.response_request {
            self.capture.record(
                CursorCaptureStage::ProxyResponse,
                CursorCaptureFields {
                    request_id: Some(&request.request_id),
                    host: Some(&request.host),
                    method: Some(&request.method),
                    path: Some(&request.path),
                    route: Some(request.route),
                    status: Some(response.status().as_u16()),
                    ..Default::default()
                },
            );
        }
        response
    }

    async fn handle_error(
        &mut self,
        _ctx: &HttpContext,
        _error: hudsucker::hyper_util::client::legacy::Error,
    ) -> Response<Body> {
        if let Some(request) = &self.response_request {
            self.capture.record(
                CursorCaptureStage::ProxyError,
                CursorCaptureFields {
                    request_id: Some(&request.request_id),
                    host: Some(&request.host),
                    method: Some(&request.method),
                    path: Some(&request.path),
                    route: Some(request.route),
                    status: Some(StatusCode::BAD_GATEWAY.as_u16()),
                    detail: Some("proxy_forward"),
                    ..Default::default()
                },
            );
        }
        Response::builder()
            .status(StatusCode::BAD_GATEWAY)
            .body(Body::empty())
            .expect("static proxy error response")
    }
}

fn request_host(request: &Request<Body>) -> Option<&str> {
    request
        .uri()
        .host()
        .or_else(|| request.uri().authority().map(|authority| authority.host()))
}

pub fn is_cursor_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(host.as_str(), "api2.cursor.sh" | "api3.cursor.sh") || host.ends_with(".cursor.sh")
}

fn should_route_locally(path: &str, tab_mode: TabMode) -> bool {
    !is_tab_path(path) || tab_mode != TabMode::Direct
}

fn local_route_uri(
    method: &Method,
    original: &Uri,
    backend: SocketAddr,
    tab_mode: TabMode,
) -> Option<Uri> {
    if *method == Method::CONNECT || !should_route_locally(original.path(), tab_mode) {
        return None;
    }
    let path = original
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");
    format!("http://{backend}{path}").parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_tab_cursor_requests_use_the_local_backend() {
        assert!(should_route_locally(
            "/aiserver.v1.AiService/GetServerConfig",
            TabMode::Direct
        ));
        assert!(should_route_locally(
            "/unknown/cursor/path",
            TabMode::Direct
        ));
    }

    #[test]
    fn tab_direct_keeps_tab_paths_out_of_the_local_backend() {
        let path = "/aiserver.v1.AiService/StreamCpp";
        assert!(!should_route_locally(path, TabMode::Direct));
        assert!(should_route_locally(path, TabMode::Public));
        assert!(should_route_locally(path, TabMode::Custom));

        let original: Uri = format!("https://api2.cursor.sh{path}").parse().unwrap();
        let backend = "127.0.0.1:3000".parse().unwrap();
        assert!(local_route_uri(&Method::POST, &original, backend, TabMode::Direct).is_none());
    }

    #[test]
    fn connect_requests_are_never_rewritten() {
        let original: Uri = "api2.cursor.sh:443".parse().unwrap();
        let backend = "127.0.0.1:3000".parse().unwrap();
        assert!(local_route_uri(&Method::CONNECT, &original, backend, TabMode::Public).is_none());
    }

    #[test]
    fn local_rewrite_preserves_path_and_query_for_backend_forwarding() {
        let original: Uri = "https://api3.cursor.sh/unknown/path?token=private"
            .parse()
            .unwrap();
        let backend = "127.0.0.1:3000".parse().unwrap();
        let rewritten =
            local_route_uri(&Method::POST, &original, backend, TabMode::Public).unwrap();
        assert_eq!(
            rewritten.to_string(),
            "http://127.0.0.1:3000/unknown/path?token=private"
        );
    }
}

#[cfg(test)]
#[path = "run_inference_test.rs"]
mod run_inference_test;
