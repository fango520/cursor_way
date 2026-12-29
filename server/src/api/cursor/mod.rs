//! Wires the Cursor-facing API routes.

pub mod bidi;
mod handlers;
pub(crate) mod inference_http;
pub mod proxy;
mod run_sse;

pub use handlers::router;
