//! Shared native RunInference sessions for HTTP/1.1, HTTP/2, and BidiPoll.
//!
//! Cursor uploads the client messages separately from the SSE/Poll download.
//! The session owns the ordered input queue and one replayable output log so
//! every transport observes the same provider run.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use bytes::Bytes;
use prost::Message;
use tokio::sync::{mpsc, Mutex, Notify};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::{
    cursor::{
        protocol::proto::run_inference::v1::{
            self as ri, run_inference_client_message::Message as Client,
        },
        transport::TransportRegistry,
    },
    Error, Result,
};

use super::{RunEvent, RunInput};

const MAX_SESSIONS: usize = 128;
const MAX_PENDING_GAP: i64 = 32;
const POLL_WAIT: Duration = Duration::from_secs(2);
const SESSION_RETENTION: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(crate) struct InferenceHttpSessions {
    inner: Arc<Mutex<HashMap<String, InferenceHttpSessionEntry>>>,
}

struct InferenceHttpSessionEntry {
    session: Arc<InferenceHttpSession>,
    last_activity: Instant,
}

impl InferenceHttpSessions {
    pub(crate) async fn append(
        &self,
        registry: &TransportRegistry,
        request_id: &str,
        seqno: i64,
        message: ri::RunInferenceClientMessage,
    ) -> Result<bool> {
        if seqno < 0 || !is_native_append(&message, seqno) {
            return Ok(false);
        }
        let session = {
            let now = Instant::now();
            let mut sessions = self.inner.lock().await;
            prune_sessions(&mut sessions, now);
            if sessions
                .get(request_id)
                .is_some_and(|entry| entry.session.output().is_closed() && seqno == 0)
            {
                sessions.remove(request_id);
            }
            if let Some(entry) = sessions.get_mut(request_id) {
                entry.last_activity = now;
                entry.session.clone()
            } else {
                if sessions.len() >= MAX_SESSIONS {
                    return Err(Error::Protocol("并行推理会话过多，请稍后重试。".into()));
                }
                let session = Arc::new(InferenceHttpSession::new(
                    request_id.to_owned(),
                    registry.clone(),
                ));
                sessions.insert(
                    request_id.to_owned(),
                    InferenceHttpSessionEntry {
                        session: session.clone(),
                        last_activity: now,
                    },
                );
                session
            }
        };
        let message = message
            .message
            .ok_or_else(|| Error::Protocol("推理消息缺少 message 字段。".into()))?;
        session.append(seqno, message).await?;
        Ok(true)
    }

    pub(crate) async fn get(
        &self,
        request_id: &str,
        create: bool,
        registry: Option<&TransportRegistry>,
    ) -> Result<Option<Arc<InferenceHttpSession>>> {
        if request_id.trim().is_empty() {
            return Err(Error::Protocol("推理 request_id 不能为空。".into()));
        }
        let now = Instant::now();
        let mut sessions = self.inner.lock().await;
        prune_sessions(&mut sessions, now);
        if let Some(entry) = sessions.get_mut(request_id) {
            entry.last_activity = now;
            return Ok(Some(entry.session.clone()));
        }
        if !create {
            return Ok(None);
        }
        let registry =
            registry.ok_or_else(|| Error::Protocol("创建推理会话缺少服务上下文。".into()))?;
        if sessions.len() >= MAX_SESSIONS {
            return Err(Error::Protocol("并行推理会话过多，请稍后重试。".into()));
        }
        let session = Arc::new(InferenceHttpSession::new(
            request_id.to_owned(),
            registry.clone(),
        ));
        sessions.insert(
            request_id.to_owned(),
            InferenceHttpSessionEntry {
                session: session.clone(),
                last_activity: now,
            },
        );
        Ok(Some(session))
    }

    pub(crate) async fn shutdown(&self) {
        let sessions = std::mem::take(&mut *self.inner.lock().await);
        for entry in sessions.into_values() {
            entry.session.cancel();
        }
    }
}

