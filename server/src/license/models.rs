//! Converts signed remote license model groups into local model configuration.

use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{
    model::{ModelConfigInput, ModelType, OPENAI_RESPONSES_ENDPOINT},
    Error, Result,
};

const REMOTE_KEY_SECRET_ENV: &str = "CURSOR_WAY_SIGN_SECRET";
const REMOTE_KEY_SECRET_DEFAULT: &str = "KiroManager@2024#Exchange!Key";

#[derive(Clone, Debug, Default, Deserialize)]
struct RemoteModelGroup {
    #[serde(default)]
    group_id: String,
    #[serde(default)]
    group_name: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_key_encrypted: String,
    #[serde(default)]
    encrypted_api_key: String,
    #[serde(default)]
    openai_endpoint: String,
    #[serde(default)]
    models: Vec<RemoteModel>,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct RemoteModel {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    model_id: String,
    #[serde(default)]
    multiplier: f64,
    #[serde(default)]
    context_window_tokens: u64,
    #[serde(default)]
    max_completion_tokens: u64,
    #[serde(default)]
    anthropic_max_tokens: u64,
    #[serde(default)]
    thinking_budget_tokens: u64,
}

pub(super) fn stored_data(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.into_iter().map(stored_data).collect())
        }
        serde_json::Value::Object(values) => serde_json::Value::Object(
            values
                .into_iter()
                .filter_map(|(key, value)| {
                    let normalized = key.to_ascii_lowercase();
                    if matches!(
                        normalized.as_str(),
                        "help_url" | "purchase_url" | "download_url"
                    ) {
                        return public_business_url(&key, &value);
                    }
                    if matches!(
                        normalized.as_str(),
                        "access_token"
                            | "refresh_token"
                            | "license_token"
                            | "license_code"
                            | "api_key"
                            | "device_signature"
                            | "device_private_key"
                    ) {
                        None
                    } else {
                        Some((key, stored_data(value)))
                    }
                })
                .collect(),
        ),
        value => value,
    }
}

pub(super) fn public_data(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(values) => {
            serde_json::Value::Array(values.iter().map(public_data).collect())
        }
        serde_json::Value::Object(values) => serde_json::Value::Object(
            values
                .iter()
                .filter_map(|(key, value)| {
                    let normalized = key.to_ascii_lowercase();
                    if matches!(
                        normalized.as_str(),
                        "help_url" | "purchase_url" | "download_url"
                    ) {
                        return public_business_url(key, value);
                    }
                    if normalized == "model_groups" {
                        return Some((key.clone(), public_model_groups(value)));
                    }
                    if normalized == "agent" {
                        return Some((key.clone(), public_agent(value)));
                    }
                    if matches!(
                        normalized.as_str(),
                        "access_token"
                            | "refresh_token"
                            | "license_token"
                            | "license_code"
                            | "api_key"
                            | "api_key_encrypted"
                            | "encrypted_api_key"
                            | "latest_version"
                            | "force_update"
                            | "device_signature"
                            | "device_private_key"
                    ) {
                        None
                    } else {
                        Some((key.clone(), public_data(value)))
                    }
                })
                .collect(),
        ),
        value => value.clone(),
    }
}

fn public_agent(value: &serde_json::Value) -> serde_json::Value {
    let Some(object) = value.as_object() else {
        return serde_json::json!({});
    };
    let mut result = serde_json::Map::new();
    for (key, value) in object {
        let normalized = key.to_ascii_lowercase();
        if matches!(
            normalized.as_str(),
            "announcement" | "after_sale_detail" | "announcement_title" | "notice_title"
        ) {
            result.insert(key.clone(), value.clone());
        } else if matches!(
            normalized.as_str(),
            "help_url" | "purchase_url" | "download_url"
        ) {
            if let Some((key, value)) = public_business_url(key, value) {
                result.insert(key, value);
            }
        }
    }
    serde_json::Value::Object(result)
}

fn public_business_url(
    key: &str,
    value: &serde_json::Value,
) -> Option<(String, serde_json::Value)> {
    let url = value.as_str()?.trim();
    let parsed = url::Url::parse(url).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return None;
    }
    Some((
        key.to_string(),
        serde_json::Value::String(parsed.to_string()),
    ))
}

fn public_model_groups(value: &serde_json::Value) -> serde_json::Value {
    let Ok(groups) = serde_json::from_value::<Vec<RemoteModelGroup>>(value.clone()) else {
        return serde_json::json!([]);
    };
    serde_json::Value::Array(
        groups
            .into_iter()
            .map(|group| {
                serde_json::json!({
                    "group_id": group.group_id,
                    "group_name": group.group_name,
                    "provider": group.provider,
                    "model_count": group.models.len(),
                })
            })
            .collect(),
    )
}

