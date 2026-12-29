//! Encodes normalized provider events on a single RunInference invocation.
use std::collections::BTreeMap;

use prost::Message as _;

use crate::{
    cursor::{
        conversation::model_error_details,
        protocol::proto::run_inference::v1::{
            self as ri, inference_stream_response::Response, run_inference_server_message::Message,
        },
    },
    model::{ProviderReplayState, ToolCallContent},
    provider::ModelEvent,
    Error,
};

const REPLAY_MARKER: &str = "cursor-way-provider-replay:";

pub(super) fn decode_replay(value: &str) -> Option<ProviderReplayState> {
    serde_json::from_str(value.strip_prefix(REPLAY_MARKER)?).ok()
}

#[derive(Default)]
pub(super) struct Encoder {
    calls: BTreeMap<usize, ri::InferenceToolCallStreamPart>,
}

impl Encoder {
    pub(super) fn event(&mut self, event: ModelEvent, window: Option<u64>) -> Option<Response> {
        match event {
            ModelEvent::TextDelta(text) => Some(Response::TextPart(ri::InferenceTextStreamPart {
                text,
                is_final: false,
            })),
            ModelEvent::Done(_) => Some(Response::TextPart(ri::InferenceTextStreamPart {
                text: String::new(),
                is_final: true,
            })),
            ModelEvent::ThinkingDelta(text) => {
                Some(Response::ThinkingPart(ri::InferenceThinkingStreamPart {
                    text,
                    ..Default::default()
                }))
            }
            ModelEvent::ThinkingEnd => {
                Some(Response::ThinkingPart(ri::InferenceThinkingStreamPart {
                    is_final: true,
                    ..Default::default()
                }))
            }
            ModelEvent::ProviderReplayState(replay) => {
                let data = serde_json::to_string(&replay).ok()?;
                Some(Response::ThinkingPart(ri::InferenceThinkingStreamPart {
                    redacted_data: Some(format!("{REPLAY_MARKER}{data}")),
                    ..Default::default()
                }))
            }
            ModelEvent::ToolCallStart {
                index,
                call_id,
                name,
            } => {
                let part = ri::InferenceToolCallStreamPart {
                    tool_call_id: call_id,
                    tool_name: name,
                    tool_index: i32::try_from(index).ok(),
                    ..Default::default()
                };
                self.calls.insert(index, part.clone());
                Some(Response::ToolCallPart(part))
            }
            ModelEvent::ToolCallArgumentsDelta { index, delta } => {
                let call = self.calls.get_mut(&index)?;
                call.args.push_str(&delta);
                Some(Response::ToolCallPart(ri::InferenceToolCallStreamPart {
                    tool_call_id: call.tool_call_id.clone(),
                    args: delta,
                    tool_index: call.tool_index,
                    ..Default::default()
                }))
            }
            ModelEvent::ToolCallEnd { index } => {
                let call = self.calls.get_mut(&index)?;
                if call.args.trim().is_empty() {
                    call.args = "{}".into();
                }
                call.is_complete = true;
                Some(Response::ToolCallPart(call.clone()))
            }
            ModelEvent::Usage(usage) => {
                Some(Response::ExtendedUsage(ri::InferenceExtendedUsageInfo {
                    input_tokens: tokens(usage.input_tokens.unwrap_or(0)),
                    output_tokens: tokens(usage.output_tokens.unwrap_or(0)),
                    cache_read_tokens: tokens(usage.cache_read_tokens.unwrap_or(0)),
                    cache_write_tokens: tokens(usage.cache_write_tokens.unwrap_or(0)),
                    max_tokens: tokens(window.unwrap_or(0)),
                    reasoning_tokens: usage.reasoning_tokens.map(tokens),
                    context_input_tokens: None,
                }))
            }
            ModelEvent::Start { .. }
            | ModelEvent::TextStart
            | ModelEvent::TextEnd
            | ModelEvent::ThinkingStart => None,
        }
    }

    pub(super) fn completed_calls(&self) -> impl Iterator<Item = ToolCallContent> + '_ {
        self.calls
            .iter()
            .filter(|(_, call)| call.is_complete)
            .map(|(&index, call)| ToolCallContent {
                index,
                call_id: call.tool_call_id.clone(),
                name: call.tool_name.clone(),
                arguments: serde_json::from_str(&call.args)
                    .unwrap_or_else(|_| serde_json::json!({})),
            })
    }
}

fn tokens(value: u64) -> i32 {
    value.min(i32::MAX as u64) as i32
}

pub(super) fn invocation_response(id: &str, response: Response) -> Message {
    Message::InvocationResponse(ri::RunInferenceInvocationResponse {
        invocation_id: id.into(),
        response: Some(ri::InferenceStreamResponse {
            response: Some(response),
            first_output_timing: None,
        }),
    })
}

pub(super) fn opening(id: &str) -> Message {
    invocation_response(
        id,
        Response::InvocationId(ri::InferenceInvocationIdInfo {
            invocation_id: id.into(),
        }),
    )
}

pub(super) fn invocation_end(id: &str, error: Option<ri::RunInferenceInvocationError>) -> Message {
    Message::InvocationEnd(ri::RunInferenceInvocationEnd {
        invocation_id: id.into(),
        error,
        delta_refused: None,
    })
}

pub(super) fn invocation_delta_refused(id: &str) -> Message {
    Message::InvocationEnd(ri::RunInferenceInvocationEnd {
        invocation_id: id.into(),
        error: None,
        delta_refused: Some(ri::RunInferenceDeltaRefusal::NotAccepted as i32),
    })
}

pub(super) fn invocation_error(error: &Error) -> ri::RunInferenceInvocationError {
    if let Some(details) = model_error_details(error) {
        let message = format!("{}。{}", details.title, details.detail);
        return ri::RunInferenceInvocationError {
            code: 13,
            message,
            details: vec![ri::RunInferenceErrorDetail {
                r#type: "aiserver.v1.ErrorDetails".into(),
                value: crate::cursor::protocol::proto::aiserver::v1::ErrorDetails {
                    error: 57,
                    details: Some(details),
                    is_expected: Some(true),
                }
                .encode_to_vec(),
            }],
            refusal: ri::RunInferenceInvocationRefusal::Unspecified as i32,
        };
    }
    let (code, message) = match error {
        Error::Cancelled => (1, "本次模型调用已取消。".into()),
        Error::Protocol(message) => (3, message.clone()),
        _ => (
            13,
            "模型调用失败，请稍后重试或在 Cursor Way 查看上游调用记录。".into(),
        ),
    };
    ri::RunInferenceInvocationError {
        code,
        message,
        details: Vec::new(),
        refusal: ri::RunInferenceInvocationRefusal::Unspecified as i32,
    }
}

pub(super) fn stream_error(
    id: &str,
    error: &Error,
    failure: &ri::RunInferenceInvocationError,
) -> Option<Message> {
    use ri::InferenceStreamErrorType as Kind;
    let kind = match error {
        Error::Provider(message) if crate::run::is_input_token_overflow(message) => {
            Kind::InputTokenLimit
        }
        Error::Provider(message) if message == "model stopped before completing the response" => {
            Kind::OutputTokenLimit
        }
        Error::Provider(_) | Error::Http(_) => Kind::Unknown,
        _ => return None,
    };
    Some(invocation_response(
        id,
        Response::Error(ri::InferenceStreamError {
            message: failure.message.clone(),
            code: crate::provider::error_code(error).into(),
            is_input_token_limit_error: kind == Kind::InputTokenLimit,
            is_output_token_limit_error: kind == Kind::OutputTokenLimit,
            error_type: kind as i32,
        }),
    ))
}
