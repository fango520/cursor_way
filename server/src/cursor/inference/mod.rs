//! Adapts client-owned agent runs to the configured model provider.
mod compaction;
mod request;
mod response;
mod session;

pub(crate) use session::{serve_run, RunEvent};