fn is_native_append(message: &ri::RunInferenceClientMessage, seqno: i64) -> bool {
    match message.message.as_ref() {
        Some(Client::RunRequest(request)) if seqno == 0 => {
            message.append_seq == 0
                && !request.conversation_id.trim().is_empty()
                && !request.conversation_id.chars().any(char::is_control)
        }
        // The outer BidiAppend append_seqno orders HTTP/1.1 frames. Cursor
        // 3.36.x leaves the inner append_seq at its default on follow-ups.
        Some(_) if seqno > 0 => true,
        _ => false,
    }
}

fn prune_sessions(sessions: &mut HashMap<String, InferenceHttpSessionEntry>, now: Instant) {
    let expired = sessions
        .iter()
        .filter_map(|(request_id, entry)| {
            let expirable = entry.session.output().is_closed()
                || entry.session.cancellation.is_cancelled()
                || !entry.session.is_started()
                || entry.session.output().downstream_disconnected();
            let last_activity = entry
                .session
                .output()
                .last_activity()
                .max(entry.last_activity);
            (expirable && now.duration_since(last_activity) >= SESSION_RETENTION)
                .then(|| request_id.clone())
        })
        .collect::<Vec<_>>();
    for request_id in expired {
        if let Some(entry) = sessions.remove(&request_id) {
            entry.session.cancel();
        }
    }
}

pub(crate) struct InferenceHttpSession {
    request_id: String,
    input: Mutex<Option<mpsc::Sender<RunInput>>>,
    receiver: Mutex<Option<mpsc::Receiver<RunInput>>>,
    input_state: Mutex<InputState>,
    output: Arc<InferenceOutputHub>,
    cancellation: CancellationToken,
    worker_started: AtomicBool,
    handshake_complete: Arc<AtomicBool>,
    registry: TransportRegistry,
}

struct InputState {
    next: i64,
    pending: BTreeMap<i64, Client>,
}

impl InferenceHttpSession {
    fn new(request_id: String, registry: TransportRegistry) -> Self {
        let (input, receiver) = mpsc::channel(16);
        let output = Arc::new(InferenceOutputHub::default());
        let cancellation = CancellationToken::new();
        let handshake_complete = Arc::new(AtomicBool::new(false));
        let handshake_seen = handshake_complete.clone();
        let handshake_cancel = cancellation.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if !handshake_seen.load(Ordering::Acquire) {
                handshake_cancel.cancel();
            }
        });
        Self {
            request_id,
            input: Mutex::new(Some(input)),
            receiver: Mutex::new(Some(receiver)),
            input_state: Mutex::new(InputState {
                next: 0,
                pending: BTreeMap::new(),
            }),
            output,
            cancellation,
            worker_started: AtomicBool::new(false),
            handshake_complete,
            registry,
        }
    }

    /// Starts the provider worker once a downstream transport is ready.
    ///
    /// BidiAppend may arrive before SSE/Poll; those messages stay queued in
    /// the bounded input channel until this method is called.
    pub(crate) async fn start(&self) {
        if self.worker_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(receiver) = self.receiver.lock().await.take() else {
            return;
        };
        let output_worker = self.output.clone();
        let worker_cancel = self.cancellation.clone();
        let identity = ri::AgentWebSocketRunIdentity {
            run_id: self.request_id.clone(),
            request_id: self.request_id.clone(),
        };
        let registry = self.registry.clone();
        let (events_tx, mut events_rx) = mpsc::channel(32);
        tokio::spawn(async move {
            let forwarder = tokio::spawn(async move {
                while let Some(event) = events_rx.recv().await {
                    match event {
                        RunEvent::Message(_, message) => {
                            let _ = output_worker.emit_server_message(message);
                        }
                        RunEvent::End(_, _) => {
                            output_worker.close();
                            return;
                        }
                    }
                }
                output_worker.close();
            });
            super::serve_run(registry, identity, receiver, events_tx, worker_cancel).await;
            let _ = forwarder.await;
        });
    }

    pub(crate) async fn append(&self, seqno: i64, message: Client) -> Result<()> {
        if seqno < 0 {
            return Err(Error::Protocol("推理上传序号无效。".into()));
        }
        if seqno == 0 && matches!(&message, Client::RunRequest(_)) {
            self.handshake_complete.store(true, Ordering::Release);
        }
        let ready = {
            let mut state = self.input_state.lock().await;
            if seqno < state.next || state.pending.contains_key(&seqno) {
                return Ok(());
            }
            if seqno.saturating_sub(state.next) > MAX_PENDING_GAP {
                return Err(Error::Protocol("推理消息序号间隔过大。".into()));
            }
            state.pending.insert(seqno, message);
            let mut ready = Vec::new();
            while let Some(message) = {
                let next = state.next;
                state.pending.remove(&next).map(|message| (next, message))
            } {
                ready.push(message);
                state.next = state.next.saturating_add(1);
            }
            ready
        };
        let input = self.input.lock().await.clone();
        let Some(input) = input else {
            return Err(Error::RunNotFound(self.request_id.clone()));
        };
        for (seqno, message) in ready {
            input
                .send(RunInput {
                    seq: seqno as u64,
                    message,
                })
                .await
                .map_err(|_| Error::RunNotFound(self.request_id.clone()))?;
        }
        Ok(())
    }

    pub(crate) async fn half_close(&self) {
        self.input.lock().await.take();
    }

    pub(crate) fn output(&self) -> Arc<InferenceOutputHub> {
        self.output.clone()
    }

    pub(crate) fn is_started(&self) -> bool {
        self.worker_started.load(Ordering::Acquire)
    }

    pub(crate) fn cancel(&self) {
        self.cancellation.cancel();
        self.output.close();
    }
}

