//! Adapts client-owned agent runs to the configured model provider.
mod compaction;
mod encoding;
pub(crate) mod http1_session;
mod request;
mod response;
mod session;

pub(crate) use session::{serve_run, RunEvent, RunInput};

pub(crate) const MAX_MESSAGE_BYTES: usize = 32 * 1024 * 1024;
