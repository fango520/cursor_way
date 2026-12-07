//! Defines the provider interface and exports provider implementations.
mod anthropic;
mod attempt;
mod event;
mod normalize;
mod openai_chat;
mod openai_responses;
mod recorder;
mod request_template;
mod router;

use std::pin::Pin;

use futures_util::Stream;
use tokio_util::sync::CancellationToken;

use crate::{model::ModelInvocation, Result};

pub use anthropic::AnthropicProvider;
pub use event::*;
pub use openai_chat::OpenAiChatProvider;
pub use openai_responses::OpenAiResponsesProvider;
pub use recorder::CallRecorder;
pub use router::{build as build_provider, ProviderRouter};

pub type ProviderStream = Pin<Box<dyn Stream<Item = Result<ModelEvent>> + Send>>;

pub(crate) const REQUEST_TOO_LARGE_MARKER: &str = "[upstream-request-too-large]";
pub(crate) const REQUEST_BODY_LIMIT_MARKER: &str = "[request-body-limit]";
pub(crate) const REQUEST_TOO_LARGE_MESSAGE: &str =
    "请求体超过上游限制。请减少截图数量或降低分辨率，缩小引用范围，或切换到支持更大请求的模型。";
pub(crate) const UPSTREAM_RELAY_FAILURE_MARKER: &str = "[upstream-relay-failure]";
pub(crate) const TOOL_REFUSAL_MARKER: &str = "[upstream-tool-refusal]";
pub(crate) const TOOL_REFUSAL_MESSAGE: &str =
    "The upstream model refused this tool turn. No tools were executed.";
pub(crate) const UPSTREAM_RELAY_FAILURE_MESSAGE: &str =
    "上游请求失败。请在上游后台查看错误详情。若请求过大，请分批发送或减少截图。";
pub(crate) const AUTHENTICATION_ERROR_TITLE: &str = "上游拒绝了模型请求的身份验证";
pub(crate) const AUTHENTICATION_ERROR_HELP: &str =
    "请核对当前模型配置中的 API 密钥，再到 Cursor Way 的「模型测试」中选择该模型并重试。";
pub(crate) const QUOTA_ERROR_MARKER: &str = "[upstream-quota-exhausted]";
pub(crate) const RATE_LIMIT_ERROR_MARKER: &str = "[upstream-rate-limit]";
pub(crate) const PERMISSION_ERROR_MARKER: &str = "[upstream-permission-denied]";

fn request_body_limit_error(actual: usize, limit: u64) -> crate::Error {
    crate::Error::Provider(format!(
        "{REQUEST_BODY_LIMIT_MARKER} 本次请求为 {actual} 字节，当前模型上限为 {limit} 字节。"
    ))
}

fn permission_error() -> crate::Error {
    crate::Error::Provider(format!(
        "HTTP 403 {PERMISSION_ERROR_MARKER} 上游拒绝了此模型请求"
    ))
}

fn authentication_error() -> crate::Error {
    crate::Error::Provider(format!(
        "{AUTHENTICATION_ERROR_TITLE}（HTTP 401）。{AUTHENTICATION_ERROR_HELP}"
    ))
}

fn quota_error(label: &str) -> crate::Error {
    crate::Error::Provider(format!("{label} {QUOTA_ERROR_MARKER} 上游额度已用完"))
}

fn rate_limit_error(label: &str) -> crate::Error {
    crate::Error::Provider(format!(
        "{label} 429 {RATE_LIMIT_ERROR_MARKER} 上游请求过于频繁"
    ))
}

pub(crate) fn request_too_large_error(label: &str) -> crate::Error {
    crate::Error::Provider(format!(
        "{label} 413 {REQUEST_TOO_LARGE_MARKER} {REQUEST_TOO_LARGE_MESSAGE}"
    ))
}

pub(crate) fn upstream_relay_failure_error(label: &str) -> crate::Error {
    crate::Error::Provider(format!(
        "{label} {UPSTREAM_RELAY_FAILURE_MARKER} {UPSTREAM_RELAY_FAILURE_MESSAGE}"
    ))
}

pub(crate) fn is_request_too_large_error(error: &crate::Error) -> bool {
    matches!(error, crate::Error::Provider(message) if message.contains(REQUEST_TOO_LARGE_MARKER))
}

