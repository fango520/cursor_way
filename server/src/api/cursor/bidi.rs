//! Accepts ordered Cursor Bidi append requests and routes them by request_id.
use prost::Message;

use crate::{
    cursor::{
        conversation::TransportCommand,
        protocol::{
            events,
            proto::{agent::v1 as agent, aiserver::v1 as ai, run_inference::v1 as ri},
        },
        transport::{TransportParent, TransportRegistry},
    },
    Error, Result,
};

pub struct DecodedAppend {
    pub request_id: String,
    pub seqno: i64,
    pub message: agent::AgentClientMessage,
}

impl DecodedAppend {
    pub fn model_id(&self) -> Option<&str> {
        let agent::agent_client_message::Message::RunRequest(request) =
            self.message.message.as_ref()?
        else {
            return None;
        };
        request
            .requested_model
            .as_ref()
            .map(|model| model.model_id.as_str())
            .filter(|model| !model.is_empty())
            .or_else(|| {
                request
                    .model_details
                    .as_ref()
                    .map(|model| model.model_id.as_str())
                    .filter(|model| !model.is_empty())
            })
    }

    pub fn conversation_id(&self) -> Option<&str> {
        let agent::agent_client_message::Message::RunRequest(request) =
            self.message.message.as_ref()?
        else {
            return None;
        };
        request.conversation_id.as_deref()
    }

    pub fn is_background_task_completion(&self) -> bool {
        let Some(agent::agent_client_message::Message::RunRequest(request)) =
            self.message.message.as_ref()
        else {
            return false;
        };
        matches!(
            request
                .action
                .as_ref()
                .and_then(|action| action.action.as_ref()),
            Some(agent::conversation_action::Action::BackgroundTaskCompletionAction(_))
        )
    }

    pub fn trace_metadata(&self) -> serde_json::Value {
        let Some(message) = self.message.message.as_ref() else {
            return serde_json::json!({
                "append_seqno": self.seqno,
                "message_type": "empty",
            });
        };
        let agent::agent_client_message::Message::RunRequest(request) = message else {
            return serde_json::json!({
                "append_seqno": self.seqno,
                "message_type": client_message_type(message),
            });
        };
        let (action_type, history_messages, history_images) = request
            .action
            .as_ref()
            .and_then(|action| action.action.as_ref())
            .map(|action| match action {
                agent::conversation_action::Action::UserMessageAction(action) => {
                    let history = action.conversation_history.as_ref();
                    (
                        "user_message",
                        history.map_or(0, |history| history.messages.len()),
                        history.map_or(0, history_image_count),
                    )
                }
                agent::conversation_action::Action::BackgroundTaskCompletionAction(_) => {
                    ("background_task_completion", 0, 0)
                }
                agent::conversation_action::Action::ExecutePlanAction(_) => ("execute_plan", 0, 0),
                agent::conversation_action::Action::SummarizeAction(_) => ("summarize", 0, 0),
                _ => ("other", 0, 0),
            })
            .unwrap_or(("none", 0, 0));
        let state = request.conversation_state.as_ref();
        serde_json::json!({
            "append_seqno": self.seqno,
            "message_type": "run_request",
            "conversation_id": request.conversation_id,
            "model_id": self.model_id(),
            "action_type": action_type,
            "conversation_history_messages": history_messages,
            "conversation_history_images": history_images,
            "root_message_count": state.map_or(0, |state| state.root_prompt_messages_json.len()),
            "turn_count": state.map_or(0, |state| state.turns.len()),
            "prefetched_blob_count": request.pre_fetched_blobs.len(),
        })
    }
}

fn client_message_type(message: &agent::agent_client_message::Message) -> &'static str {
    use agent::agent_client_message::Message;
    match message {
        Message::RunRequest(_) => "run_request",
        Message::ExecClientMessage(_) => "exec_client_message",
        Message::ExecClientControlMessage(_) => "exec_client_control_message",
        Message::KvClientMessage(_) => "kv_client_message",
        Message::ConversationAction(_) => "conversation_action",
        Message::InteractionResponse(_) => "interaction_response",
        Message::ClientHeartbeat(_) => "client_heartbeat",
        Message::PrewarmRequest(_) => "prewarm_request",
    }
}

fn history_image_count(history: &agent::ConversationHistory) -> usize {
    use agent::{
        conversation_history_message::Message,
        conversation_history_tool_result_content::Content as ToolContent,
        conversation_history_user_content::Content as UserContent,
    };
    history
        .messages
        .iter()
        .map(|message| match message.message.as_ref() {
            Some(Message::User(user)) => user
                .content
                .iter()
                .filter(|content| matches!(content.content, Some(UserContent::Image(_))))
                .count(),
            Some(Message::Tool(tool)) => tool
                .content
                .iter()
                .filter(|content| matches!(content.content, Some(ToolContent::Image(_))))
                .count(),
            _ => 0,
        })
        .sum()
}

