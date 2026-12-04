//! Builds the top-level server router.

use crate::{
    cursor::transport::TransportRegistry, local_app::CursorCaptureDiagnostics,
    network::NetworkClients, Result,
};

pub fn router(
    registry: TransportRegistry,
    clients: NetworkClients,
    capture: CursorCaptureDiagnostics,
) -> Result<axum::Router> {
    super::cursor::router(registry, clients, capture)
}
