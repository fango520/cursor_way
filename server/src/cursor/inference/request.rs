//! Projects the client's complete invocation into provider messages without a server agent loop.
use std::collections::{HashMap, HashSet};

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

use crate::{
    cursor::{
        compile::from_requested,
        protocol::json_value::{prost_value, struct_json},
        protocol::proto::{
            agent::v1 as agent,
            run_inference::v1::{
                self as ri, inference_content_part::Part, inference_core_message::Content,
                InferenceMessageRole as WireRole,
            },
        },
        TransportRegistry,
    },
    model::{
        ContentPart, ModelRequest, ModelSpec, ProjectedContent, ProjectedMessage, PromptSpec, Role,
        ToolCallContent, ToolDefinition, ToolResultContent,
    },
    Error, Result,
};

use super::response::decode_replay;

pub(super) struct Selection {
    pub spec: ModelSpec,
    pub ready: ri::RunInferenceRunReady,
}

pub(super) async fn select(
    registry: &TransportRegistry,
    requested: ri::InferenceRequestedModel,
) -> Result<Selection> {
    let mut spec = from_requested(
        &agent::RequestedModel {
            model_id: requested.model_id.clone(),
            max_mode: requested.max_mode,
            parameters: requested
                .parameters
                .iter()
                .map(|value| agent::requested_model::ModelParameterValue {
                    id: value.id.clone(),
                    value: value.value.clone(),
                })
                .collect(),
            ..Default::default()
        },
        None,
    )
    .map_err(|_| Error::Protocol("模型参数无效，请重新选择模型。".into()))?;

    let vendor = if let Some(model) = registry.store().model(&spec.model_id).await? {
        model.configure(&mut spec);
        model.model_type.as_str().to_owned()
    } else if let Some(plugins) = registry.plugins() {
        let model = plugins
            .model_descriptor(&spec.model_id)
            .await
            .ok()
            .filter(|model| model.enabled)
            .ok_or_else(unknown_model)?;
        spec.display_name = Some(model.display_name);
        spec.max_output_tokens = model.max_output_tokens;
        if model.provider_type.starts_with("anthropic") {
            "anthropic".to_owned()
        } else {
            "openai".to_owned()
        }
    } else {
        return Err(unknown_model());
    };
    let ready = ri::RunInferenceRunReady {
        resolved_model: Some(requested.clone()),
        routed_model_display_name: spec.display_name.clone(),
        prompt_model_metadata: Some(ri::RunInferencePromptModelMetadata {
            vendor,
            prompt_version: "latest".into(),
            agent_token_limit: spec
                .context_window_tokens
                .and_then(|n| i32::try_from(n).ok()),
            self_identity_name: spec.display_name.clone().unwrap_or_default(),
            persona: "anonymous".into(),
            supports_assistant_message_prefill: true,
            enable_line_numbers: true,
            ask_question_config: Some(ri::RunInferenceAskQuestionConfig {
                tool_name: "AskQuestion".into(),
                auto_reject_first: false,
            }),
            ..Default::default()
        }),
        summarization: Some(ri::RunInferenceSummarizationConfig {
            model: Some(requested),
            is_fallback_to_main_model: true,
            max_prompt_chars: spec.context_window_tokens.map_or(0, |tokens| {
                tokens.saturating_mul(2).min(i32::MAX as u64) as u32
            }),
            background: None,
        }),
        accepts_client_heartbeat: true,
        accepts_agent_events: true,
        accepts_aborted_finish: true,
        accepts_subagent_model_resolution: true,
        accepts_tool_call_events: true,
        accepts_client_first_call_timings: true,
        accepts_client_first_call_timings_on_heartbeat: true,
        accepts_delta_invocations: false,
        accepts_delta_base_seeds: false,
        request_compression: Some(ri::RunInferenceRequestCompression {
            encodings: vec![
                ri::RunInferenceRequestEncoding::Zstd as i32,
                ri::RunInferenceRequestEncoding::Gzip as i32,
            ],
            max_decoded_bytes: super::MAX_MESSAGE_BYTES as u32,
            treatment_percent: 100,
        }),
        ..Default::default()
    };
    Ok(Selection { spec, ready })
}