pub(super) fn remote_model_inputs_from_value(
    groups: &serde_json::Value,
    license_token: &str,
) -> Result<Vec<ModelConfigInput>> {
    let groups: Vec<RemoteModelGroup> = serde_json::from_value(groups.clone())
        .map_err(|_| Error::Provider("授权服务器返回的模型配置格式无效".into()))?;
    remote_model_inputs(&groups, license_token)
}

fn remote_model_inputs(
    groups: &[RemoteModelGroup],
    license_token: &str,
) -> Result<Vec<ModelConfigInput>> {
    let mut inputs = Vec::new();
    for group in groups {
        let model_type = match group.provider.trim().to_ascii_lowercase().as_str() {
            "openai" => ModelType::OpenAi,
            "anthropic" => ModelType::Anthropic,
            _ => continue,
        };
        let base_url = group.base_url.trim();
        let encrypted = if group.api_key_encrypted.trim().is_empty() {
            group.encrypted_api_key.trim()
        } else {
            group.api_key_encrypted.trim()
        };
        let api_key = if encrypted.is_empty() {
            group.api_key.trim().to_string()
        } else {
            decrypt_remote_key(encrypted, license_token).map_err(|error| {
                Error::Provider(format!(
                    "授权模型 key 解密失败（分组 {}）：{error}",
                    group.group_id
                ))
            })?
        };
        if base_url.is_empty() || api_key.trim().is_empty() {
            continue;
        }
        let group_name = if group.group_name.trim().is_empty() {
            group.group_id.trim()
        } else {
            group.group_name.trim()
        };
        for model in &group.models {
            let model_id = model.model_id.trim();
            if model_id.is_empty() {
                continue;
            }
            let display_name = if model.display_name.trim().is_empty() {
                model_id
            } else {
                model.display_name.trim()
            };
            let multiplier = if model.multiplier > 0.0 {
                model.multiplier
            } else {
                1.0
            };
            inputs.push(ModelConfigInput {
                sort_order: i64::try_from(inputs.len() + 1)
                    .map_err(|_| Error::Config("授权模型数量过多".into()))?,
                display_name: display_name.into(),
                group_name: (!group_name.is_empty()).then(|| group_name.to_string()),
                model_type,
                base_url: base_url.into(),
                use_full_url: false,
                api_key: api_key.trim().into(),
                tooltip_data: format!("倍率：{}x", format_multiplier(multiplier)),
                model_id: model_id.into(),
                reasoning_effort: (model_type == ModelType::OpenAi).then(|| "medium".into()),
                openai_endpoint: if model_type == ModelType::OpenAi {
                    let endpoint = group.openai_endpoint.trim();
                    if endpoint.is_empty() {
                        OPENAI_RESPONSES_ENDPOINT.into()
                    } else {
                        endpoint.into()
                    }
                } else {
                    String::new()
                },
                openai_extra_params_enabled: false,
                openai_extra_params: serde_json::json!({}),
                custom_headers_enabled: false,
                custom_headers: serde_json::json!({}),
                anthropic_extra_params_enabled: false,
                anthropic_extra_params: serde_json::json!({}),
                context_window_tokens: positive_value(model.context_window_tokens),
                max_request_bytes: None,
                max_completion_tokens: positive_value(model.max_completion_tokens),
                anthropic_max_tokens: positive_value(model.anthropic_max_tokens),
                anthropic_thinking_effort: (model_type == ModelType::Anthropic)
                    .then(|| "xhigh".into()),
                thinking_budget_tokens: positive_value(model.thinking_budget_tokens),
            });
        }
    }
    if inputs.is_empty() {
        return Err(Error::Provider("授权服务器未返回可用模型配置".into()));
    }
    Ok(inputs)
}

