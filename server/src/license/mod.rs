//! Owns Cursor Way's signed remote authorization state and request gate.
//!
//! The UI only receives [`LicenseStatus`]. Private device material and tokens
//! are stored in an encrypted envelope (DPAPI on Windows, AES-GCM elsewhere).
mod models;
mod vault;

use std::{fs, path::PathBuf, sync::Arc, time::Duration};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use futures_util::future::BoxFuture;
use reqwest::{header, StatusCode};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, RwLock};

use crate::{
    config, model::ModelConfigInput, network::NetworkClients, store::Store, Error, Result,
};

use self::models::{public_data, remote_model_inputs_from_value, stored_data};

const API_BASE: &str = "https://cursor.vei1.com/api/cursor/v1";
const PROTOCOL_VERSION: u8 = 2;
const RESPONSE_KEY_ID: &str = "f2c3b9078fda255b";
const RESPONSE_PUBLIC_KEY: &str = "jUdAraP5gT2U94fD7yIG5opWwkkeJLWhglOOgp2UhTQ";
const TOKEN_REFRESH_MARGIN_SECONDS: i64 = 120;
const STATE_FILE: &str = "license-v2.json";
const ACTIVATION_NETWORK_ERROR_MESSAGE: &str =
    "请求未到达激活端点，可能是网络切换代理切换导致，请右下角任务栏右键退出软件，重新打开软件后重试。";

type BeforeLogoutHook = Arc<dyn Fn() -> BoxFuture<'static, Result<()>> + Send + Sync>;