#[derive(Default)]
pub(crate) struct InferenceOutputHub {
    state: parking_lot::Mutex<OutputState>,
    changed: Notify,
}

struct OutputState {
    history: Vec<Bytes>,
    closed: bool,
    sse_claimed: bool,
    poll_claimed: bool,
    downstream_started: bool,
    /// Number of history frames already handed to a downstream transport.
    /// This is shared by SSE and Poll so a reconnect resumes after the last
    /// frame that was actually handed to the client.
    resume_cursor: usize,
    poll_cursor: usize,
    poll_seqno: i64,
    server_seqno: u64,
    last_activity: Instant,
}

impl Default for OutputState {
    fn default() -> Self {
        Self {
            history: Vec::new(),
            closed: false,
            sse_claimed: false,
            poll_claimed: false,
            downstream_started: false,
            resume_cursor: 0,
            poll_cursor: 0,
            poll_seqno: 0,
            server_seqno: 0,
            last_activity: Instant::now(),
        }
    }
}

impl InferenceOutputHub {
    #[cfg(test)]
    fn emit(&self, bytes: Vec<u8>) -> bool {
        let mut state = self.state.lock();
        if state.closed {
            return false;
        }
        state.history.push(Bytes::from(bytes));
        state.last_activity = Instant::now();
        drop(state);
        self.changed.notify_waiters();
        true
    }

    fn emit_server_message(&self, mut message: ri::RunInferenceServerMessage) -> bool {
        let mut state = self.state.lock();
        if state.closed {
            return false;
        }
        message.seq = state.server_seqno;
        state.server_seqno = state.server_seqno.saturating_add(1);
        state.history.push(Bytes::from(message.encode_to_vec()));
        state.last_activity = Instant::now();
        drop(state);
        self.changed.notify_waiters();
        true
    }

    fn close(&self) {
        let mut state = self.state.lock();
        if state.closed {
            return;
        }
        state.closed = true;
        state.last_activity = Instant::now();
        drop(state);
        self.changed.notify_waiters();
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.state.lock().closed
    }

    fn last_activity(&self) -> Instant {
        self.state.lock().last_activity
    }

    fn downstream_disconnected(&self) -> bool {
        let state = self.state.lock();
        state.downstream_started && !state.sse_claimed && !state.poll_claimed
    }

    pub(crate) fn claim_sse(self: &Arc<Self>) -> Result<InferenceSseLease> {
        let mut state = self.state.lock();
        if state.sse_claimed || state.poll_claimed {
            return Err(Error::Protocol("当前推理会话已有下行连接。".into()));
        }
        state.sse_claimed = true;
        state.downstream_started = true;
        state.last_activity = Instant::now();
        Ok(InferenceSseLease {
            hub: self.clone(),
            cursor: state.resume_cursor,
        })
    }