pub fn decode(request: &ai::BidiAppendRequest) -> Result<DecodedAppend> {
    let request_id = request_id(request)?;
    let payload = payload(request)?;
    let message = agent::AgentClientMessage::decode(payload.as_slice())?;
    Ok(DecodedAppend {
        request_id,
        seqno: request.append_seqno,
        message,
    })
}

/// Decodes the native RunInference envelope without changing the public Agent
/// `DecodedAppend` shape used by the legacy transport and its callers.
pub fn decode_inference(
    request: &ai::BidiAppendRequest,
) -> Result<Option<(String, i64, ri::RunInferenceClientMessage)>> {
    decode_inference_with_inner_sequence(request, false)
}

/// Decode a follow-up for an already established native RunInference session.
/// Cursor 3.36.x may omit the inner append sequence on these frames; the
/// outer BidiAppend sequence remains authoritative.
pub fn decode_inference_for_session(
    request: &ai::BidiAppendRequest,
) -> Result<Option<(String, i64, ri::RunInferenceClientMessage)>> {
    decode_inference_with_inner_sequence(request, true)
}

fn decode_inference_with_inner_sequence(
    request: &ai::BidiAppendRequest,
    allow_unsequenced_followup: bool,
) -> Result<Option<(String, i64, ri::RunInferenceClientMessage)>> {
    let request_id = request_id(request)?;
    let payload = payload(request)?;
    let Ok(message) = ri::RunInferenceClientMessage::decode(payload.as_slice()) else {
        return Ok(None);
    };
    if !is_native_message(&message, request.append_seqno, allow_unsequenced_followup) {
        return Ok(None);
    }
    Ok(Some((request_id, request.append_seqno, message)))
}

fn request_id(request: &ai::BidiAppendRequest) -> Result<String> {
    let value = request
        .request_id
        .as_ref()
        .map(|id| id.request_id.as_str())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error::Protocol("BidiAppend request_id is required".into()))?;
    if value.len() > 256 || value.chars().any(char::is_control) {
        return Err(Error::Protocol("BidiAppend request_id is invalid".into()));
    }
    Ok(value.to_owned())
}

fn payload(request: &ai::BidiAppendRequest) -> Result<Vec<u8>> {
    if !request.data_binary.is_empty() {
        return Ok(request.data_binary.clone());
    }
    if !request.data.is_empty() {
        return hex::decode(&request.data)
            .map_err(|error| Error::Protocol(format!("invalid BidiAppend hex: {error}")));
    }
    Err(Error::Protocol(
        "BidiAppend contains no AgentClientMessage".into(),
    ))
}

fn is_native_message(
    message: &ri::RunInferenceClientMessage,
    seqno: i64,
    allow_unsequenced_followup: bool,
) -> bool {
    use ri::run_inference_client_message::Message;
    match (message.message.as_ref(), seqno) {
        (Some(Message::RunRequest(request)), 0) => {
            message.append_seq == 0
                && !request.conversation_id.trim().is_empty()
                && !request.conversation_id.chars().any(char::is_control)
        }
        // BidiAppend's outer append_seqno is the ordered HTTP/1.1 envelope.
        // Cursor 3.36.x omits the optional inner append_seq on several
        // follow-up messages (for example AgentEvent), so it must not be
        // compared with the outer sequence here.
        (Some(_), seqno) if seqno > 0 => {
            allow_unsequenced_followup || message.append_seq == seqno as u64
        }
        _ => false,
    }
}

pub async fn append_inference(
    registry: &TransportRegistry,
    request_id: String,
    seqno: i64,
    message: ri::RunInferenceClientMessage,
) -> Result<Option<ai::BidiAppendResponse>> {
    let accepted = registry
        .inference_sessions()
        .append(registry, &request_id, seqno, message)
        .await?;
    Ok(accepted.then_some(ai::BidiAppendResponse {}))
}