#[derive(Clone)]
pub struct LicenseService {
    store: Store,
    clients: NetworkClients,
    app_version: String,
    state_path: Arc<PathBuf>,
    operation: Arc<Mutex<()>>,
    before_logout: Arc<RwLock<Option<BeforeLogoutHook>>>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct LicenseStatus {
    pub status: String,
    pub activated: bool,
    pub license_code_masked: String,
    pub access_token_expires_at: Option<String>,
    pub refresh_token_expires_at: Option<String>,
    pub synced_at_ms: Option<i64>,
    pub poll_interval_seconds: u64,
    pub data: serde_json::Value,
}

#[derive(Deserialize)]
pub struct ActivateInput {
    pub code: String,
}

#[derive(Deserialize)]
pub struct UnbindInput {
    pub code: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UsageRecordsInput {
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub page_size: u32,
    #[serde(default)]
    pub snapshot_id: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UsageRecordsPage {
    pub items: Vec<serde_json::Value>,
    pub total: u64,
    pub page: u32,
    pub page_size: u32,
    pub summary: serde_json::Value,
    pub snapshot_id: String,
}

#[derive(Default, Deserialize, Serialize)]
struct StoredState {
    protocol_version: u8,
    device_id: String,
    device_public_key: String,
    secret: String,
    status: String,
    license_code_masked: String,
    access_token_expires_at: Option<String>,
    refresh_token_expires_at: Option<String>,
    synced_at_ms: Option<i64>,
    poll_interval_seconds: u64,
    data: serde_json::Value,
}

#[derive(Default, Deserialize, Serialize)]
struct StoredSecret {
    private_key_pkcs8: String,
    access_token: String,
    refresh_token: String,
    license_code: String,
}

#[derive(Deserialize)]
struct RemoteEnvelope {
    #[serde(default)]
    code: serde_json::Value,
    #[serde(default, alias = "message")]
    msg: String,
    #[serde(default)]
    data: serde_json::Value,
}

enum LicenseFailure {
    Api {
        code: String,
        message: String,
        retry_after_secs: Option<u64>,
    },
    Local(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecoveryOutcome {
    Ready,
    LicenseExpired,
}

impl From<Error> for LicenseFailure {
    fn from(value: Error) -> Self {
        Self::Local(value)
    }
}

impl LicenseFailure {
    fn into_error(self) -> Error {
        match self {
            Self::Api { message, .. } => Error::Provider(message),
            Self::Local(error) => error,
        }
    }

    fn is_invalid_refresh_token(&self) -> bool {
        matches!(self, Self::Api { code, .. } if code == "1006")
    }

    fn is_expired_license(&self) -> bool {
        matches!(self, Self::Api { message, .. } if is_expired_license_message(message))
    }
}

fn activation_transport_error(endpoint: &str) -> Option<Error> {
    (endpoint == "/license/activate")
        .then(|| Error::Provider(ACTIVATION_NETWORK_ERROR_MESSAGE.into()))
}

fn reactivation_error(error: Error) -> Error {
    match error {
        Error::Provider(message) if message == ACTIVATION_NETWORK_ERROR_MESSAGE => {
            Error::Provider(message)
        }
        error => Error::Provider(format!("授权令牌已失效，已尝试自动重新激活但失败：{error}")),
    }
}

fn is_expired_license_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    let expired = ["过期", "到期", "expired"]
        .iter()
        .any(|marker| message.contains(marker));
    expired
        && ((message.contains("卡密") || message.contains("激活码"))
            || message.contains("license code")
            || message.contains("license key")
            || (message.contains("license") && !message.contains("token")))
}

fn clear_authorization_state(state: &mut StoredState, secret: &mut StoredSecret) {
    secret.access_token.clear();
    secret.refresh_token.clear();
    secret.license_code.clear();
    state.status = "inactive".into();
    state.license_code_masked.clear();
    state.access_token_expires_at = None;
    state.refresh_token_expires_at = None;
    state.synced_at_ms = None;
    state.data = serde_json::json!({});
}

impl LicenseService {
    pub fn new(store: Store, clients: NetworkClients, app_version: String) -> Result<Self> {
        Ok(Self {
            store,
            clients,
            app_version,
            state_path: Arc::new(config::managed_data_dir()?.join(STATE_FILE)),
            operation: Arc::new(Mutex::new(())),
            before_logout: Arc::new(RwLock::new(None)),
        })
    }

    pub(crate) async fn set_before_logout_hook(
        &self,
        hook: impl Fn() -> BoxFuture<'static, Result<()>> + Send + Sync + 'static,
    ) {
        *self.before_logout.write().await = Some(Arc::new(hook));
    }

    pub async fn status(&self) -> Result<LicenseStatus> {
        Ok(public_status(&self.load_state()?))
    }

    pub async fn license_code_for_clipboard(&self) -> Result<String> {
        let _operation = self.operation.lock().await;
        let state = self.load_state()?;
        let secret = self.load_secret(&state)?;
        saved_license_code(&secret).map(str::to_owned)
    }

    pub async fn activate(&self, code: &str) -> Result<LicenseStatus> {
        let _operation = self.operation.lock().await;
        let code = code.trim();
        if code.is_empty() {
            return Err(Error::Config("请输入激活码".into()));
        }
        let mut state = self.load_state()?;
        let device_id = self.store.installation_id().await?;
        let mut secret = self.load_secret(&state)?;
        let key_pair = self.ensure_identity(&mut state, &mut secret, &device_id)?;
        self.activate_with_identity(&mut state, &mut secret, &key_pair, code)
            .await?;
        Ok(public_status(&state))
    }

    async fn activate_with_identity(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
        key_pair: &Ed25519KeyPair,
        code: &str,
    ) -> Result<()> {
        let payload = serde_json::json!({
            "license_code": code,
            "device_id": state.device_id,
            "app_version": self.app_version,
            "platform": std::env::consts::OS,
            "device_public_key": state.device_public_key,
        });
        let data = self
            .request(
                &key_pair,
                "/license/activate",
                payload,
                None,
                &[
                    code,
                    &state.device_id,
                    &self.app_version,
                    std::env::consts::OS,
                    &state.device_public_key,
                ],
            )
            .await
            .map_err(LicenseFailure::into_error)?;
        let models = Self::apply_response(state, secret, code, data)?;
        if let Some(models) = models {
            self.store.replace_models(&models).await?;
        }
        self.save(state, secret)
    }

    pub async fn sync(&self) -> Result<LicenseStatus> {
        let _operation = self.operation.lock().await;
        let mut state = self.load_state()?;
        let mut secret = self.load_secret(&state)?;
        let key_pair = self.key_pair(&secret)?;
        if token_expires_soon(state.access_token_expires_at.as_deref()) {
            if self
                .refresh_with_reactivation(&mut state, &mut secret, &key_pair)
                .await?
                == RecoveryOutcome::LicenseExpired
            {
                return Ok(public_status(&state));
            }
        }
        let response = self.sync_request(&state, &secret, &key_pair).await;
        let data = match response {
            Ok(data) => data,
            Err(error) if error.is_expired_license() => {
                self.clear_local_authorization(&mut state, &mut secret)
                    .await?;
                return Ok(public_status(&state));
            }
            Err(LicenseFailure::Api { code, .. }) if code == "1021" || code == "1006" => {
                if self
                    .refresh_with_reactivation(&mut state, &mut secret, &key_pair)
                    .await?
                    == RecoveryOutcome::LicenseExpired
                {
                    return Ok(public_status(&state));
                }
                match self.sync_request(&state, &secret, &key_pair).await {
                    Ok(data) => data,
                    Err(error) if error.is_expired_license() => {
                        self.clear_local_authorization(&mut state, &mut secret)
                            .await?;
                        return Ok(public_status(&state));
                    }
                    Err(error) => return Err(error.into_error()),
                }
            }
            Err(error) => return Err(error.into_error()),
        };
        let code = secret.license_code.clone();
        let models = Self::apply_response(&mut state, &mut secret, &code, data)?;
        if let Some(models) = models {
            self.store.replace_models(&models).await?;
        }
        self.save(&state, &secret)?;
        Ok(public_status(&state))
    }

    pub async fn usage_records(&self, input: UsageRecordsInput) -> Result<UsageRecordsPage> {
        let _operation = self.operation.lock().await;
        let mut state = self.load_state()?;
        let mut secret = self.load_secret(&state)?;
        if secret.access_token.is_empty() {
            return Err(Error::Config("请先激活授权".into()));
        }
        let key_pair = self.key_pair(&secret)?;
        if token_expires_soon(state.access_token_expires_at.as_deref()) {
            if self
                .refresh_with_reactivation(&mut state, &mut secret, &key_pair)
                .await?
                == RecoveryOutcome::LicenseExpired
            {
                return Err(Error::Provider("卡密已过期，已自动退出授权".into()));
            }
        }

        let page = input.page.clamp(1, 100_000);
        let page_size = input.page_size.clamp(1, 100);
        let snapshot_id = input.snapshot_id.trim().to_string();
        let page_text = page.to_string();
        let page_size_text = page_size.to_string();
        let mut refresh_retried = false;
        let mut rate_limit_retries = 0;
        let data = loop {
            let access_token = secret.access_token.clone();
            let payload = serde_json::json!({
                "access_token": access_token,
                "license_token": access_token,
                "device_id": state.device_id,
                "sync_mode": "snapshot",
                "after_seq": 0,
                "snapshot_id": snapshot_id,
                "page": page,
                "page_size": page_size,
                "app_version": self.app_version,
                "platform": std::env::consts::OS,
            });
            let signature_parts = [
                access_token.as_str(),
                state.device_id.as_str(),
                "snapshot",
                "0",
                snapshot_id.as_str(),
                page_text.as_str(),
                page_size_text.as_str(),
                self.app_version.as_str(),
                std::env::consts::OS,
                "",
                "",
                "",
                "",
                "",
            ];
            match self
                .request(
                    &key_pair,
                    "/license/usage-records",
                    payload,
                    Some(&access_token),
                    &signature_parts,
                )
                .await
            {
                Ok(data) => break data,
                Err(error) if error.is_expired_license() => {
                    self.clear_local_authorization(&mut state, &mut secret)
                        .await?;
                    return Err(Error::Provider("卡密已过期，已自动退出授权".into()));
                }
                Err(LicenseFailure::Api { code, .. })
                    if (code == "1021" || code == "1006") && !refresh_retried =>
                {
                    refresh_retried = true;
                    if self
                        .refresh_with_reactivation(&mut state, &mut secret, &key_pair)
                        .await?
                        == RecoveryOutcome::LicenseExpired
                    {
                        return Err(Error::Provider("卡密已过期，已自动退出授权".into()));
                    }
                }
                Err(LicenseFailure::Api {
                    code,
                    retry_after_secs,
                    ..
                }) if code == "429" && rate_limit_retries < 3 => {
                    rate_limit_retries += 1;
                    tokio::time::sleep(Duration::from_secs(retry_after_secs.unwrap_or(1).max(1)))
                        .await;
                }
                Err(error) => return Err(error.into_error()),
            }
        };

        self.save(&state, &secret)?;
        let object = data
            .as_object()
            .ok_or_else(|| Error::Provider("授权服务使用明细响应格式无效".into()))?;
        let items: Vec<serde_json::Value> = object
            .get("items")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|item| public_data(&item))
            .collect();
        let total = json_u64(object.get("total"))
            .unwrap_or(items.len() as u64)
            .max(items.len() as u64);
        let response_page = json_u64(object.get("page"))
            .and_then(|value| u32::try_from(value).ok())
            .filter(|value| *value > 0)
            .unwrap_or(page);
        let response_page_size =
            json_u64(object.get("page_size").or_else(|| object.get("pageSize")))
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
                .unwrap_or(page_size);
        let response_snapshot_id = object
            .get("sync")
            .and_then(serde_json::Value::as_object)
            .and_then(|sync| sync.get("snapshot_id").or_else(|| sync.get("snapshotId")))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&snapshot_id)
            .to_string();

        Ok(UsageRecordsPage {
            items,
            total,
            page: response_page,
            page_size: response_page_size,
            summary: public_data(object.get("summary").unwrap_or(&serde_json::Value::Null)),
            snapshot_id: response_snapshot_id,
        })
    }

    pub async fn logout(&self) -> Result<LicenseStatus> {
        let _operation = self.operation.lock().await;
        let mut state = self.load_state()?;
        let mut secret = self.load_secret(&state).unwrap_or_default();
        self.clear_local_authorization(&mut state, &mut secret)
            .await?;
        Ok(public_status(&state))
    }

    pub async fn unbind(&self, code: &str) -> Result<LicenseStatus> {
        let _operation = self.operation.lock().await;
        let code = code.trim();
        if code.is_empty() {
            return Err(Error::Config("请输入激活码".into()));
        }
        let mut state = self.load_state()?;
        let mut secret = self.load_secret(&state)?;
        let device_id = if state.device_id.is_empty() {
            self.store.installation_id().await?
        } else {
            state.device_id.clone()
        };
        state.device_id = device_id.clone();
        let mut payload = serde_json::json!({
            "license_code": code,
            "device_id": device_id,
            "app_version": self.app_version,
            "platform": std::env::consts::OS,
        });
        let response = if secret.access_token.is_empty() || secret.private_key_pkcs8.is_empty() {
            self.request_recovery(
                "/license/unbind-device",
                payload,
                &[
                    code,
                    &state.device_id,
                    &self.app_version,
                    std::env::consts::OS,
                ],
            )
            .await
        } else {
            payload["access_token"] = secret.access_token.clone().into();
            payload["license_token"] = secret.access_token.clone().into();
            let key_pair = self.key_pair(&secret)?;
            self.request(
                &key_pair,
                "/license/unbind-device",
                payload,
                Some(&secret.access_token),
                &[
                    &secret.access_token,
                    code,
                    &state.device_id,
                    &self.app_version,
                    std::env::consts::OS,
                ],
            )
            .await
        };
        response.map_err(LicenseFailure::into_error)?;
        self.clear_local_authorization(&mut state, &mut secret)
            .await?;
        Ok(public_status(&state))
    }

    pub async fn require_active(&self) -> Result<()> {
        let state = self.load_state()?;
        if !state.status.eq_ignore_ascii_case("active") {
            return Err(Error::Provider(
                "本地模型服务需要有效授权，请在 Cursor Way 中激活或同步授权".into(),
            ));
        }
        if !token_expires_soon(state.access_token_expires_at.as_deref()) {
            return Ok(());
        }
        let refreshed = self.sync().await?;
        if refreshed.activated && !token_expires_soon(refreshed.access_token_expires_at.as_deref())
        {
            Ok(())
        } else {
            Err(Error::Provider(
                "本地模型服务授权已过期，请重新激活或同步授权".into(),
            ))
        }
    }

    async fn sync_request(
        &self,
        state: &StoredState,
        secret: &StoredSecret,
        key_pair: &Ed25519KeyPair,
    ) -> std::result::Result<serde_json::Value, LicenseFailure> {
        if secret.access_token.is_empty() {
            return Err(LicenseFailure::Local(Error::Config("请先激活授权".into())));
        }
        let payload = serde_json::json!({
            "access_token": secret.access_token,
            "license_token": secret.access_token,
            "device_id": state.device_id,
            "app_version": self.app_version,
            "platform": std::env::consts::OS,
        });
        self.request(
            key_pair,
            "/license/sync",
            payload,
            Some(&secret.access_token),
            &[
                &secret.access_token,
                &state.device_id,
                &self.app_version,
                std::env::consts::OS,
            ],
        )
        .await
    }

    async fn refresh(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
        key_pair: &Ed25519KeyPair,
    ) -> std::result::Result<(), LicenseFailure> {
        if secret.refresh_token.is_empty() {
            return Err(LicenseFailure::Local(Error::Config(
                "授权已过期，请重新激活".into(),
            )));
        }
        let payload = serde_json::json!({
            "refresh_token": secret.refresh_token,
            "device_id": state.device_id,
            "app_version": self.app_version,
            "platform": std::env::consts::OS,
        });
        let data = self
            .request(
                key_pair,
                "/license/refresh",
                payload,
                None,
                &[
                    &secret.refresh_token,
                    &state.device_id,
                    &self.app_version,
                    std::env::consts::OS,
                ],
            )
            .await?;
        let license_code = secret.license_code.clone();
        Self::apply_refresh_response(state, secret, &license_code, Ok(data))
            .map_err(LicenseFailure::Local)?;
        self.save(state, secret).map_err(LicenseFailure::Local)
    }

    async fn refresh_with_reactivation(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
        key_pair: &Ed25519KeyPair,
    ) -> Result<RecoveryOutcome> {
        if token_is_expired(state.refresh_token_expires_at.as_deref()) {
            return self
                .reactivate_with_saved_code(state, secret, key_pair)
                .await;
        }

        match self.refresh(state, secret, key_pair).await {
            Ok(()) => Ok(RecoveryOutcome::Ready),
            Err(error) if error.is_expired_license() => {
                self.clear_local_authorization(state, secret).await?;
                Ok(RecoveryOutcome::LicenseExpired)
            }
            Err(error) if error.is_invalid_refresh_token() => {
                self.reactivate_with_saved_code(state, secret, key_pair)
                    .await
            }
            Err(error) => Err(error.into_error()),
        }
    }

    async fn reactivate_with_saved_code(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
        key_pair: &Ed25519KeyPair,
    ) -> Result<RecoveryOutcome> {
        let code = secret.license_code.clone();
        if code.is_empty() {
            return Err(Error::Provider(
                "授权令牌已失效，且本地没有可用于自动重新激活的激活码，请联系客服".into(),
            ));
        }
        match self
            .activate_with_identity(state, secret, key_pair, &code)
            .await
        {
            Ok(()) => Ok(RecoveryOutcome::Ready),
            Err(error) if is_expired_license_message(&error.to_string()) => {
                self.clear_local_authorization(state, secret).await?;
                Ok(RecoveryOutcome::LicenseExpired)
            }
            Err(error) => Err(reactivation_error(error)),
        }
    }

    async fn clear_local_authorization(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
    ) -> Result<()> {
        let hook = self.before_logout.read().await.clone();
        if let Some(hook) = hook {
            hook().await?;
        }
        clear_authorization_state(state, secret);
        self.save(state, secret)?;
        self.store.clear_models().await
    }

    fn ensure_identity(
        &self,
        state: &mut StoredState,
        secret: &mut StoredSecret,
        device_id: &str,
    ) -> Result<Ed25519KeyPair> {
        state.protocol_version = PROTOCOL_VERSION;
        state.device_id = device_id.into();
        if !secret.private_key_pkcs8.is_empty() && !state.device_public_key.is_empty() {
            return self.key_pair(secret);
        }
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| Error::Config("无法生成授权设备密钥".into()))?;
        let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
            .map_err(|_| Error::Config("生成的授权设备密钥无效".into()))?;
        state.device_public_key = URL_SAFE_NO_PAD.encode(key_pair.public_key().as_ref());
        secret.private_key_pkcs8 = URL_SAFE_NO_PAD.encode(pkcs8.as_ref());
        Ok(key_pair)
    }

