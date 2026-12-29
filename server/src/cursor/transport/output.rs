//! Buffers, replays, broadcasts, and atomically closes downstream output.

use std::time::Duration;

use bytes::Bytes;
use tokio::sync::{mpsc, Notify};

#[derive(Default)]
pub struct OutputHub {
    state: parking_lot::Mutex<OutputState>,
    changed: Notify,
}

#[derive(Default)]
struct OutputState {
    history: Vec<Bytes>,
    subscribers: Vec<mpsc::UnboundedSender<Bytes>>,
    closed: bool,
    poll_claimed: bool,
    poll_cursor: usize,
    poll_seqno: i64,
}

pub struct OutputPoll {
    pub seqno: i64,
    pub frames: Vec<Bytes>,
    pub eof: bool,
    pub heartbeat: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn poll_replays_in_order_and_reports_eof() {
        let hub = OutputHub::default();
        assert!(hub.emit(Bytes::from_static(b"one")));
        assert!(hub.emit(Bytes::from_static(b"two")));
        hub.close();

        let batch = hub.poll(true).await.expect("poll lease");
        assert_eq!(batch.seqno, 0);
        assert_eq!(
            batch.frames,
            [Bytes::from_static(b"one"), Bytes::from_static(b"two")]
        );
        assert!(batch.eof);

        let eof = hub.poll(false).await.expect("second poll lease");
        assert!(eof.frames.is_empty());
        assert!(eof.eof);
    }
}

impl OutputHub {
    pub fn emit(&self, frame: Bytes) -> bool {
        let mut state = self.state.lock();
        if state.closed {
            return false;
        }
        state.history.push(frame.clone());
        state
            .subscribers
            .retain(|subscriber| subscriber.send(frame.clone()).is_ok());
        drop(state);
        self.changed.notify_waiters();
        true
    }

    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<Bytes> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut state = self.state.lock();
        for frame in &state.history {
            let _ = sender.send(frame.clone());
        }
        if !state.closed {
            state.subscribers.push(sender);
        }
        receiver
    }

    pub async fn poll(&self, start: bool) -> Option<OutputPoll> {
        {
            let mut state = self.state.lock();
            state
                .subscribers
                .retain(|subscriber| !subscriber.is_closed());
            if state.poll_claimed || !state.subscribers.is_empty() {
                return None;
            }
            state.poll_claimed = true;
            if start {
                state.poll_cursor = 0;
                state.poll_seqno = 0;
            }
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let snapshot = {
                let state = self.state.lock();
                (
                    state.poll_seqno,
                    state.history[state.poll_cursor..].to_vec(),
                    state.closed,
                )
            };
            if !snapshot.2 && snapshot.1.is_empty() {
                if tokio::time::timeout_at(deadline, notified).await.is_ok() {
                    continue;
                }
                let mut state = self.state.lock();
                state.poll_claimed = false;
                return Some(OutputPoll {
                    seqno: state.poll_seqno,
                    frames: Vec::new(),
                    eof: false,
                    heartbeat: state.poll_seqno > 0,
                });
            }
            let mut state = self.state.lock();
            state.poll_claimed = false;
            state.poll_cursor = state.poll_cursor.saturating_add(snapshot.1.len());
            state.poll_seqno = state.poll_seqno.saturating_add(snapshot.1.len() as i64);
            return Some(OutputPoll {
                seqno: snapshot.0,
                frames: snapshot.1,
                eof: snapshot.2 && state.poll_cursor >= state.history.len(),
                heartbeat: false,
            });
        }
    }

    pub fn close(&self) -> bool {
        let mut state = self.state.lock();
        if state.closed {
            return false;
        }
        state.closed = true;
        state.subscribers.clear();
        drop(state);
        self.changed.notify_waiters();
        true
    }
}