    pub(crate) async fn poll(self: &Arc<Self>, start: bool) -> Result<InferencePollLease> {
        {
            let mut state = self.state.lock();
            if state.sse_claimed || state.poll_claimed {
                return Err(Error::Protocol("当前推理会话已有下行连接。".into()));
            }
            state.poll_claimed = true;
            state.downstream_started = true;
            state.last_activity = Instant::now();
            if start {
                state.poll_cursor = 0;
                state.poll_seqno = 0;
                state.resume_cursor = 0;
            } else {
                state.poll_cursor = state.resume_cursor;
            }
        }

        let mut lease = InferencePollLease {
            hub: self.clone(),
            items: Vec::new(),
            cursor: 0,
        };
        lease.items = self.poll_inner().await?;
        Ok(lease)
    }

    async fn poll_inner(&self) -> Result<Vec<PollItem>> {
        let deadline = tokio::time::Instant::now() + POLL_WAIT;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snapshot = {
                let state = self.state.lock();
                let items = state.history[state.poll_cursor..]
                    .iter()
                    .enumerate()
                    .map(|(offset, data)| PollItem {
                        seqno: state.poll_seqno.saturating_add(offset as i64),
                        data: Some(data.clone()),
                        heartbeat: false,
                        eof: false,
                    })
                    .collect::<Vec<_>>();
                (items, state.closed, state.poll_seqno)
            };
            if !snapshot.0.is_empty() || snapshot.1 {
                let mut items = snapshot.0;
                if items.is_empty() {
                    items.push(PollItem {
                        seqno: snapshot.2,
                        data: None,
                        heartbeat: false,
                        eof: true,
                    });
                } else if snapshot.1 {
                    let seqno = items
                        .last()
                        .map_or(snapshot.2, |item| item.seqno.saturating_add(1));
                    items.push(PollItem {
                        seqno,
                        data: None,
                        heartbeat: false,
                        eof: true,
                    });
                }
                return Ok(items);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                let mut state = self.state.lock();
                if state.poll_cursor < state.history.len() || state.closed {
                    continue;
                }
                if state.poll_seqno > 0 {
                    let heartbeat = ri::RunInferenceServerMessage {
                        seq: state.server_seqno,
                        message: Some(ri::run_inference_server_message::Message::Heartbeat(
                            ri::RunInferenceHeartbeat {
                                ..Default::default()
                            },
                        )),
                    };
                    state.server_seqno = state.server_seqno.saturating_add(1);
                    let seqno = state.poll_seqno;
                    drop(state);
                    return Ok(vec![PollItem {
                        seqno,
                        data: Some(Bytes::from(heartbeat.encode_to_vec())),
                        heartbeat: true,
                        eof: false,
                    }]);
                }
                drop(state);
                return Ok(Vec::new());
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct PollItem {
    pub seqno: i64,
    pub data: Option<Bytes>,
    pub heartbeat: bool,
    pub eof: bool,
}

pub(crate) struct InferencePollLease {
    hub: Arc<InferenceOutputHub>,
    items: Vec<PollItem>,
    cursor: usize,
}

impl InferencePollLease {
    pub(crate) fn next(&mut self) -> Option<PollItem> {
        let item = self.items.get(self.cursor)?.clone();
        self.cursor += 1;
        let mut state = self.hub.state.lock();
        if !item.eof {
            if !item.heartbeat && item.data.is_some() {
                state.poll_cursor = state.poll_cursor.saturating_add(1);
                state.resume_cursor = state.resume_cursor.max(state.poll_cursor);
            }
            state.poll_seqno = state.poll_seqno.saturating_add(1);
        }
        state.last_activity = Instant::now();
        Some(item)
    }
}

impl Drop for InferencePollLease {
    fn drop(&mut self) {
        let mut state = self.hub.state.lock();
        state.poll_claimed = false;
        state.last_activity = Instant::now();
    }
}

pub(crate) struct InferenceSseLease {
    hub: Arc<InferenceOutputHub>,
    cursor: usize,
}

impl InferenceSseLease {
    pub(crate) async fn next(&mut self) -> Option<Bytes> {
        loop {
            let notified = self.hub.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let next = {
                let state = self.hub.state.lock();
                if let Some(bytes) = state.history.get(self.cursor).cloned() {
                    Some(Some(bytes))
                } else if state.closed {
                    Some(None)
                } else {
                    None
                }
            };
            match next {
                Some(Some(bytes)) => {
                    let mut state = self.hub.state.lock();
                    self.cursor += 1;
                    state.resume_cursor = state.resume_cursor.max(self.cursor);
                    state.poll_seqno = state.poll_seqno.max(self.cursor as i64);
                    state.last_activity = Instant::now();
                    return Some(bytes);
                }
                Some(None) => return None,
                None => {}
            }
            notified.await;
        }
    }
}

impl Drop for InferenceSseLease {
    fn drop(&mut self) {
        let mut state = self.hub.state.lock();
        state.sse_claimed = false;
        state.last_activity = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn poll_replays_frames_with_contiguous_seqno_and_eof() {
        let hub = Arc::new(InferenceOutputHub::default());
        assert!(hub.emit(b"one".to_vec()));
        assert!(hub.emit(b"two".to_vec()));
        hub.close();

        let mut first = hub.poll(true).await.expect("initial poll");
        let mut first_items = Vec::new();
        while let Some(item) = first.next() {
            first_items.push(item);
        }
        assert_eq!(
            first_items
                .iter()
                .map(|item| item.seqno)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(
            first_items[0].data.as_deref(),
            Some(Bytes::from_static(b"one").as_ref())
        );
        assert_eq!(
            first_items[1].data.as_deref(),
            Some(Bytes::from_static(b"two").as_ref())
        );
        assert!(first_items[2].eof);
        drop(first);

        let mut second = hub.poll(false).await.expect("repeated eof poll");
        let second_item = second.next().expect("eof item");
        assert!(second.next().is_none());
        assert!(second_item.eof);
        assert_eq!(second_item.seqno, 2);
    }

    #[tokio::test]
    async fn poll_resumes_after_sse_disconnect_without_replaying_sent_frames() {
        let hub = Arc::new(InferenceOutputHub::default());
        assert!(hub.emit(b"one".to_vec()));
        assert!(hub.emit(b"two".to_vec()));

        let mut sse = hub.claim_sse().expect("sse lease");
        assert_eq!(sse.next().await, Some(Bytes::from_static(b"one")));
        drop(sse);
        hub.close();

        let mut resumed = hub.poll(false).await.expect("resumed poll");
        let first = resumed.next().expect("resumed frame");
        assert_eq!(first.seqno, 1);
        assert_eq!(
            first.data.as_deref(),
            Some(Bytes::from_static(b"two").as_ref())
        );
        assert!(resumed.next().expect("eof").eof);
    }

    #[tokio::test]
    async fn interrupted_poll_keeps_frames_not_yet_handed_to_the_transport() {
        let hub = Arc::new(InferenceOutputHub::default());
        assert!(hub.emit(b"one".to_vec()));
        assert!(hub.emit(b"two".to_vec()));
        hub.close();

        let mut first = hub.poll(true).await.expect("initial poll");
        assert_eq!(
            first.next().and_then(|item| item.data),
            Some(Bytes::from_static(b"one"))
        );
        drop(first);

        let mut resumed = hub.poll(false).await.expect("resumed poll");
        let next = resumed.next().expect("remaining frame");
        assert_eq!(next.seqno, 1);
        assert_eq!(next.data, Some(Bytes::from_static(b"two")));
        assert!(resumed.next().expect("eof").eof);
    }

    #[tokio::test]
    async fn poll_holds_the_downstream_claim_until_its_lease_drops() {
        let hub = Arc::new(InferenceOutputHub::default());
        assert!(hub.emit(b"one".to_vec()));

        let poll = hub.poll(true).await.expect("poll lease");
        assert!(hub.claim_sse().is_err());
        drop(poll);
        assert!(hub.claim_sse().is_ok());
    }
}