pub(crate) fn error_code(error: &crate::Error) -> &'static str {
    use crate::Error;

    match error {
        Error::Provider(message) if message.starts_with(REQUEST_BODY_LIMIT_MARKER) => {
            "request_body_limit"
        }
        Error::Provider(message) if crate::run::is_input_token_overflow(message) => {
            "context_length_exceeded"
        }
        Error::Protocol(message) if message.starts_with("context overflow after compaction:") => {
            "context_length_exceeded"
        }
        Error::Provider(message) if crate::run::is_request_payload_overflow(message) => {
            "upstream_request_too_large"
        }
        Error::Http(error) if error.status() == Some(reqwest::StatusCode::PAYLOAD_TOO_LARGE) => {
            "upstream_request_too_large"
        }
        Error::Provider(message) if message.starts_with(AUTHENTICATION_ERROR_TITLE) => {
            "upstream_authentication"
        }
        Error::Provider(message) if message.contains(PERMISSION_ERROR_MARKER) => {
            "upstream_permission_denied"
        }
        Error::Provider(message) if message.contains(QUOTA_ERROR_MARKER) => {
            "upstream_quota_exhausted"
        }
        Error::Provider(message) if message.contains(RATE_LIMIT_ERROR_MARKER) => {
            "upstream_rate_limit"
        }
        Error::Provider(message) if message.contains(TOOL_REFUSAL_MARKER) => {
            "upstream_tool_refusal"
        }
        Error::Provider(message) if message == "model stopped before completing the response" => {
            "output_token_limit"
        }
        _ => "upstream_failure",
    }
}

pub(crate) fn is_tool_refusal(error: &crate::Error) -> bool {
    matches!(error, crate::Error::Provider(message) if message.contains(TOOL_REFUSAL_MARKER))
}

pub(crate) fn is_terminal_provider_error(error: &crate::Error) -> bool {
    matches!(error, crate::Error::Provider(message) if is_terminal_provider_error_message(message))
}

pub(crate) fn is_terminal_provider_error_message(message: &str) -> bool {
    message.contains(UPSTREAM_RELAY_FAILURE_MARKER)
        || message.contains(TOOL_REFUSAL_MARKER)
        || message.contains(QUOTA_ERROR_MARKER)
        || message.contains(RATE_LIMIT_ERROR_MARKER)
        || message.contains(PERMISSION_ERROR_MARKER)
        || crate::run::is_context_overflow(message)
        || message.starts_with(AUTHENTICATION_ERROR_TITLE)
        || is_html_error_page(message)
}

pub(crate) fn is_html_error_page(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    lowered.contains("<!doctype html")
        || (lowered.contains("<html") && lowered.contains("</html"))
        || lowered.contains("cf-error-details")
        || lowered.contains("cf-error-footer")
        || lowered.contains("cloudflare ray id")
        || lowered.contains("web server reported a bad gateway error")
}

fn is_embedded_http_413(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    lowered.contains("http 413")
        || lowered.contains("413 payload too large")
        || lowered.contains("413 request entity too large")
        || lowered.contains("status 413")
}

pub(crate) fn is_request_size_limit_message(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    let says_too_large = lowered.contains("too large")
        || lowered.contains("exceeds the supported size")
        || lowered.contains("exceeds the size limit")
        || lowered.contains("exceeds maximum size")
        || lowered.contains("exceeds max size")
        || lowered.contains("larger than the maximum");
    let names_request_size = lowered.contains("request")
        || lowered.contains("payload")
        || lowered.contains("body")
        || lowered.contains("content length");

    says_too_large && names_request_size
}

fn error_payload_indicates_http_413(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(message) => is_embedded_http_413(message),
        serde_json::Value::Array(values) => values.iter().any(error_payload_indicates_http_413),
        serde_json::Value::Object(fields) => {
            ["status", "status_code", "http_status"].iter().any(|name| {
                fields.get(*name).is_some_and(|status| {
                    status.as_u64() == Some(413) || status.as_str() == Some("413")
                })
            }) || fields.values().any(error_payload_indicates_http_413)
        }
        _ => false,
    }
}

fn error_payload_indicates_request_size_limit(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(message) => is_request_size_limit_message(message),
        serde_json::Value::Array(values) => values
            .iter()
            .any(error_payload_indicates_request_size_limit),
        serde_json::Value::Object(fields) => fields
            .values()
            .any(error_payload_indicates_request_size_limit),
        _ => false,
    }
}

