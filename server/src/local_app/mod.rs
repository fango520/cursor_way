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

use self::{ca::CaManager, proxy::ProxyRuntime, settings::ProxySettings};

pub use capture::CursorCaptureDiagnostics;
pub(crate) use capture::{
    CursorCaptureEvent, CursorCaptureFields, CursorCaptureSnapshot, CursorCaptureStage,
};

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
    settings: ProxySettings,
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
                settings: ProxySettings::managed()?,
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
        let _proxy = self.inner.proxy.lock().await;
        self.inner.settings.restore()
    }

    pub async fn status(&self) -> Result<CursorHarnessStatus> {
        let models = self.inner.store.models().await?;
        let configured_models = models.len();
        let enabled_models = configured_models;
        let ca = self.inner.ca.state()?;
        let cursor_info = process::cursor_installation_info().await;
        let mut proxy = self.inner.proxy.lock().await;
        let cursor_running = process::cursor_running().await?;
        if self.inner.store.cursor_takeover_enabled().await?
            && matches!(ca, CaState::Ready)
            && self.inner.backend_addr.read().is_some()
        {
            if cursor_running {
                *self.inner.restart_required.write() = !self.settings_applied(&proxy)?;
            } else {
                self.enable(&mut proxy, false, false).await?;
            }
        }
        let proxy_url = proxy.url();
        let settings_applied = self.settings_applied(&proxy)?;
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

    pub fn ca_install_command(&self) -> Option<String> {
        self.inner.ca.install_command()
    }

    pub async fn set_enabled(
        &self,
        enabled: bool,
        restart_cursor: bool,
    ) -> Result<CursorHarnessStatus> {
        let mut proxy = self.inner.proxy.lock().await;
        if enabled {
            let cursor_running = process::cursor_running().await?;
            self.enable(&mut proxy, cursor_running, restart_cursor)
                .await?;
            if let Err(error) = self.inner.store.set_cursor_takeover_enabled(true).await {
                self.rollback_enable(&mut proxy).await;
                return Err(error);
            }
        } else {
            self.inner.settings.restore()?;
            self.inner.store.set_cursor_takeover_enabled(false).await?;
            proxy.stop().await;
            *self.inner.restart_required.write() = false;
        }
        drop(proxy);
        self.status().await
    }

    pub async fn set_tab_settings(&self, settings: TabSettings) -> Result<TabSettings> {
        let saved = self.inner.store.set_tab_settings(settings).await?;
        *self.inner.tab_mode.write() = saved.mode;
        Ok(saved)
    }

    fn settings_applied(&self, proxy: &ProxyRuntime) -> Result<bool> {
        proxy
            .url()
            .map_or(Ok(false), |url| self.inner.settings.matches(&url))
    }

    async fn enable(
        &self,
        proxy: &mut ProxyRuntime,
        cursor_was_running: bool,
        restart_cursor: bool,
    ) -> Result<()> {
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
        if self.settings_applied(proxy)? {
            *self.inner.restart_required.write() = false;
            return Ok(());
        }
        let url = if let Some(url) = proxy.url() {
            url
        } else {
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
                self.rollback_enable(proxy).await;
                return Err(error);
            }
            url
        };
        match self
            .apply_configuration_safely(&url, cursor_was_running, restart_cursor)
            .await
        {
            Ok(applied) => {
                *self.inner.restart_required.write() = !applied;
                Ok(())
            }
            Err(error) => {
                self.rollback_enable(proxy).await;
                Err(error)
            }
        }
    }

    async fn apply_configuration_safely(
        &self,
        proxy_url: &str,
        cursor_was_running: bool,
        restart_cursor: bool,
    ) -> Result<bool> {
        if !cursor_was_running {
            self.apply_cursor_configuration(proxy_url).await?;
            return Ok(true);
        }
        if !restart_cursor {
            return Ok(false);
        }

        let executable = process::close_cursor_for_restart().await?;
        if let Err(error) = self.apply_cursor_configuration(proxy_url).await {
            let _ = process::reopen_cursor_after_restart(executable).await;
            return Err(error);
        }
        process::reopen_cursor_after_restart(executable).await?;
        Ok(true)
    }

    async fn apply_cursor_configuration(&self, proxy_url: &str) -> Result<()> {
        account::inject_if_missing().await?;
        self.inner.settings.apply(proxy_url)
    }

    async fn rollback_enable(&self, proxy: &mut ProxyRuntime) {
        match self.inner.settings.restore() {
            Ok(()) => proxy.stop().await,
            Err(error) => {
                tracing::warn!(%error, "failed to restore Cursor settings after enabling failed")
            }
        }
        *self.inner.restart_required.write() = false;
    }

    pub(crate) async fn shutdown(&self) -> Result<()> {
        let mut proxy = self.inner.proxy.lock().await;
        *self.inner.backend_addr.write() = None;
        let result = self.inner.settings.restore();
        proxy.stop().await;
        *self.inner.restart_required.write() = false;
        result
    }
}
