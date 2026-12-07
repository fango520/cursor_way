//! Keeps a bounded, in-memory trace of Cursor traffic through the local proxy.
use std::{collections::VecDeque, sync::Arc};

use parking_lot::Mutex;

pub const CAPTURE_EVENT_CAPACITY: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorCaptureStage {
    ConnectReceived,
    ConnectInterception,
    TlsClientHello,
    DecryptedRequest,
    BackendForwardStarted,
    BackendResponse,
    BackendError,
    ProxyResponse,
    ProxyError,
    WebSocketInvocationCompleted,
}

#[derive(Clone, Debug)]
pub struct CursorCaptureEvent {
    pub timestamp_ms: i64,
    pub request_id: Option<String>,
    pub stage: CursorCaptureStage,
    pub host: Option<String>,
    pub method: Option<String>,
    pub path: Option<String>,
    pub route: Option<String>,
    pub status: Option<u16>,
    pub detail: Option<String>,
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CursorCaptureFields<'a> {
    pub request_id: Option<&'a str>,
    pub host: Option<&'a str>,
    pub method: Option<&'a str>,
    pub path: Option<&'a str>,
    pub route: Option<&'a str>,
    pub status: Option<u16>,
    pub detail: Option<&'a str>,
    pub elapsed_ms: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct CursorCaptureSnapshot {
    pub events: Vec<CursorCaptureEvent>,
}

#[derive(Clone, Default)]
pub struct CursorCaptureDiagnostics {
    inner: Arc<Mutex<CaptureState>>,
}

#[derive(Default)]
struct CaptureState {
    events: VecDeque<CursorCaptureEvent>,
}

impl CursorCaptureDiagnostics {
    pub(crate) fn record(&self, stage: CursorCaptureStage, fields: CursorCaptureFields<'_>) {
        let mut state = self.inner.lock();
        if state.events.len() == CAPTURE_EVENT_CAPACITY {
            state.events.pop_front();
        }
        state.events.push_back(CursorCaptureEvent {
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            request_id: fields.request_id.map(str::to_owned),
            stage,
            host: fields.host.map(str::to_owned),
            method: fields.method.map(str::to_owned),
            path: fields.path.map(str::to_owned),
            route: fields.route.map(str::to_owned),
            status: fields.status,
            detail: fields.detail.map(str::to_owned),
            elapsed_ms: fields.elapsed_ms,
        });
    }

    pub(crate) fn snapshot(&self) -> CursorCaptureSnapshot {
        let state = self.inner.lock();
        CursorCaptureSnapshot {
            events: state.events.iter().cloned().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_is_bounded_and_only_contains_explicit_metadata() {
        let capture = CursorCaptureDiagnostics::default();
        for index in 0..CAPTURE_EVENT_CAPACITY + 3 {
            capture.record(
                CursorCaptureStage::DecryptedRequest,
                CursorCaptureFields {
                    host: Some("api2.cursor.sh"),
                    method: Some("POST"),
                    path: Some("/agent.v1.AgentService/RunSSE"),
                    route: Some("local_backend"),
                    ..Default::default()
                },
            );
            assert_eq!(
                capture.snapshot().events.len(),
                (index + 1).min(CAPTURE_EVENT_CAPACITY)
            );
        }

        let snapshot = capture.snapshot();
        assert_eq!(snapshot.events.len(), CAPTURE_EVENT_CAPACITY);
        assert!(snapshot
            .events
            .iter()
            .all(|event| event.path.as_deref() == Some("/agent.v1.AgentService/RunSSE")));

        assert!(snapshot.events.iter().all(|event| {
            event.method.is_some()
                && event.path.is_some()
                && event.host.as_deref() == Some("api2.cursor.sh")
        }));
    }
}
