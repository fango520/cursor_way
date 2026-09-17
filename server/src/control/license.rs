//! Exposes the Cursor Way authorization actions to the local desktop UI.
use axum::{extract::State, Json};

use crate::{
    license::{ActivateInput, LicenseStatus, UnbindInput},
    Result,
};

use super::ControlService;

pub async fn status(State(service): State<ControlService>) -> Result<Json<LicenseStatus>> {
    Ok(Json(service.license_status().await?))
}

pub async fn activate(
    State(service): State<ControlService>,
    Json(input): Json<ActivateInput>,
) -> Result<Json<LicenseStatus>> {
    Ok(Json(service.activate_license(&input.code).await?))
}

pub async fn sync(State(service): State<ControlService>) -> Result<Json<LicenseStatus>> {
    Ok(Json(service.sync_license().await?))
}

pub async fn logout(State(service): State<ControlService>) -> Result<Json<LicenseStatus>> {
    Ok(Json(service.logout_license().await?))
}

pub async fn unbind(
    State(service): State<ControlService>,
    Json(input): Json<UnbindInput>,
) -> Result<Json<LicenseStatus>> {
    Ok(Json(service.unbind_license(&input.code).await?))
}