    fn key_pair(&self, secret: &StoredSecret) -> Result<Ed25519KeyPair> {
        let bytes = URL_SAFE_NO_PAD
            .decode(&secret.private_key_pkcs8)
            .map_err(|_| Error::Config("本地授权设备密钥格式无效，请重新激活".into()))?;
        Ed25519KeyPair::from_pkcs8(&bytes)
            .map_err(|_| Error::Config("本地授权设备密钥无效，请重新激活".into()))
    }

    async fn request(
        &self,
        key_pair: &Ed25519KeyPair,
        endpoint: &str,
        mut payload: serde_json::Value,
        bearer: Option<&str>,
        parts: &[&str],
    ) -> std::result::Result<serde_json::Value, LicenseFailure> {
        let nonce = random_text(24).map_err(LicenseFailure::Local)?;
        let request_id = uuid::Uuid::new_v4().to_string();
        let timestamp = Utc::now().timestamp();
        let object = payload.as_object_mut().ok_or_else(|| {
            LicenseFailure::Local(Error::Config("license request is invalid".into()))
        })?;
        object.insert("protocol_version".into(), PROTOCOL_VERSION.into());
        object.insert("timestamp".into(), timestamp.into());
        object.insert("nonce".into(), nonce.clone().into());
        object.insert("request_id".into(), request_id.clone().into());
        let signature = key_pair.sign(&request_message(
            endpoint,
            timestamp,
            &nonce,
            &request_id,
            parts,
        ));
        object.insert(
            "device_signature".into(),
            URL_SAFE_NO_PAD.encode(signature.as_ref()).into(),
        );
        self.send(endpoint, payload, bearer, &request_id).await
    }