fn unknown_model() -> Error {
    Error::Protocol("请在 Cursor Way 配置上游，并在客户端选择该模型。".into())
}

pub(super) fn project(
    wire: ri::InferenceStreamRequest,
    mut model: ModelSpec,
    emitted_calls: &HashMap<String, ToolCallContent>,
) -> Result<ModelRequest> {
    if let Some(tokens) = wire
        .model_config
        .and_then(|config| config.max_tokens)
        .and_then(|tokens| u64::try_from(tokens).ok())
        .filter(|&tokens| tokens > 0)
    {
        model.max_output_tokens = Some(
            model
                .max_output_tokens
                .map_or(tokens, |limit| limit.min(tokens)),
        );
    }
    let mut instructions = Vec::new();
    let mut history = Vec::new();
    let mut seen_calls = HashSet::new();
    let mut seen_results = HashSet::new();
    for (index, message) in wire.messages.iter().enumerate() {
        let id = index.to_string();
        let (role, content) = match WireRole::try_from(message.role) {
            Ok(WireRole::System) if history.is_empty() => {
                instructions.push(text_of(message.content.as_ref()));
                continue;
            }
            Ok(role @ (WireRole::System | WireRole::User)) => (
                if role == WireRole::System {
                    Role::System
                } else {
                    Role::User
                },
                ProjectedContent::Parts(parts(message.content.as_ref())?),
            ),
            Ok(WireRole::Assistant) => {
                let calls = calls_from_wire(message, emitted_calls);
                seen_calls.extend(calls.iter().map(|call| call.call_id.clone()));
                let mut text = text_of(message.content.as_ref());
                if text.is_empty() {
                    text = message.assistant_text_parts.concat();
                }
                let mut thinking = String::new();
                let mut replay_state = None;
                for part in &message.reasoning_parts {
                    if part.is_redacted || part.redacted_data.is_some() {
                        replay_state =
                            replay_state.or_else(|| decode_replay(part.redacted_data.as_deref()?));
                    } else {
                        thinking.push_str(&part.text);
                    }
                }
                (
                    Role::Assistant,
                    ProjectedContent::Assistant {
                        text,
                        thinking,
                        replay_state,
                        calls,
                    },
                )
            }
            Ok(WireRole::Tool) => {
                let Some(Content::ToolContent(content)) = &message.content else {
                    return Err(Error::Protocol("工具消息缺少执行结果，请重试。".into()));
                };
                // Some clients attach call descriptions to the result instead of sending
                // an assistant message. Reconstruct only calls not already in history.
                let mut calls = calls_from_wire(message, emitted_calls);
                calls.retain(|call| seen_calls.insert(call.call_id.clone()));
                let mut results = Vec::new();
                for (part_index, part) in content.parts.iter().enumerate() {
                    if part.tool_call_id.is_empty()
                        || !seen_results.insert(part.tool_call_id.clone())
                    {
                        continue;
                    }
                    if seen_calls.insert(part.tool_call_id.clone()) {
                        let call = emitted_calls.get(&part.tool_call_id).ok_or_else(|| {
                            Error::Protocol("工具结果无法匹配到本轮调用，请重试或新建对话。".into())
                        })?;
                        calls.push(call.clone());
                    }
                    let value = part.result.as_ref().map(prost_value).unwrap_or_default();
                    let content = match value {
                        Value::Null => String::new(),
                        Value::String(text) => text,
                        value => value.to_string(),
                    };
                    results.push(ProjectedMessage {
                        message_id: format!("{id}.{part_index}"),
                        role: Role::Tool,
                        content: ProjectedContent::ToolResult(ToolResultContent {
                            call_id: part.tool_call_id.clone(),
                            name: part.tool_name.clone(),
                            content,
                            is_error: part.is_error || part.cursor_tool_call_is_error == Some(true),
                            image: None,
                            provider_parts: read_parts(&part.experimental_content)?,
                        }),
                    });
                }
                if !calls.is_empty() {
                    calls.sort_by_key(|call| call.index);
                    history.push(ProjectedMessage {
                        message_id: format!("{id}.assistant"),
                        role: Role::Assistant,
                        content: ProjectedContent::Assistant {
                            text: String::new(),
                            thinking: String::new(),
                            replay_state: None,
                            calls,
                        },
                    });
                }
                history.extend(results);
                continue;
            }
            _ => {
                return Err(Error::Protocol(
                    "对话包含无法识别的消息类型，请新建对话。".into(),
                ))
            }
        };
        history.push(ProjectedMessage {
            message_id: id,
            role,
            content,
        });
    }
    Ok(ModelRequest {
        model,
        prompt: PromptSpec {
            instructions: instructions.join("\n\n"),
            tools: wire
                .tools
                .into_iter()
                .map(|tool| ToolDefinition {
                    name: tool.name,
                    description: tool.description,
                    parameters: tool
                        .parameters
                        .map(|parameters| struct_json(&parameters))
                        .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                })
                .collect(),
        },
        history,
    })
}

