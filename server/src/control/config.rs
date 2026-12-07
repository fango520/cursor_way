//! Full local configuration transfer used by the desktop settings page.
use std::{fs, path::PathBuf};

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};

use crate::{
    model::{ModelConfig, ModelConfigInput},
    store::{
        CommitSettings, DesktopSettings, PortSettings, ProxyMode, ProxySettings,
        ProxySettingsInput, TokenPricingSettings,
    },
    Error, Result,
};

use super::{ControlService, ObservabilitySettings};

const CONFIG_VERSION: u32 = 1;
const MAX_CONFIG_SIZE: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
pub struct ConfigPathInput {
    pub path: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConfigTransferResult {
    pub path: String,
    pub models: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ConfigTransfer {
    version: u32,
    models: Vec<ModelConfigInput>,
    ports: PortSettings,
    proxy: ConfigProxy,
    desktop: DesktopSettings,
    commit: CommitSettings,
    pricing: TokenPricingSettings,
    observability: ObservabilitySettings,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ConfigProxy {
    mode: ProxyMode,
    address: String,
    auth_enabled: bool,
    username: String,
}

pub async fn export(
    State(service): State<ControlService>,
    Json(input): Json<ConfigPathInput>,
) -> Result<Json<ConfigTransferResult>> {
    let path = normalize_path(&input.path)?;
    let models = service.store_models().await?;
    let transfer = ConfigTransfer {
        version: CONFIG_VERSION,
        models: models.into_iter().map(model_input).collect(),
        ports: service.ports().await?,
        proxy: proxy_config(service.proxy_settings().await?),
        desktop: service.desktop_settings().await?,
        commit: service.commit_settings().await?,
        pricing: service.pricing_settings().await?,
        observability: service.observability().await?,
    };
    let bytes = serde_yaml::to_string(&transfer)
        .map_err(|error| Error::Config(format!("failed to serialize configuration: {error}")))?
        .into_bytes();
    write_file(&path, &bytes)?;
    Ok(Json(ConfigTransferResult {
        path: path.display().to_string(),
        models: transfer.models.len(),
    }))
}

pub async fn import(
    State(service): State<ControlService>,
    Json(input): Json<ConfigPathInput>,
) -> Result<Json<ConfigTransferResult>> {
    let path = normalize_path(&input.path)?;
    let bytes = read_file(&path)?;
    let transfer: ConfigTransfer = serde_yaml::from_slice(&bytes)
        .map_err(|error| Error::Config(format!("invalid Cursor Way configuration: {error}")))?;
    if transfer.version != CONFIG_VERSION {
        return Err(Error::Config(format!(
            "unsupported configuration version: {}",
            transfer.version
        )));
    }
    if transfer.models.is_empty() {
        return Err(Error::Config("configuration contains no models".into()));
    }
    let count = transfer.models.len();
    service.store_replace_models(&transfer.models).await?;
    service.set_ports(transfer.ports).await?;
    service
        .set_proxy_settings(ProxySettingsInput {
            mode: transfer.proxy.mode,
            address: transfer.proxy.address,
            auth_enabled: transfer.proxy.auth_enabled,
            username: transfer.proxy.username,
            password: None,
        })
        .await?;
    service.set_desktop_settings(transfer.desktop).await?;
    service.set_commit_settings(transfer.commit).await?;
    service.set_pricing_settings(transfer.pricing).await?;
    service.set_observability(transfer.observability).await?;
    Ok(Json(ConfigTransferResult {
        path: path.display().to_string(),
        models: count,
    }))
}

fn model_input(model: ModelConfig) -> ModelConfigInput {
    ModelConfigInput {
        sort_order: model.sort_order,
        display_name: model.display_name,
        group_name: model.group_name,
        model_type: model.model_type,
        base_url: model.base_url,
        use_full_url: model.use_full_url,
        api_key: model.api_key,
        tooltip_data: model.tooltip_data,
        model_id: model.model_id,
        reasoning_effort: model.reasoning_effort,
        openai_endpoint: model.openai_endpoint,
        openai_extra_params_enabled: model.openai_extra_params_enabled,
        openai_extra_params: model.openai_extra_params,
        custom_headers_enabled: model.custom_headers_enabled,
        custom_headers: model.custom_headers,
        anthropic_extra_params_enabled: model.anthropic_extra_params_enabled,
        anthropic_extra_params: model.anthropic_extra_params,
        context_window_tokens: model.context_window_tokens,
        max_request_bytes: model.max_request_bytes,
        max_completion_tokens: model.max_completion_tokens,
        anthropic_max_tokens: model.anthropic_max_tokens,
        anthropic_thinking_effort: model.anthropic_thinking_effort,
        thinking_budget_tokens: model.thinking_budget_tokens,
    }
}

fn proxy_config(settings: ProxySettings) -> ConfigProxy {
    ConfigProxy {
        mode: settings.mode,
        address: settings.address,
        auth_enabled: settings.auth_enabled,
        username: settings.username,
    }
}

fn normalize_path(value: &str) -> Result<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return Err(Error::Config("configuration path cannot be empty".into()));
    }
    let mut path = PathBuf::from(value);
    if path.extension().is_none() {
        path.set_extension("yaml");
    }
    Ok(path)
}

fn write_file(path: &PathBuf, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("yaml.tmp");
    fs::write(&temp, bytes)?;
    fs::rename(temp, path)?;
    Ok(())
}

fn read_file(path: &PathBuf) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(Error::Config("configuration path must be a file".into()));
    }
    if metadata.len() > MAX_CONFIG_SIZE {
        return Err(Error::Config("configuration file is too large".into()));
    }
    Ok(fs::read(path)?)
}

impl ControlService {
    async fn store_models(&self) -> Result<Vec<ModelConfig>> {
        self.models().await
    }

    async fn store_replace_models(&self, inputs: &[ModelConfigInput]) -> Result<usize> {
        self.replace_models(inputs).await
    }
}