pub trait Provider: Send + Sync {
    fn stream(
        &self,
        invocation: ModelInvocation,
        cancellation: CancellationToken,
    ) -> ProviderStream;
}

fn map_sse_error(
    label: &str,
    error: eventsource_stream::EventStreamError<crate::Error>,
) -> crate::Error {
    match error {
        eventsource_stream::EventStreamError::Transport(error) => error,
        eventsource_stream::EventStreamError::Utf8(error) => {
            crate::Error::Provider(format!("{label} SSE UTF-8 error: {error}"))
        }
        eventsource_stream::EventStreamError::Parser(error) => {
            crate::Error::Provider(format!("{label} SSE parse error: {error}"))
        }
    }
}

fn provider_event_error(label: &str, value: &serde_json::Value) -> Option<crate::Error> {
    provider_error_body(label, value, None)
}

fn provider_error_body(
    label: &str,
    value: &serde_json::Value,
    http_status: Option<reqwest::StatusCode>,
) -> Option<crate::Error> {
    let kind = value.get("type").and_then(serde_json::Value::as_str);
    let direct_error = value.get("error").filter(|error| !error.is_null());
    if !matches!(kind, Some("error" | "response.failed")) && direct_error.is_none() {
        return None;
    }

    let message = value
        .get("message")
        .and_then(serde_json::Value::as_str)
        .or_else(|| {
            value
                .pointer("/error/message")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| {
            value
                .pointer("/response/error/message")
                .and_then(serde_json::Value::as_str)
        })
        .or_else(|| direct_error.and_then(serde_json::Value::as_str))
        .or_else(|| {
            value
                .pointer("/response/error")
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or("provider returned an error event without a message");

    let response_error = value.pointer("/response/error");
    let fields = [Some(value), direct_error, response_error];
    let codes = fields
        .into_iter()
        .flatten()
        .flat_map(|error| {
            ["type", "code"]
                .into_iter()
                .filter_map(|key| error.get(key))
        })
        .filter_map(serde_json::Value::as_str);
    let has_code = |expected: &[&str]| {
        codes
            .clone()
            .any(|code| expected.iter().any(|item| code.eq_ignore_ascii_case(item)))
    };
    let has_status = |expected: u16| {
        http_status.is_some_and(|status| status.as_u16() == expected)
            || fields.into_iter().flatten().any(|error| {
                ["status", "status_code", "http_status", "code"]
                    .iter()
                    .any(|key| {
                        error.get(key).is_some_and(|value| {
                            value.as_u64() == Some(u64::from(expected))
                                || value.as_str().and_then(|value| value.parse().ok())
                                    == Some(expected)
                        })
                    })
            })
    };
    let lowered = message.to_ascii_lowercase();
    if has_status(401)
        || has_code(&["authentication_error", "invalid_api_key", "unauthorized"])
        || lowered.contains("invalid api key")
        || lowered.contains("401 unauthorized")
        || lowered.contains("http 401")
    {
        return Some(authentication_error());
    }
    if has_code(&[
        "insufficient_quota",
        "quota_exceeded",
        "billing_hard_limit_reached",
        "credit_balance_too_low",
    ]) || is_quota_limit_message(&lowered)
    {
        return Some(quota_error(label));
    }
    if has_status(403) || has_code(&["permission_error", "forbidden", "accessdeniedexception"]) {
        return Some(permission_error());
    }
    if has_status(429)
        || has_code(&[
            "rate_limit_error",
            "rate_limit_exceeded",
            "too_many_requests",
            "throttlingexception",
        ])
        || lowered.contains("too many requests")
        || lowered.contains("rate limit exceeded")
    {
        return Some(rate_limit_error(label));
    }
    if has_status(413) || error_payload_indicates_http_413(value) {
        return Some(request_too_large_error(label));
    }
    if has_code(&["context_length_exceeded", "model_context_window_exceeded"])
        || crate::run::is_input_token_overflow(message)
    {
        return Some(crate::Error::Provider(format!(
            "{label} context_length_exceeded: {message}"
        )));
    }
    if crate::run::is_request_payload_overflow(message) {
        return Some(crate::Error::Provider(format!("{label} error: {message}")));
    }
    if error_payload_indicates_request_size_limit(value) {
        return Some(request_too_large_error(label));
    }

    if has_code(&["upstream_error"]) || message.eq_ignore_ascii_case("upstream request failed") {
        return Some(upstream_relay_failure_error(label));
    }

    let status = http_status.map_or_else(|| "error".into(), |status| status.to_string());
    Some(crate::Error::Provider(format!(
        "{label} {status}: {message}"
    )))
}

fn is_quota_limit_message(lowered: &str) -> bool {
    lowered.contains("quota exceeded")
        || lowered.contains("quota has been exceeded")
        || lowered.contains("insufficient credits")
        || lowered.contains("credit balance is too low")
        || lowered.contains("monthly_request_count")
}

fn merge_extra_params(body: &mut serde_json::Value, extra: &serde_json::Value) -> Result<()> {
    let extra = extra
        .as_object()
        .ok_or_else(|| crate::Error::Config("model extra params must be an object".into()))?;
    let body = body
        .as_object_mut()
        .ok_or_else(|| crate::Error::Provider("provider request body must be an object".into()))?;
    for (name, value) in extra {
        if matches!(
            name.as_str(),
            "model"
                | "stream"
                | "messages"
                | "input"
                | "tools"
                | "system"
                | "instructions"
                | "prompt_cache_key"
        ) {
            return Err(crate::Error::Config(format!(
                "model extra params cannot replace {name}"
            )));
        }
        body.insert(name.clone(), value.clone());
    }
    Ok(())
}

fn apply_body_allowlist(
    body: &mut serde_json::Value,
    allowed: Option<&std::collections::HashSet<String>>,
) -> Result<()> {
    let Some(allowed) = allowed else {
        return Ok(());
    };
    body.as_object_mut()
        .ok_or_else(|| crate::Error::Provider("provider request body must be an object".into()))?
        .retain(|name, _| allowed.contains(name));
    Ok(())
}

fn apply_openai_prompt_cache_key(
    body: &mut serde_json::Value,
    model_id: &str,
    cache_key: Option<String>,
) -> Result<()> {
    if !model_id.to_ascii_lowercase().contains("gpt") {
        return Ok(());
    }
    let Some(cache_key) = cache_key else {
        return Ok(());
    };
    body.as_object_mut()
        .ok_or_else(|| crate::Error::Provider("provider request body must be an object".into()))?
        .insert(
            "prompt_cache_key".into(),
            serde_json::Value::String(cache_key),
        );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn byte_preflight_checks_the_actual_body_for_each_http_adapter() {
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use axum::{body::Bytes, http::StatusCode, routing::post, Router};
        use futures_util::StreamExt;
        use tokio_util::sync::CancellationToken;

        use crate::{
            config::{ProviderConfig, ProviderKind},
            model::{ModelInvocation, ModelRequest, ModelSpec, PromptSpec},
        };

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let received = Arc::new(Mutex::new(Vec::<Bytes>::new()));
        let requests = received.clone();
        let server = tokio::spawn(async move {
            let route = Router::new().route(
                "/",
                post(move |body: Bytes| async move {
                    requests.lock().unwrap().push(body);
                    StatusCode::TOO_MANY_REQUESTS
                }),
            );
            axum::serve(listener, route).await.unwrap();
        });

        for kind in [
            ProviderKind::Anthropic,
            ProviderKind::OpenAiChat,
            ProviderKind::OpenAiResponses,
        ] {
            let mut config = ProviderConfig {
                kind,
                request_url: url.clone(),
                api_key: "test-key".into(),
                custom_headers: reqwest::header::HeaderMap::new(),
                request_timeout: Duration::from_secs(3),
                max_output_tokens: Some(100),
                max_request_bytes: None,
                allowed_body_fields: None,
            };
            let mut model = ModelSpec::new("test-model");
            model.extra_params = serde_json::json!({"metadata": {"value": "多字节 \"\\📷"}});
            let invocation = ModelInvocation {
                call_id: "call".into(),
                run_id: "run".into(),
                conversation_id: "chat".into(),
                use_conversation_cache_key: false,
                provider_call_index: 1,
                request: ModelRequest {
                    prompt: PromptSpec {
                        instructions: "test".into(),
                        tools: Vec::new(),
                    },
                    model,
                    history: Vec::new(),
                },
            };
            let attempt = |config: &ProviderConfig| {
                build_provider(config)
                    .unwrap()
                    .stream(invocation.clone(), CancellationToken::new())
            };
            let err = attempt(&config).next().await.unwrap().unwrap_err();
            assert_eq!(error_code(&err), "upstream_rate_limit");
            let body = received.lock().unwrap().pop().unwrap();
            let bytes = body.len() as u64;
            assert!(std::str::from_utf8(&body).unwrap().contains("多字节"));

            config.max_request_bytes = Some(bytes - 1);
            let err = attempt(&config).next().await.unwrap().unwrap_err();
            assert_eq!(error_code(&err), "request_body_limit");
            assert!(received.lock().unwrap().is_empty());

            config.max_request_bytes = Some(bytes);
            let err = attempt(&config).next().await.unwrap().unwrap_err();
            assert_eq!(error_code(&err), "upstream_rate_limit");
            assert_eq!(received.lock().unwrap().pop().unwrap(), body);
        }
        server.abort();
    }

    #[test]
    fn sse_transport_errors_are_not_relabelled_as_parse_errors() {
        let error = map_sse_error(
            "test provider",
            eventsource_stream::EventStreamError::Transport(crate::Error::Provider(
                "connection closed".into(),
            )),
        );

        let crate::Error::Provider(message) = error else {
            panic!("transport error category must be preserved");
        };
        assert_eq!(message, "connection closed");
    }

    #[test]
    fn provider_error_events_extract_flat_and_nested_messages() {
        assert_provider_error(
            "OpenAI Responses",
            serde_json::json!({
                "type": "error",
                "message": "Internal error during token generation"
            }),
            "OpenAI Responses error: Internal error during token generation",
        );
        assert_provider_error(
            "Anthropic",
            serde_json::json!({
                "type": "error",
                "error": {"type": "overloaded_error", "message": "Overloaded"}
            }),
            "Anthropic error: Overloaded",
        );
        assert_provider_error(
            "OpenAI Responses",
            serde_json::json!({
                "type": "response.failed",
                "response": {"error": {"message": "generation failed"}}
            }),
            "OpenAI Responses error: generation failed",
        );
    }

    #[test]
    fn streaming_errors_keep_authentication_quota_and_context_distinct() {
        let cases = [
            (
                serde_json::json!({"error":{"code":"invalid_api_key","message":"denied"}}),
                AUTHENTICATION_ERROR_TITLE,
                true,
            ),
            (
                serde_json::json!({"type":"response.failed","response":{"error":{"status_code":401}}}),
                AUTHENTICATION_ERROR_TITLE,
                true,
            ),
            (
                serde_json::json!({"error":{"code":"insufficient_quota","status":429}}),
                QUOTA_ERROR_MARKER,
                true,
            ),
            (
                serde_json::json!({"error":{"type":"rate_limit_error"}}),
                RATE_LIMIT_ERROR_MARKER,
                true,
            ),
            (
                serde_json::json!({"error":{"status":429,"message":"Rate limited; previous request payload too large"}}),
                RATE_LIMIT_ERROR_MARKER,
                true,
            ),
            (
                serde_json::json!({"error":{"type":"upstream_error","code":"context_length_exceeded"}}),
                "context_length_exceeded",
                true,
            ),
        ];
        for (payload, marker, terminal) in cases {
            let error = provider_event_error("Provider", &payload).unwrap();
            assert!(error.to_string().contains(marker), "{error}");
            assert_eq!(is_terminal_provider_error(&error), terminal);
        }
    }

    #[test]
    fn successful_provider_events_are_not_errors() {
        assert!(provider_event_error(
            "OpenAI Responses",
            &serde_json::json!({"type": "response.completed", "error": null})
        )
        .is_none());
    }

    #[test]
    fn embedded_413_in_provider_event_is_normalized_for_cursor() {
        let error = provider_event_error(
            "Anthropic",
            &serde_json::json!({
                "type": "error",
                "error": {
                    "type": "invalid_request_error",
                    "message": "HTTP 413: request payload too large; it contains 6 images"
                }
            }),
        )
        .unwrap();

        assert!(is_request_too_large_error(&error));
        assert!(error.to_string().contains("减少截图数量"));
    }

    fn assert_provider_error(label: &str, value: serde_json::Value, expected: &str) {
        let Some(crate::Error::Provider(message)) = provider_event_error(label, &value) else {
            panic!("expected provider error");
        };
        assert_eq!(message, expected);
    }
}