    async fn request_recovery(
        &self,
        endpoint: &str,
        mut payload: serde_json::Value,
        parts: &[&str],
    ) -> std::result::Result<serde_json::Value, LicenseFailure> {
        let nonce = random_text(24).map_err(LicenseFailure::Local)?;
        let request_id = uuid::Uuid::new_v4().to_string();
        let timestamp = Utc::now().timestamp();
        let object = payload.as_object_mut().ok_or_else(|| {
            LicenseFailure::Local(Error::Config("license request is invalid".into()))
        })?;
        object.insert("protocol_version".into(), PROTOCOL_VERSION.into());
        object.insert("timestamp".into(), timestamp.into());
        object.insert("nonce".into(), nonce.clone().into());
        object.insert("request_id".into(), request_id.clone().into());
        let _ = parts;
        self.send(endpoint, payload, None, &request_id).await
    }

    async fn send(
        &self,
        endpoint: &str,
        payload: serde_json::Value,
        bearer: Option<&str>,
        request_id: &str,
    ) -> std::result::Result<serde_json::Value, LicenseFailure> {
        let client = self
            .clients
            .default_client()
            .await
            .map_err(LicenseFailure::Local)?;
        let mut request = client
            .post(format!("{API_BASE}{endpoint}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("X-Cursor-Protocol-Version", "2")
            .header(
                header::USER_AGENT,
                format!("cursor-way/{}", self.app_version),
            )
            .json(&payload)
            .timeout(Duration::from_secs(30));
        if let Some(token) = bearer.filter(|token| !token.is_empty()) {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(|error| {
            LicenseFailure::Local(
                activation_transport_error(endpoint).unwrap_or_else(|| error.into()),
            )
        })?;
        let status = response.status();
        let headers = response.headers().clone();
        let retry_after_secs = headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok());
        let body = response
            .bytes()
            .await
            .map_err(|error| LicenseFailure::Local(error.into()))?;
        if body.len() > 2 * 1024 * 1024 {
            return Err(LicenseFailure::Local(Error::Provider(
                "授权服务响应超过安全上限".into(),
            )));
        }
        if !status.is_success() && !headers.contains_key("X-Cursor-Response-Signature") {
            let retry_after = headers
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| format!("，请在 {value} 秒后重试"))
                .unwrap_or_default();
            return Err(LicenseFailure::Api {
                code: status.as_u16().to_string(),
                message: format!("{}{retry_after}", http_message(status)),
                retry_after_secs: (status == StatusCode::TOO_MANY_REQUESTS)
                    .then_some(retry_after_secs.unwrap_or(1)),
            });
        }
        verify_response(&headers, &body, request_id).map_err(LicenseFailure::Local)?;
        let envelope: RemoteEnvelope = serde_json::from_slice(&body)
            .map_err(|_| LicenseFailure::Local(Error::Provider("授权服务响应格式无效".into())))?;
        let code = json_code(&envelope.code);
        if !response_is_accepted(endpoint, status, &code) {
            return Err(LicenseFailure::Api {
                retry_after_secs: (code == "429").then_some(retry_after_secs.unwrap_or(1)),
                code: if code.is_empty() {
                    status.as_u16().to_string()
                } else {
                    code
                },
                message: if envelope.msg.trim().is_empty() {
                    http_message(status).into()
                } else {
                    envelope.msg
                },
            });
        }
        Ok(envelope.data)
    }

    fn apply_refresh_response(
        state: &mut StoredState,
        secret: &mut StoredSecret,
        license_code: &str,
        response: std::result::Result<serde_json::Value, LicenseFailure>,
    ) -> Result<()> {
        let data = response.map_err(LicenseFailure::into_error)?;
        Self::apply_response(state, secret, license_code, data).map(|_| ())
    }

    fn apply_response(
        state: &mut StoredState,
        secret: &mut StoredSecret,
        license_code: &str,
        data: serde_json::Value,
    ) -> Result<Option<Vec<ModelConfigInput>>> {
        let object = data
            .as_object()
            .ok_or_else(|| Error::Provider("授权服务响应缺少授权数据".into()))?;
        let access = string_value(object.get("access_token"))
            .or_else(|| string_value(object.get("license_token")))
            .unwrap_or_else(|| secret.access_token.clone());
        let refresh = string_value(object.get("refresh_token"))
            .unwrap_or_else(|| secret.refresh_token.clone());
        if access.is_empty() || refresh.is_empty() {
            return Err(Error::Provider("授权服务未返回完整令牌".into()));
        }
        let status = string_value(object.get("status")).unwrap_or_else(|| "active".into());
        let models = match data.get("model_groups") {
            Some(groups)
                if status.eq_ignore_ascii_case("quota_exceeded")
                    && groups.as_array().is_some_and(Vec::is_empty) =>
            {
                None
            }
            Some(groups) => Some(remote_model_inputs_from_value(groups, &access)?),
            None => None,
        };
        secret.access_token = access;
        secret.refresh_token = refresh;
        secret.license_code = license_code.into();
        state.protocol_version = PROTOCOL_VERSION;
        state.status = status;
        state.license_code_masked = string_value(object.get("license_code_masked"))
            .unwrap_or_else(|| mask_code(license_code));
        state.access_token_expires_at = string_value(object.get("access_token_expires_at"));
        state.refresh_token_expires_at = string_value(object.get("refresh_token_expires_at"));
        state.poll_interval_seconds = number_value(object.get("poll_interval"))
            .or_else(|| number_value(object.get("poll_interval_seconds")))
            .unwrap_or(60)
            .clamp(60, 300);
        state.synced_at_ms = Some(Utc::now().timestamp_millis());
        let previous_groups = state.data.get("model_groups").cloned();
        state.data = stored_data(data);
        if state.data.get("model_groups").is_none() {
            if let (Some(groups), Some(object)) = (previous_groups, state.data.as_object_mut()) {
                object.insert("model_groups".into(), groups);
            }
        }
        Ok(models)
    }

    fn load_state(&self) -> Result<StoredState> {
        match fs::read(&*self.state_path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| Error::Config("本地授权状态格式无效，请重新激活".into())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(StoredState {
                protocol_version: PROTOCOL_VERSION,
                status: "inactive".into(),
                data: serde_json::json!({}),
                ..StoredState::default()
            }),
            Err(error) => Err(error.into()),
        }
    }

    fn load_secret(&self, state: &StoredState) -> Result<StoredSecret> {
        if state.secret.is_empty() {
            return Ok(StoredSecret::default());
        }
        let plaintext = vault::unprotect(&state.secret)?;
        serde_json::from_slice(&plaintext)
            .map_err(|_| Error::Config("本地授权密钥无法读取，请重新激活".into()))
    }

    fn save(&self, state: &StoredState, secret: &StoredSecret) -> Result<()> {
        let mut state = state.clone();
        let secret = serde_json::to_vec(secret)?;
        state.secret = vault::protect(&secret)?;
        let bytes = serde_json::to_vec_pretty(&state)?;
        let directory = self
            .state_path
            .parent()
            .ok_or_else(|| Error::Config("license state path has no parent".into()))?;
        fs::create_dir_all(directory)?;
        let temporary = self.state_path.with_extension("json.tmp");
        fs::write(&temporary, bytes)?;
        fs::rename(&temporary, &*self.state_path)?;
        Ok(())
    }
}

impl Clone for StoredState {
    fn clone(&self) -> Self {
        Self {
            protocol_version: self.protocol_version,
            device_id: self.device_id.clone(),
            device_public_key: self.device_public_key.clone(),
            secret: self.secret.clone(),
            status: self.status.clone(),
            license_code_masked: self.license_code_masked.clone(),
            access_token_expires_at: self.access_token_expires_at.clone(),
            refresh_token_expires_at: self.refresh_token_expires_at.clone(),
            synced_at_ms: self.synced_at_ms,
            poll_interval_seconds: self.poll_interval_seconds,
            data: self.data.clone(),
        }
    }
}

fn public_status(state: &StoredState) -> LicenseStatus {
    LicenseStatus {
        status: state.status.clone(),
        activated: state.status.eq_ignore_ascii_case("active"),
        license_code_masked: state.license_code_masked.clone(),
        access_token_expires_at: state.access_token_expires_at.clone(),
        refresh_token_expires_at: state.refresh_token_expires_at.clone(),
        synced_at_ms: state.synced_at_ms,
        poll_interval_seconds: state.poll_interval_seconds,
        data: public_data(&state.data),
    }
}

fn saved_license_code(secret: &StoredSecret) -> Result<&str> {
    if secret.license_code.is_empty() {
        return Err(Error::Config("本地没有保存激活码，请重新激活".into()));
    }
    Ok(&secret.license_code)
}

fn request_message(
    endpoint: &str,
    timestamp: i64,
    nonce: &str,
    request_id: &str,
    parts: &[&str],
) -> Vec<u8> {
    let mut lines = vec![
        "CURSOR-LICENSE-REQUEST-V2".to_string(),
        "POST".to_string(),
        endpoint.to_string(),
        timestamp.to_string(),
        nonce.to_string(),
        request_id.to_string(),
    ];
    lines.extend(
        parts
            .iter()
            .map(|part| URL_SAFE_NO_PAD.encode(part.as_bytes())),
    );
    lines.join("\n").into_bytes()
}

fn verify_response(
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
    request_id: &str,
) -> Result<()> {
    if header_value(headers, "X-Cursor-Signature-Version") != "2"
        || header_value(headers, "X-Cursor-Signing-Key-Id") != RESPONSE_KEY_ID
        || header_value(headers, "X-Cursor-Request-Id") != request_id
    {
        return Err(Error::Provider("授权服务响应安全校验失败".into()));
    }
    let timestamp = header_value(headers, "X-Cursor-Response-Timestamp");
    let timestamp = timestamp
        .parse::<i64>()
        .map_err(|_| Error::Provider("授权服务响应时间无效".into()))?;
    if (Utc::now().timestamp() - timestamp).unsigned_abs() > 120 {
        return Err(Error::Provider(
            "授权服务响应时间已过期，请检查系统时间".into(),
        ));
    }
    let signature = URL_SAFE_NO_PAD
        .decode(header_value(headers, "X-Cursor-Response-Signature"))
        .map_err(|_| Error::Provider("授权服务响应签名无效".into()))?;
    let public_key = URL_SAFE_NO_PAD
        .decode(RESPONSE_PUBLIC_KEY)
        .map_err(|_| Error::Config("内置授权响应公钥无效".into()))?;
    let body_hash = hex::encode(Sha256::digest(body));
    let message = format!("CURSOR-LICENSE-RESPONSE-V2\n{timestamp}\n{request_id}\n{body_hash}");
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(message.as_bytes(), &signature)
        .map_err(|_| Error::Provider("授权服务响应签名不匹配".into()))
}

fn random_text(bytes: usize) -> Result<String> {
    let mut value = vec![0; bytes];
    ring::rand::SecureRandom::fill(&SystemRandom::new(), &mut value)
        .map_err(|_| Error::Config("无法生成授权随机数".into()))?;
    Ok(URL_SAFE_NO_PAD.encode(value))
}

fn parsed_token_expiry(value: Option<&str>) -> Option<DateTime<Utc>> {
    let Some(value) = value else { return None };
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|value| value.with_timezone(&Utc))
        .or_else(|| {
            DateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%z")
                .ok()
                .map(|value| value.with_timezone(&Utc))
        })
        .or_else(|| {
            NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S")
                .ok()
                .and_then(|value| Local.from_local_datetime(&value).single())
                .map(|value| value.with_timezone(&Utc))
        })
}

fn token_is_expired(value: Option<&str>) -> bool {
    parsed_token_expiry(value)
        .map(|expires_at| expires_at.timestamp() <= Utc::now().timestamp())
        .unwrap_or(false)
}

fn token_expires_soon(value: Option<&str>) -> bool {
    parsed_token_expiry(value)
        .map(|expires_at| {
            expires_at.timestamp() - Utc::now().timestamp() <= TOKEN_REFRESH_MARGIN_SECONDS
        })
        .unwrap_or(true)
}

fn json_code(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(value) => value.trim().to_string(),
        serde_json::Value::Number(value) => value.to_string(),
        _ => String::new(),
    }
}

