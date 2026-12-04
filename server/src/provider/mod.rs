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
pub(crate) const REQUEST_TOO_LARGE_MESSAGE: &str = "This request exceeds the upstream model's size limit. Reduce the number or resolution of images, or switch to a model that supports larger requests.";
pub(crate) const UPSTREAM_RELAY_FAILURE_MARKER: &str = "[upstream-relay-failure]";
pub(crate) const TOOL_REFUSAL_MARKER: &str = "[upstream-tool-refusal]";
pub(crate) const TOOL_REFUSAL_MESSAGE: &str =
    "The upstream model refused this tool turn. No tools were executed.";
pub(crate) const UPSTREAM_RELAY_FAILURE_MESSAGE: &str = "The model relay rejected this request. Check the relay's upstream details or request log for the actual cause. If it says the request exceeds the supported size, reduce the number or resolution of images, or switch to a model with a larger request limit.";
pub(crate) const AUTHENTICATION_ERROR_TITLE: &str = "上游拒绝了模型请求的身份验证";
pub(crate) const AUTHENTICATION_ERROR_HELP: &str =
    "请核对当前模型配置中的 API 密钥，再到 Cursor Way 的「模型测试」中选择该模型并重试。";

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

pub(crate) fn is_tool_refusal(error: &crate::Error) -> bool {
    matches!(error, crate::Error::Provider(message) if message.contains(TOOL_REFUSAL_MARKER))
}

pub(crate) fn is_terminal_provider_error(error: &crate::Error) -> bool {
    matches!(error, crate::Error::Provider(message) if is_terminal_provider_error_message(message))
}

pub(crate) fn is_terminal_provider_error_message(message: &str) -> bool {
    message.contains(REQUEST_TOO_LARGE_MARKER)
        || message.contains(UPSTREAM_RELAY_FAILURE_MARKER)
        || message.contains(TOOL_REFUSAL_MARKER)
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

fn is_request_size_limit_message(message: &str) -> bool {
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

    if error_payload_indicates_http_413(value)
        || error_payload_indicates_request_size_limit(value)
        || is_embedded_http_413(message)
        || is_request_size_limit_message(message)
    {
        return Some(request_too_large_error(label));
    }

    let error_type = direct_error
        .and_then(|error| error.get("type"))
        .and_then(serde_json::Value::as_str);
    if error_type == Some("upstream_error")
        || message.eq_ignore_ascii_case("upstream request failed")
    {
        return Some(upstream_relay_failure_error(label));
    }

    Some(crate::Error::Provider(format!("{label} error: {message}")))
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
            "OpenAI Chat",
            serde_json::json!({
                "error": {"message": "quota exceeded", "type": "server_error"}
            }),
            "OpenAI Chat error: quota exceeded",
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
        assert!(error
            .to_string()
            .contains("Reduce the number or resolution of images"));
    }

    fn assert_provider_error(label: &str, value: serde_json::Value, expected: &str) {
        let Some(crate::Error::Provider(message)) = provider_event_error(label, &value) else {
            panic!("expected provider error");
        };
        assert_eq!(message, expected);
    }
}
