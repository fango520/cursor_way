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
    pub(crate) fn record(
        &self,
        stage: CursorCaptureStage,
        request_id: Option<&str>,
        host: Option<&str>,
        method: Option<&str>,
        path: Option<&str>,
        route: Option<&str>,
        status: Option<u16>,
        detail: Option<&str>,
        elapsed_ms: Option<u64>,
    ) {
        let mut state = self.inner.lock();
        if state.events.len() == CAPTURE_EVENT_CAPACITY {
            state.events.pop_front();
        }
        state.events.push_back(CursorCaptureEvent {
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
            request_id: request_id.map(str::to_owned),
            stage,
            host: host.map(str::to_owned),
            method: method.map(str::to_owned),
            path: path.map(str::to_owned),
            route: route.map(str::to_owned),
            status,
            detail: detail.map(str::to_owned),
            elapsed_ms,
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
                None,
                Some("api2.cursor.sh"),
                Some("POST"),
                Some("/agent.v1.AgentService/RunSSE"),
                Some("local_backend"),
                None,
                None,
                None,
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