fn response_is_accepted(endpoint: &str, status: StatusCode, code: &str) -> bool {
    status.is_success() && (code == "1" || (endpoint == "/license/sync" && code == "1011"))
}

fn string_value(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn number_value(value: Option<&serde_json::Value>) -> Option<u64> {
    value.and_then(serde_json::Value::as_u64)
}

fn json_u64(value: Option<&serde_json::Value>) -> Option<u64> {
    value.and_then(|value| {
        value.as_u64().or_else(|| {
            value
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .and_then(|value| value.parse().ok())
        })
    })
}

fn header_value<'a>(headers: &'a reqwest::header::HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim()
}

fn mask_code(value: &str) -> String {
    let value = value.trim();
    if value.len() <= 8 {
        return "已激活".into();
    }
    format!("{}****{}", &value[..4], &value[value.len() - 4..])
}

fn http_message(status: StatusCode) -> &'static str {
    match status {
        StatusCode::TOO_MANY_REQUESTS => "授权请求过于频繁，请稍后重试",
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => "授权状态无效，请重新激活",
        _ if status.is_server_error() => "授权服务暂时不可用，请稍后重试",
        _ => "授权服务请求失败",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    use crate::network::NetworkClients;

    #[tokio::test]
    async fn logout_hook_stops_services_before_authorization_is_cleared() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("license-test.db").display()
        ))
        .await
        .unwrap();
        let state_path = directory.path().join(STATE_FILE);
        let service = LicenseService {
            clients: NetworkClients::new(store.clone()),
            store,
            app_version: "test".into(),
            state_path: Arc::new(state_path.clone()),
            operation: Arc::new(Mutex::new(())),
            before_logout: Arc::new(RwLock::new(None)),
        };
        let (mut state, mut secret) = active_license();
        service.save(&state, &secret).unwrap();

        let hook_called = Arc::new(AtomicBool::new(false));
        let observed_path = state_path.clone();
        let observed_hook_called = hook_called.clone();
        service
            .set_before_logout_hook(move || {
                let state_path = observed_path.clone();
                let hook_called = observed_hook_called.clone();
                Box::pin(async move {
                    let saved: StoredState = serde_json::from_slice(&fs::read(state_path)?)?;
                    assert_eq!(saved.status, "active");
                    hook_called.store(true, Ordering::SeqCst);
                    Ok(())
                })
            })
            .await;

        service
            .clear_local_authorization(&mut state, &mut secret)
            .await
            .unwrap();

        assert!(hook_called.load(Ordering::SeqCst));
        let saved: StoredState = serde_json::from_slice(&fs::read(state_path).unwrap()).unwrap();
        assert_eq!(saved.status, "inactive");
    }

    #[tokio::test]
    async fn failed_logout_hook_preserves_authorization() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::connect(&format!(
            "sqlite://{}",
            directory.path().join("license-test.db").display()
        ))
        .await
        .unwrap();
        let state_path = directory.path().join(STATE_FILE);
        let service = LicenseService {
            clients: NetworkClients::new(store.clone()),
            store,
            app_version: "test".into(),
            state_path: Arc::new(state_path.clone()),
            operation: Arc::new(Mutex::new(())),
            before_logout: Arc::new(RwLock::new(None)),
        };
        let (mut state, mut secret) = active_license();
        service.save(&state, &secret).unwrap();
        service
            .set_before_logout_hook(|| {
                Box::pin(async { Err(Error::Config("proxy shutdown failed".into())) })
            })
            .await;

        assert!(service
            .clear_local_authorization(&mut state, &mut secret)
            .await
            .is_err());
        let saved: StoredState = serde_json::from_slice(&fs::read(state_path).unwrap()).unwrap();
        assert_eq!(saved.status, "active");
    }

    #[test]
    fn activation_transport_failure_shows_network_recovery_instructions() {
        let error = activation_transport_error("/license/activate").unwrap();
        assert!(matches!(
            error,
            Error::Provider(message) if message == ACTIVATION_NETWORK_ERROR_MESSAGE
        ));
        let error = activation_transport_error("/license/activate").unwrap();
        assert!(matches!(
            reactivation_error(error),
            Error::Provider(message) if message == ACTIVATION_NETWORK_ERROR_MESSAGE
        ));
        assert!(activation_transport_error("/license/refresh").is_none());
    }

    #[test]
    fn only_explicit_license_code_expiry_is_classified_as_expired_license() {
        assert!(is_expired_license_message("卡密已过期"));
        assert!(is_expired_license_message("激活码已过期，请重新购买"));
        assert!(is_expired_license_message("License code expired"));
        assert!(!is_expired_license_message("access_token 已过期"));
        assert!(!is_expired_license_message(
            "refresh_token invalid, expired or revoked"
        ));
        assert!(!is_expired_license_message("License token expired"));
        assert!(!is_expired_license_message("授权服务暂时不可用"));
    }

    fn active_license() -> (StoredState, StoredSecret) {
        (
            StoredState {
                status: "active".into(),
                license_code_masked: "ABCD****WXYZ".into(),
                access_token_expires_at: Some("2026-10-12T12:00:00Z".into()),
                refresh_token_expires_at: Some("2026-11-12T12:00:00Z".into()),
                synced_at_ms: Some(123),
                data: serde_json::json!({"announcement": "existing"}),
                ..StoredState::default()
            },
            StoredSecret {
                access_token: "old-access-token".into(),
                refresh_token: "old-refresh-token".into(),
                license_code: "ABCD1234WXYZ".into(),
                ..StoredSecret::default()
            },
        )
    }

    #[test]
    fn clearing_authorization_removes_tokens_and_profile_but_keeps_device_identity() {
        let (mut state, mut secret) = active_license();
        state.device_id = "device-123".into();
        state.device_public_key = "public-key".into();
        secret.private_key_pkcs8 = "private-key".into();

        clear_authorization_state(&mut state, &mut secret);

        assert_eq!(state.status, "inactive");
        assert!(state.license_code_masked.is_empty());
        assert!(state.access_token_expires_at.is_none());
        assert!(state.refresh_token_expires_at.is_none());
        assert!(state.synced_at_ms.is_none());
        assert_eq!(state.data, serde_json::json!({}));
        assert_eq!(state.device_id, "device-123");
        assert_eq!(state.device_public_key, "public-key");
        assert!(secret.access_token.is_empty());
        assert!(secret.refresh_token.is_empty());
        assert!(secret.license_code.is_empty());
        assert_eq!(secret.private_key_pkcs8, "private-key");
    }

    #[test]
    fn sync_accepts_quota_exceeded_data_without_accepting_other_api_failures() {
        assert!(response_is_accepted(
            "/license/sync",
            StatusCode::OK,
            "1011"
        ));
        assert!(!response_is_accepted(
            "/license/refresh",
            StatusCode::OK,
            "1011"
        ));
        assert!(!response_is_accepted(
            "/license/sync",
            StatusCode::OK,
            "1006"
        ));
        assert!(!response_is_accepted(
            "/license/sync",
            StatusCode::BAD_REQUEST,
            "1011"
        ));
    }

    #[test]
    fn quota_exceeded_sync_data_keeps_system_announcement_public() {
        let (mut state, mut secret) = active_license();
        let models = LicenseService::apply_response(
            &mut state,
            &mut secret,
            "ABCD1234WXYZ",
            serde_json::json!({
                "status": "quota_exceeded",
                "system_announcement": "服务维护通知",
                "agent": {"after_sale_detail": "售后群"},
                "usage": {"used": 10},
                "model_groups": []
            }),
        )
        .unwrap();

        assert!(models.is_none());
        let public = public_status(&state);
        assert_eq!(public.status, "quota_exceeded");
        assert_eq!(public.data["system_announcement"], "服务维护通知");
        assert_eq!(public.data["agent"]["after_sale_detail"], "售后群");
        assert_eq!(public.data["usage"]["used"], 10);
        assert_eq!(public.data["model_groups"], serde_json::json!([]));
    }

    #[test]
    fn accepts_server_local_time_without_an_explicit_offset() {
        let future = (Local::now() + chrono::Duration::minutes(10))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let past = (Local::now() - chrono::Duration::minutes(10))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();

        assert!(!token_expires_soon(Some(&future)));
        assert!(token_expires_soon(Some(&past)));
    }

    #[test]
    fn refresh_expiry_detects_expired_tokens_without_treating_missing_as_expired() {
        let future = (Utc::now() + chrono::Duration::minutes(10)).to_rfc3339();
        let past = (Utc::now() - chrono::Duration::minutes(10)).to_rfc3339();

        assert!(!token_is_expired(Some(&future)));
        assert!(token_is_expired(Some(&past)));
        assert!(!token_is_expired(None));
    }

    #[test]
    fn successful_refresh_updates_access_and_keeps_refresh_token_stable() {
        let (mut state, mut secret) = active_license();
        let response = Ok(serde_json::json!({
            "access_token": "new-access-token",
            "refresh_token": "old-refresh-token",
            "status": "active",
            "access_token_expires_at": "2026-10-13T12:00:00Z",
            "refresh_token_expires_at": "2026-11-12T12:00:00Z",
        }));

        LicenseService::apply_refresh_response(&mut state, &mut secret, "ABCD1234WXYZ", response)
            .unwrap();

        assert_eq!(secret.access_token, "new-access-token");
        assert_eq!(secret.refresh_token, "old-refresh-token");
        assert_eq!(state.status, "active");
        assert_eq!(
            state.access_token_expires_at.as_deref(),
            Some("2026-10-13T12:00:00Z")
        );
    }

    #[test]
    fn rejected_refresh_preserves_active_license_and_existing_tokens() {
        let (mut state, mut secret) = active_license();
        let error_message = "refresh_token invalid, expired or revoked";
        let result = LicenseService::apply_refresh_response(
            &mut state,
            &mut secret,
            "ABCD1234WXYZ",
            Err(LicenseFailure::Api {
                code: "1006".into(),
                message: error_message.into(),
                retry_after_secs: None,
            }),
        );

        assert!(matches!(
            result,
            Err(Error::Provider(message)) if message == error_message
        ));
        assert_eq!(state.status, "active");
        assert_eq!(
            state.access_token_expires_at.as_deref(),
            Some("2026-10-12T12:00:00Z")
        );
        assert_eq!(state.synced_at_ms, Some(123));
        assert_eq!(secret.access_token, "old-access-token");
        assert_eq!(secret.refresh_token, "old-refresh-token");
        assert_eq!(secret.license_code, "ABCD1234WXYZ");
    }

    #[test]
    fn only_invalid_refresh_api_responses_trigger_reactivation() {
        assert!(LicenseFailure::Api {
            code: "1006".into(),
            message: "refresh token invalid".into(),
            retry_after_secs: None,
        }
        .is_invalid_refresh_token());

        assert!(!LicenseFailure::Api {
            code: "500".into(),
            message: "server unavailable".into(),
            retry_after_secs: None,
        }
        .is_invalid_refresh_token());

        assert!(
            !LicenseFailure::Local(Error::Config("network failure".into()))
                .is_invalid_refresh_token()
        );
    }

    #[test]
    fn successful_reactivation_replaces_both_tokens() {
        let (mut state, mut secret) = active_license();
        LicenseService::apply_response(
            &mut state,
            &mut secret,
            "ABCD1234WXYZ",
            serde_json::json!({
                "access_token": "reactivated-access-token",
                "refresh_token": "reactivated-refresh-token",
                "status": "active",
                "access_token_expires_at": "2026-10-14T12:00:00Z",
                "refresh_token_expires_at": "2026-11-13T12:00:00Z",
            }),
        )
        .unwrap();

        assert_eq!(secret.access_token, "reactivated-access-token");
        assert_eq!(secret.refresh_token, "reactivated-refresh-token");
        assert_eq!(secret.license_code, "ABCD1234WXYZ");
        assert_eq!(state.status, "active");
    }

    #[test]
    fn clipboard_code_uses_the_unmasked_saved_license_code() {
        let (_, secret) = active_license();

        assert_eq!(saved_license_code(&secret).unwrap(), "ABCD1234WXYZ");
    }
}