fn calls_from_wire(
    message: &ri::InferenceCoreMessage,
    emitted_calls: &HashMap<String, ToolCallContent>,
) -> Vec<ToolCallContent> {
    message
        .tool_calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            // The client can omit the name or arguments independently. A
            // different explicit name must never inherit another tool's data.
            let saved = emitted_calls
                .get(&call.tool_call_id)
                .filter(|saved| call.tool_name.is_empty() || call.tool_name == saved.name);
            if call.args.is_none()
                && call
                    .raw_tool_call_args
                    .as_deref()
                    .is_none_or(|raw| raw.trim().is_empty())
            {
                if let Some(saved) = saved {
                    return saved.clone();
                }
            }
            ToolCallContent {
                index,
                call_id: call.tool_call_id.clone(),
                name: saved.map_or(&call.tool_name, |saved| &saved.name).clone(),
                arguments: call
                    .raw_tool_call_args
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                    .filter(Value::is_object)
                    .or_else(|| call.args.as_ref().map(struct_json))
                    .unwrap_or_else(|| json!({})),
            }
        })
        .collect()
}

fn text_of(content: Option<&Content>) -> String {
    match content {
        Some(Content::Text(text)) => text.clone(),
        Some(Content::Parts(parts)) => parts
            .parts
            .iter()
            .filter_map(|part| match &part.part {
                Some(Part::Text(part)) => Some(part.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn parts(content: Option<&Content>) -> Result<Vec<ContentPart>> {
    match content {
        Some(Content::Text(text)) => Ok(vec![ContentPart::Text { text: text.clone() }]),
        Some(Content::Parts(parts)) => read_parts(&parts.parts),
        Some(Content::ToolContent(_)) => Err(Error::Protocol("对话中的工具结果位置无效。".into())),
        None => Ok(Vec::new()),
    }
}

fn read_parts(parts: &[ri::InferenceContentPart]) -> Result<Vec<ContentPart>> {
    parts
        .iter()
        .filter_map(|part| part.part.as_ref())
        .map(|part| match part {
            Part::Text(part) => Ok(ContentPart::Text {
                text: part.text.clone(),
            }),
            Part::Image(part) => image(&part.data, part.mime_type.as_deref()),
            Part::File(part) if part.media_type.starts_with("image/") => {
                image(&part.data, Some(&part.media_type))
            }
            Part::File(_) => Err(Error::Protocol(
                "当前链路不支持此附件类型，请粘贴相关文本后重试。".into(),
            )),
        })
        .collect()
}

fn image(data: &str, mime_type: Option<&str>) -> Result<ContentPart> {
    let invalid = || Error::Protocol("截图格式无法读取，请重新添加截图或减少附件。".into());
    let (mime_type, encoded) = match data.strip_prefix("data:") {
        Some(data) => {
            let (header, encoded) = data.split_once(',').ok_or_else(invalid)?;
            let mime = header.strip_suffix(";base64").ok_or_else(invalid)?;
            (mime, encoded)
        }
        None if !data.starts_with("http://") && !data.starts_with("https://") => {
            (mime_type.unwrap_or("image/png"), data)
        }
        None => return Err(invalid()),
    };
    if !mime_type.starts_with("image/") {
        return Err(invalid());
    }
    Ok(ContentPart::Image {
        mime_type: mime_type.into(),
        data: STANDARD.decode(encoded.trim()).map_err(|_| invalid())?,
    })
}