pub async fn append(
    registry: &TransportRegistry,
    request: DecodedAppend,
    parent: Option<TransportParent>,
) -> Result<ai::BidiAppendResponse> {
    let replace_closing = request.model_id().is_some();
    let conversation_id = request.conversation_id().map(str::to_owned);
    let handle = registry
        .get_or_create_for_append(&request.request_id, replace_closing)
        .await?;
    let _admission = handle.admit()?;
    if let Some(conversation_id) = conversation_id.as_deref() {
        handle.set_conversation_id(conversation_id)?;
    }
    if let Some(parent) = parent {
        handle.set_parent(parent)?;
    }
    if matches!(
        request.message.message.as_ref(),
        Some(agent::agent_client_message::Message::ClientHeartbeat(_))
    ) {
        handle.emit(&events::heartbeat())?;
    }
    handle
        .command(TransportCommand::Append {
            seqno: request.seqno,
            message: Box::new(request.message),
        })
        .await?;
    Ok(ai::BidiAppendResponse {})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_run_inference_append_is_detected_before_agent_decode() {
        let message = ri::RunInferenceClientMessage {
            message: Some(ri::run_inference_client_message::Message::RunRequest(
                ri::RunInferenceRunRequest {
                    conversation_id: "conversation".into(),
                    requested_model: Some(ri::InferenceRequestedModel {
                        model_id: "configured-model".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
            ..Default::default()
        };
        let request = ai::BidiAppendRequest {
            data_binary: message.encode_to_vec(),
            request_id: Some(ai::BidiRequestId {
                request_id: "request".into(),
            }),
            append_seqno: 0,
            ..Default::default()
        };
        let (_, seqno, decoded) = decode_inference(&request)
            .unwrap()
            .expect("native message should be detected");
        assert_eq!(seqno, 0);
        assert!(matches!(
            decoded.message,
            Some(ri::run_inference_client_message::Message::RunRequest(_))
        ));
    }

    #[test]
    fn agent_bidi_messages_with_overlapping_tags_are_not_misrouted() {
        let messages = [
            agent::AgentClientMessage {
                message: Some(agent::agent_client_message::Message::ClientHeartbeat(
                    agent::ClientHeartbeat {},
                )),
            },
            agent::AgentClientMessage {
                message: Some(agent::agent_client_message::Message::InteractionResponse(
                    agent::InteractionResponse::default(),
                )),
            },
        ];

        for (seqno, message) in [(0_i64, &messages[0]), (1_i64, &messages[1])] {
            let request = ai::BidiAppendRequest {
                data_binary: message.encode_to_vec(),
                request_id: Some(ai::BidiRequestId {
                    request_id: "agent-request".into(),
                }),
                append_seqno: seqno,
                ..Default::default()
            };
            assert!(
                decode_inference(&request).unwrap().is_none(),
                "Agent message at sequence {seqno} was misrouted"
            );
        }
    }

    #[test]
    fn agent_run_request_is_not_misrouted_as_native_handshake() {
        let message = agent::AgentClientMessage {
            message: Some(agent::agent_client_message::Message::RunRequest(
                agent::AgentRunRequest {
                    conversation_id: Some("agent-conversation".into()),
                    ..Default::default()
                },
            )),
        };
        let request = ai::BidiAppendRequest {
            data_binary: message.encode_to_vec(),
            request_id: Some(ai::BidiRequestId {
                request_id: "agent-request".into(),
            }),
            append_seqno: 0,
            ..Default::default()
        };
        assert!(decode_inference(&request).unwrap().is_none());
    }

    #[test]
    fn native_non_initial_append_uses_outer_sequence() {
        let message = ri::RunInferenceClientMessage {
            // Grok Build may omit this field; prost leaves it at the default.
            append_seq: 0,
            message: Some(ri::run_inference_client_message::Message::ClientHeartbeat(
                ri::RunInferenceClientHeartbeat::default(),
            )),
        };
        let request = ai::BidiAppendRequest {
            data_binary: message.encode_to_vec(),
            request_id: Some(ai::BidiRequestId {
                request_id: "native-request".into(),
            }),
            append_seqno: 9,
            ..Default::default()
        };
        assert!(decode_inference_for_session(&request).unwrap().is_some());

        let mut mismatched = request;
        mismatched.append_seqno = 10;
        assert!(decode_inference_for_session(&mismatched).unwrap().is_some());

        let agent_event = ri::RunInferenceClientMessage {
            message: Some(ri::run_inference_client_message::Message::AgentEvent(
                ri::RunInferenceAgentEvent {
                    method_name: "cursor.agent.event".into(),
                    ..Default::default()
                },
            )),
            ..Default::default()
        };
        let request = ai::BidiAppendRequest {
            data_binary: agent_event.encode_to_vec(),
            request_id: Some(ai::BidiRequestId {
                request_id: "native-request".into(),
            }),
            append_seqno: 1,
            ..Default::default()
        };
        assert!(decode_inference_for_session(&request).unwrap().is_some());
    }

    #[test]
    fn native_handshake_requires_zero_inner_sequence() {
        let message = ri::RunInferenceClientMessage {
            append_seq: 1,
            message: Some(ri::run_inference_client_message::Message::RunRequest(
                ri::RunInferenceRunRequest {
                    conversation_id: "conversation".into(),
                    requested_model: Some(ri::InferenceRequestedModel {
                        model_id: "configured-model".into(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )),
        };
        let request = ai::BidiAppendRequest {
            data_binary: message.encode_to_vec(),
            request_id: Some(ai::BidiRequestId {
                request_id: "native-request".into(),
            }),
            append_seqno: 0,
            ..Default::default()
        };
        assert!(decode_inference(&request).unwrap().is_none());
    }
}