fn decrypt_remote_key(value: &str, license_token: &str) -> std::result::Result<String, String> {
    let value = value.trim();
    let Some(encoded) = value.strip_prefix("v1:") else {
        return Ok(value.into());
    };
    let decoded = [&URL_SAFE_NO_PAD, &URL_SAFE, &STANDARD_NO_PAD, &STANDARD]
        .into_iter()
        .find_map(|engine| engine.decode(encoded).ok())
        .ok_or_else(|| "加密 key 格式无效".to_string())?;
    if decoded.len() <= 12 {
        return Err("加密 key 格式无效".into());
    }
    let secret = format!("{}|{}", remote_key_secret(), license_token.trim());
    let key = Sha256::digest(secret.as_bytes());
    let unbound =
        UnboundKey::new(&AES_256_GCM, key.as_ref()).map_err(|_| "加密 key 密钥无效".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(&decoded[..12])
        .map_err(|_| "加密 key 格式无效".to_string())?;
    let mut ciphertext = decoded[12..].to_vec();
    let plaintext = key
        .open_in_place(nonce, Aad::empty(), &mut ciphertext)
        .map_err(|_| "加密 key 解密失败".to_string())?;
    String::from_utf8(plaintext.to_vec()).map_err(|_| "加密 key 内容无效".to_string())
}

fn remote_key_secret() -> String {
    std::env::var(REMOTE_KEY_SECRET_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| REMOTE_KEY_SECRET_DEFAULT.into())
}

fn format_multiplier(value: f64) -> String {
    let formatted = format!("{value:.4}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.contains('.') {
        trimmed.into()
    } else {
        format!("{trimmed}.0")
    }
}

fn positive_value(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encrypt_remote_key(value: &str, license_token: &str) -> String {
        let secret = format!("{}|{license_token}", remote_key_secret());
        let digest = Sha256::digest(secret.as_bytes());
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, digest.as_ref()).unwrap());
        let nonce_bytes = [7_u8; 12];
        let nonce = Nonce::assume_unique_for_key(nonce_bytes);
        let mut ciphertext = value.as_bytes().to_vec();
        key.seal_in_place_append_tag(nonce, Aad::empty(), &mut ciphertext)
            .unwrap();
        let mut payload = nonce_bytes.to_vec();
        payload.extend(ciphertext);
        format!("v1:{}", STANDARD_NO_PAD.encode(payload))
    }

    #[test]
    fn decrypts_remote_api_key_compatible_with_go_format() {
        let encrypted = encrypt_remote_key("sk-test", "license-token");
        assert_eq!(
            decrypt_remote_key(&encrypted, "license-token").unwrap(),
            "sk-test"
        );
        assert!(decrypt_remote_key(&encrypted, "wrong-token").is_err());
    }

    #[test]
    fn maps_remote_groups_to_model_inputs() {
        let groups = vec![RemoteModelGroup {
            group_id: "group-1".into(),
            group_name: "远程分组".into(),
            provider: "openai".into(),
            base_url: "https://example.com".into(),
            api_key: "sk-test".into(),
            models: vec![RemoteModel {
                display_name: "Test Model".into(),
                model_id: "test-model".into(),
                multiplier: 1.5,
                context_window_tokens: 128_000,
                max_completion_tokens: 8_192,
                ..RemoteModel::default()
            }],
            ..RemoteModelGroup::default()
        }];

        let models = remote_model_inputs(&groups, "license-token").unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].group_name.as_deref(), Some("远程分组"));
        assert_eq!(models[0].tooltip_data, "倍率：1.5x");
        assert_eq!(models[0].openai_endpoint, OPENAI_RESPONSES_ENDPOINT);
        assert_eq!(models[0].context_window_tokens, Some(128_000));
        assert_eq!(models[0].max_completion_tokens, Some(8_192));
        assert_eq!(models[0].max_request_bytes, None);
    }

    #[test]
    fn public_license_data_only_exposes_model_group_summary() {
        let data = serde_json::json!({
            "announcement": "hello",
            "model_groups": [{
                "group_id": "group-1",
                "group_name": "Group",
                "provider": "openai",
                "api_key_encrypted": "v1:secret",
                "models": [{ "model_id": "private-model" }]
            }]
        });

        let public = public_data(&data);
        assert_eq!(public["announcement"], "hello");
        assert_eq!(public["model_groups"][0]["model_count"], 1);
        let serialized = public.to_string();
        assert!(!serialized.contains("secret"));
        assert!(!serialized.contains("private-model"));
    }

    #[test]
    fn public_license_data_keeps_server_business_links_only() {
        let data = serde_json::json!({
            "agent": {
                "announcement": "公告",
                "after_sale_detail": "售后",
                "help_url": "https://example.invalid/help",
                "purchase_url": "https://example.invalid/buy",
                "download_url": "file:///private/build.exe",
                "bad_url": "javascript:alert(1)",
                "username": "author"
            },
            "help_url": "https://example.invalid/help",
            "purchase_url": "https://example.invalid/buy",
            "download_url": "https://example.invalid/download"
        });

        let serialized = public_data(&data).to_string();
        assert!(serialized.contains("公告"));
        assert!(serialized.contains("售后"));
        assert!(serialized.contains("https://example.invalid/help"));
        assert!(serialized.contains("https://example.invalid/buy"));
        assert!(serialized.contains("https://example.invalid/download"));
        assert!(!serialized.contains("file:///"));
        assert!(!serialized.contains("javascript:alert"));
        assert!(!serialized.contains("author"));
    }
}
