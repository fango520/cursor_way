//! Exposes the local desktop application integration.
mod account;
mod ca;
mod capture;
mod process;
mod proxy;
mod run_inference_ws;
mod run_mode;
mod settings;

use std::{net::SocketAddr, sync::Arc};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::{
    cursor::TransportRegistry,
    license::LicenseService,
    store::{Store, TabMode, TabSettings},
    Error, Result,
};

use self::{ca::CaManager, proxy::ProxyRuntime};

pub use capture::CursorCaptureDiagnostics;
pub(crate) use capture::CursorCaptureEvent;
pub(crate) use capture::{CursorCaptureSnapshot, CursorCaptureStage};

pub(crate) fn proxy_host_allowed(host: &str) -> bool {
    proxy::is_cursor_host(host)
}

pub(crate) fn request_uses_local_cursor_token(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(account::is_local_cursor_authorization)
}

#[cfg(test)]
pub(crate) fn local_cursor_authorization() -> String {
    format!("Bearer {}", account::local_token().unwrap())
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CaState {
    Missing,
    Untrusted,
    Ready,
    Invalid,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationState {
    Disabled,
    Enabled,
    Degraded,
}

#[derive(Clone, Debug, Serialize)]
pub struct CursorHarnessStatus {
    pub platform: &'static str,
    pub ca: CaState,
    pub configured_models: usize,
    pub enabled_models: usize,
    pub integration: IntegrationState,
    pub settings_applied: bool,
    pub proxy_url: Option<String>,
    pub ca_install_command: Option<String>,
    pub cursor_running: bool,
    pub cursor_version: Option<String>,
    pub cursor_install_path: Option<String>,
    pub restart_required: bool,
}

pub use run_mode::CursorRunModeStatus;

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct SetEnabled {
    pub enabled: bool,
    #[serde(default)]
    pub restart_cursor: bool,
}

#[derive(Clone)]
pub struct CursorHarness {
    inner: Arc<Inner>,
}

struct Inner {
    store: Store,
    registry: TransportRegistry,
    ca: CaManager,
    ca_initialization: Mutex<()>,
    backend_addr: RwLock<Option<SocketAddr>>,
    tab_mode: Arc<RwLock<TabMode>>,
    capture: CursorCaptureDiagnostics,
    proxy: Mutex<ProxyRuntime>,
    restart_required: RwLock<bool>,
}

impl CursorHarness {
    pub fn new(store: Store, registry: TransportRegistry) -> Result<Self> {
        Ok(Self {
            inner: Arc::new(Inner {
                store,
                registry,
                ca: CaManager::managed()?,
                ca_initialization: Mutex::new(()),
                backend_addr: RwLock::new(None),
                tab_mode: Arc::new(RwLock::new(TabMode::default())),
                capture: CursorCaptureDiagnostics::default(),
                proxy: Mutex::new(ProxyRuntime::default()),
                restart_required: RwLock::new(false),
            }),
        })
    }

    pub fn set_backend_addr(&self, addr: SocketAddr) {
        *self.inner.backend_addr.write() = Some(addr);
    }

    pub(crate) async fn stop_before_logout(&self, license: &LicenseService) {
        let harness = Arc::downgrade(&self.inner);
        license
            .set_before_logout_hook(move || {
                let harness = harness.upgrade().map(|inner| CursorHarness { inner });
                Box::pin(async move {
                    if let Some(harness) = harness {
                        harness.set_enabled(false, false).await?;
                    }
                    Ok(())
                })
            })
            .await;
    }

    pub async fn proxy_port(&self) -> Option<u16> {
        self.inner.proxy.lock().await.port()
    }

    pub(crate) fn capture_diagnostics(&self) -> CursorCaptureDiagnostics {
        self.inner.capture.clone()
    }

    pub(crate) fn cursor_capture(&self) -> CursorCaptureSnapshot {
        self.inner.capture.snapshot()
    }

    pub async fn cleanup_stale_settings(&self) -> Result<()> {
        settings::clear_stale_managed_settings()
    }

    pub async fn status(&self) -> Result<CursorHarnessStatus> {
        let models = self.inner.store.models().await?;
        let configured_models = models.len();
        let enabled_models = configured_models;
        let ca = self.inner.ca.state()?;
        let cursor_running = process::cursor_running().await?;
        let cursor_info = process::cursor_installation_info().await;
        if self.inner.store.cursor_takeover_enabled().await?
            && matches!(ca, CaState::Ready)
            && self.inner.backend_addr.read().is_some()
        {
            if cursor_running {
                let proxy = self.inner.proxy.lock().await;
                let settings_applied = proxy
                    .url()
                    .as_deref()
                    .map(settings::settings_match)
                    .transpose()?
                    .unwrap_or(false);
                if !settings_applied {
                    *self.inner.restart_required.write() = true;
                } else {
                    *self.inner.restart_required.write() = false;
                }
            } else {
                self.enable(false).await?;
            }
        }
        let proxy = self.inner.proxy.lock().await;
        let proxy_url = proxy.url();
        let settings_applied = proxy_url
            .as_deref()
            .map(settings::settings_match)
            .transpose()?
            .unwrap_or(false);
        let integration = match (proxy.running(), settings_applied) {
            (false, false) => IntegrationState::Disabled,
            (true, true) => IntegrationState::Enabled,
            _ => IntegrationState::Degraded,
        };
        Ok(CursorHarnessStatus {
            platform: std::env::consts::OS,
            ca,
            configured_models,
            enabled_models,
            integration,
            settings_applied,
            proxy_url,
            ca_install_command: self.inner.ca.install_command(),
            cursor_running,
            cursor_version: cursor_info.version,
            cursor_install_path: cursor_info.install_path,
            restart_required: *self.inner.restart_required.read(),
        })
    }

    pub async fn run_mode_status(&self) -> CursorRunModeStatus {
        run_mode::detect().await
    }

    pub async fn initialize_ca(&self) -> Result<CursorHarnessStatus> {
        let _initialization = self.inner.ca_initialization.lock().await;
        let manager = self.inner.ca.clone();
        tokio::task::spawn_blocking(move || manager.initialize_local())
            .await
            .map_err(|error| Error::Store(format!("CA initialization task failed: {error}")))??;
        self.status().await
    }

    pub async fn set_enabled(
        &self,
        enabled: bool,
        restart_cursor: bool,
    ) -> Result<CursorHarnessStatus> {
        if enabled {
            self.inner.store.set_cursor_takeover_enabled(true).await?;
            self.enable(restart_cursor).await?;
        } else {
            self.inner.store.set_cursor_takeover_enabled(false).await?;
            self.disable().await?;
        }
        self.status().await
    }

    pub async fn set_tab_settings(&self, settings: TabSettings) -> Result<TabSettings> {
        let saved = self.inner.store.set_tab_settings(settings).await?;
        *self.inner.tab_mode.write() = saved.mode;
        Ok(saved)
    }

    async fn enable(&self, restart_cursor: bool) -> Result<()> {
        if !matches!(self.inner.ca.state()?, CaState::Ready) {
            return Err(Error::Config(
                "initialize and trust the CA before enabling Cursor".into(),
            ));
        }
        let backend_addr = self
            .inner
            .backend_addr
            .read()
            .ok_or_else(|| Error::Config("desktop management server is not ready".into()))?;
        let cursor_was_running = process::cursor_running().await?;
        let mut proxy = self.inner.proxy.lock().await;
        let settings_applied_before = proxy
            .url()
            .as_deref()
            .map(settings::settings_match)
            .transpose()?
            .unwrap_or(false);
        if proxy.running() {
            if let Some(url) = proxy.url() {
                if settings_applied_before {
                    *self.inner.restart_required.write() = false;
                    return Ok(());
                }
                if !self
                    .apply_configuration_safely(&url, cursor_was_running, restart_cursor)
                    .await?
                {
                    *self.inner.restart_required.write() = true;
                    return Ok(());
                }
            }
            *self.inner.restart_required.write() = false;
            return Ok(());
        }
        let ca = self.inner.ca.load()?;
        let requested_port = self.inner.store.port_settings().await?.proxy_port;
        *self.inner.tab_mode.write() = self.inner.store.tab_settings().await?.mode;
        let (url, actual_port) = proxy
            .start(
                backend_addr,
                ca,
                requested_port,
                self.inner.tab_mode.clone(),
                self.inner.capture.clone(),
                self.inner.registry.clone(),
            )
            .await?;
        if let Err(error) = self.inner.store.set_proxy_port(actual_port).await {
            proxy.stop().await;
            return Err(error);
        }
        let applied = match self
            .apply_configuration_safely(&url, cursor_was_running, restart_cursor)
            .await
        {
            Ok(applied) => applied,
            Err(error) => {
                proxy.stop().await;
                return Err(error);
            }
        };
        if !applied {
            *self.inner.restart_required.write() = true;
            return Ok(());
        }
        *self.inner.restart_required.write() = false;
        Ok(())
    }

    async fn apply_configuration_safely(
        &self,
        proxy_url: &str,
        cursor_was_running: bool,
        restart_cursor: bool,
    ) -> Result<bool> {
        if !cursor_was_running {
            apply_cursor_configuration(proxy_url).await?;
            return Ok(true);
        }
        if !restart_cursor {
            return Ok(false);
        }

        let executable = process::close_cursor_for_restart().await?;
        if let Err(error) = apply_cursor_configuration(proxy_url).await {
            let _ = process::reopen_cursor_after_restart(executable).await;
            return Err(error);
        }
        process::reopen_cursor_after_restart(executable).await?;
        Ok(true)
    }

    pub async fn disable(&self) -> Result<()> {
        let settings_result = settings::clear_proxy_settings();
        self.inner.proxy.lock().await.stop().await;
        *self.inner.restart_required.write() = false;
        settings_result?;
        Ok(())
    }
}

async fn apply_cursor_configuration(proxy_url: &str) -> Result<()> {
    account::inject_if_missing().await?;
    settings::write_proxy_settings(proxy_url)
}
