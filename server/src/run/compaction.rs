//! Decides when to compact provider-visible context and builds a stable fallback summary.

use std::collections::HashSet;

use crate::{
    model::{
        estimate_context_tokens, estimate_projected_messages_tokens, estimate_prompt_tokens,
        CanonicalMessage, CheckpointId, ContentPart, MessageContent, Origin, PreparedRun,
        ProjectedContent, ProjectedMessage, Role,
    },
    store::ContextUsageAnchor,
};

const FALLBACK_CHARS: usize = 12_000;
const DEFAULT_PROVIDER_OUTPUT_TOKENS: u64 = 65_536;
const MAX_OUTPUT_SAFETY_TOKENS: u64 = 8_192;
const MINIMUM_INPUT_TOKENS: u64 = 8_192;

const CONTEXT_RESERVE_DIVISOR: u64 = 10;
const DEFAULT_OUTPUT_DIVISOR: u64 = 3;
pub(super) const OUTPUT_TOKENS: u64 = 4_096;
pub(super) const INSTRUCTIONS: &str = "Summarize the conversation for the next model turn. Preserve goals, constraints, decisions, files, commands, errors, results, and unfinished work. Do not call tools. Return only the concise durable summary.";

pub(super) fn context_budget(context_window: u64, max_output_tokens: Option<u64>) -> u64 {
    let output_reserve = output_limit(context_window, max_output_tokens)
        .saturating_add(output_safety(context_window));
    let proportional_reserve = context_window.div_ceil(CONTEXT_RESERVE_DIVISOR);
    let maximum_reserve = context_window.saturating_sub(MINIMUM_INPUT_TOKENS).max(1);
    context_window.saturating_sub(
        output_reserve
            .max(proportional_reserve)
            .min(maximum_reserve),
    )
}

fn output_limit(context_window: u64, max_output_tokens: Option<u64>) -> u64 {
    max_output_tokens.unwrap_or_else(|| {
        context_window
            .div_ceil(DEFAULT_OUTPUT_DIVISOR)
            .min(DEFAULT_PROVIDER_OUTPUT_TOKENS)
    })
}

fn output_safety(context_window: u64) -> u64 {
    context_window
        .div_ceil(CONTEXT_RESERVE_DIVISOR)
        .min(MAX_OUTPUT_SAFETY_TOKENS)
}

pub(super) fn input_budget(prepared: &PreparedRun) -> Option<u64> {
    prepared
        .model
        .context_window_tokens
        .map(|window| context_budget(window, prepared.model.max_output_tokens))
}

pub(super) fn output_budget(prepared: &PreparedRun, estimated_input_tokens: u64) -> Option<u64> {
    let context_window = prepared.model.context_window_tokens?;
    let remaining = context_window
        .saturating_sub(estimated_input_tokens)
        .saturating_sub(output_safety(context_window));
    Some(
        output_limit(context_window, prepared.model.max_output_tokens)
            .min(remaining)
            .max(1),
    )
}

pub(super) fn summary_output_tokens(prepared: &PreparedRun) -> u64 {
    let limit = prepared.model.max_output_tokens.unwrap_or(OUTPUT_TOKENS);
    let limit = prepared
        .model
        .context_window_tokens
        .map_or(limit, |window| {
            limit.min(output_limit(window, prepared.model.max_output_tokens))
        });
    limit.clamp(1, OUTPUT_TOKENS)
}

/// Whether a provider failure means the prompt or request body did not fit.
///
/// Providers report limits as plain 400 errors with prose, so there is nothing
/// structured to match on. Gateways can limit either model tokens or raw bytes.
pub(crate) fn is_context_overflow(message: &str) -> bool {
    is_input_token_overflow(message) || is_request_payload_overflow(message)
}

pub(crate) fn is_input_token_overflow(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    lowered.contains("prompt is too long")
        || lowered.contains("context window exceeded")
        || lowered.contains("model_context_window_exceeded")
        || lowered.contains("context_length_exceeded")
        || lowered.contains("input is too long")
        || lowered.contains("input exceeds the token limit")
        || (lowered.contains("maximum context length") && lowered.contains("token"))
}

pub(crate) fn is_request_payload_overflow(message: &str) -> bool {
    let lowered = message.to_ascii_lowercase();
    lowered.contains(crate::provider::REQUEST_BODY_LIMIT_MARKER)
        || lowered.contains(crate::provider::REQUEST_TOO_LARGE_MARKER)
        || lowered.contains("content length exceeds")
        || crate::provider::is_request_size_limit_message(&lowered)
        || (lowered.contains("request payload")
            && lowered.contains("bytes")
            && (lowered.contains("limit is") || lowered.contains("maximum")))
}

/// Builds the history for a compaction call.
///
/// Two properties matter, and replaying the raw history guarantees neither:
///
/// 1. The history must end with a user message. Otherwise providers read the
///    request as an assistant prefill and refuse it outright: Anthropic answers
///    "This model does not support assistant message prefill. The conversation
///    must end with a user message."
/// 2. The history must fit the context window. Compaction runs precisely
///    because the conversation is too large, so replaying all of it asks the
///    summarizer to accept a prompt that is already over the limit and the
///    call fails with "prompt is too long".
///
/// Either failure falls back to the truncated summary, which is usually still
/// too large, so the conversation stays over its window and cannot recover.
///
/// Trimming keeps the most recent turns and only ever cuts at a user-message
/// boundary, so an assistant tool call is never separated from its results.
pub(super) fn compaction_history(
    history: Vec<ProjectedMessage>,
    context_window: Option<u64>,
    output_tokens: u64,
) -> Vec<ProjectedMessage> {
    super::history::user_terminated(
        trim_to_context(history, context_window, output_tokens),
        "compaction:instruction",
        INSTRUCTIONS,
    )
}

fn trim_to_context(
    mut history: Vec<ProjectedMessage>,
    context_window: Option<u64>,
    output_tokens: u64,
) -> Vec<ProjectedMessage> {
    let Some(budget) = context_window
        .filter(|window| *window > 0)
        .map(|window| context_budget(window, Some(output_tokens)))
        .filter(|budget| *budget > 0)
    else {
        return history;
    };
    if estimate_projected_messages_tokens(&history) <= budget {
        return history;
    }
    // Walk back from the newest turn, keeping whole user-delimited turns.
    let mut kept = 0;
    let mut newest_turn = None;
    for (index, message) in history.iter().enumerate().rev() {
        if !is_turn_boundary(message) {
            continue;
        }
        newest_turn.get_or_insert(index);
        if estimate_projected_messages_tokens(&history[index..]) > budget {
            break;
        }
        kept = history.len() - index;
    }
    if kept == 0 {
        // Not even the newest turn fits. Keep it anyway rather than sending an
        // empty history: an empty summarize call returns a summary of nothing
        // that would then replace the whole conversation.
        let start = newest_turn.unwrap_or(0);
        return history.split_off(start);
    }
    history.split_off(history.len() - kept)
}

fn is_turn_boundary(message: &ProjectedMessage) -> bool {
    message.role == Role::User && matches!(message.content, ProjectedContent::Parts(_))
}

pub(super) fn estimated_tokens(
    prepared: &PreparedRun,
    projected_messages: &[ProjectedMessage],
    anchor: Option<ContextUsageAnchor>,
) -> u64 {
    anchor
        .filter(|anchor| anchor.message_count <= projected_messages.len())
        .map(|anchor| {
            anchor
                .context_input_tokens
                .saturating_add(estimate_projected_messages_tokens(
                    &projected_messages[anchor.message_count..],
                ))
        })
        .unwrap_or_else(|| estimate_context_tokens(&prepared.prompt, projected_messages))
}

pub(super) fn compaction_estimate(
    prepared: &PreparedRun,
    projected_messages: &[ProjectedMessage],
    anchor: Option<ContextUsageAnchor>,
) -> Option<u64> {
    let budget = input_budget(prepared)?;
    let estimated = estimated_tokens(prepared, projected_messages, anchor);
    (estimated > budget).then_some(estimated)
}

#[cfg(test)]
pub(super) fn should_compact(
    prepared: &PreparedRun,
    projected_messages: &[ProjectedMessage],
    anchor: Option<ContextUsageAnchor>,
) -> bool {
    compaction_estimate(prepared, projected_messages, anchor).is_some()
}

pub(super) fn validate_compacted(
    prepared: &PreparedRun,
    projected_messages: &[ProjectedMessage],
) -> std::result::Result<u64, String> {
    let prompt = estimate_prompt_tokens(&prepared.prompt);
    let message_tokens = estimate_projected_messages_tokens(projected_messages);
    let estimated = prompt.total_tokens().saturating_add(message_tokens);
    let Some(budget) = input_budget(prepared) else {
        return Ok(estimated);
    };
    if estimated <= budget {
        return Ok(estimated);
    }
    Err(format!(
        "context overflow after compaction: estimated input {estimated} tokens exceeds budget {budget} tokens (prompt_tokens={}, instruction_tokens={}, instruction_bytes={}, tool_tokens={}, tool_count={}, tool_bytes={}, message_tokens={}, message_count={})",
        prompt.total_tokens(),
        prompt.instruction_tokens,
        prompt.instruction_bytes,
        prompt.tool_tokens,
        prompt.tool_count,
        prompt.tool_bytes,
        message_tokens,
        projected_messages.len(),
    ))
}

pub(super) fn partition(
    messages: &[CanonicalMessage],
    current_messages: &[CanonicalMessage],
) -> (Vec<CanonicalMessage>, Vec<CanonicalMessage>) {
    let current_ids = current_messages
        .iter()
        .map(|message| message.message_id.as_str())
        .collect::<HashSet<_>>();
    let current_start = messages
        .iter()
        .position(|message| current_ids.contains(message.message_id.as_str()))
        .or_else(|| messages.iter().rposition(is_user_input))
        .unwrap_or(messages.len());
    let latest_request_context = messages
        .iter()
        .rposition(|message| message.message_id.starts_with("request-context:"));
    // A model cycle starts with all prior tool rounds settled. Keep the current
    // user input (including messages inserted during the run) and the latest
    // request context. Summarize completed calls together with their results.
    let mut retained = Vec::new();
    let mut compactable = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let keep = if message.message_id.starts_with("request-context:") {
            Some(index) == latest_request_context
        } else {
            current_ids.contains(message.message_id.as_str())
                || (index >= current_start && is_user_input(message))
        };
        if keep {
            retained.push(message.clone());
        } else {
            compactable.push(message.clone());
        }
    }
    (compactable, retained)
}

fn is_user_input(message: &CanonicalMessage) -> bool {
    message.role == Role::User
        && !message.message_id.starts_with("request-context:")
        && !message.message_id.starts_with("runtime:summary:")
}

pub(super) struct CompactedHistory {
    pub summary: String,
    pub messages: Vec<CanonicalMessage>,
}

impl CompactedHistory {
    pub fn new(
        prepared: &PreparedRun,
        checkpoint: CheckpointId,
        summary: String,
        mut retained: Vec<CanonicalMessage>,
    ) -> Self {
        let event_id = format!("summary:auto:{}:{}", prepared.run_id, checkpoint.0);
        let summary_index = usize::from(
            retained
                .first()
                .is_some_and(|message| message.message_id.starts_with("request-context:")),
        );
        retained.insert(
            summary_index,
            CanonicalMessage {
                message_id: format!("runtime:{event_id}"),
                role: Role::User,
                origin: Origin::Runtime,
                content: MessageContent::Parts {
                    parts: vec![ContentPart::Text {
                        text: format!("<conversation_summary>\n{summary}\n</conversation_summary>"),
                    }],
                },
                runtime_event_id: Some(event_id),
            },
        );
        Self {
            summary,
            messages: retained,
        }
    }
}

pub(super) fn fallback_summary(messages: &[CanonicalMessage]) -> String {
    let history = crate::model::project_messages(messages).unwrap_or_default();
    summarize_history(&history)
}

pub(crate) fn summarize_history(messages: &[ProjectedMessage]) -> String {
    fn excerpt(text: &str, limit: usize) -> String {
        let text = text.trim();
        match text.char_indices().nth(limit) {
            Some((end, _)) => format!("{}…", text[..end].trim_end()),
            None => text.into(),
        }
    }

    let mut remaining = FALLBACK_CHARS;
    let mut lines = Vec::new();
    for message in messages.iter().rev() {
        let limit = remaining.min(1_024);
        if limit == 0 {
            break;
        }
        let (label, text) = match &message.content {
            ProjectedContent::Parts(parts) => {
                let text = parts
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } if !text.trim().is_empty() => {
                            Some(text.as_str())
                        }
                        _ => None,
                    })
                    .take(4)
                    .map(|text| excerpt(text, limit))
                    .collect::<Vec<_>>()
                    .join("\n");
                (
                    if message.role == Role::System {
                        "System"
                    } else {
                        "User"
                    },
                    excerpt(&text, limit),
                )
            }
            ProjectedContent::Assistant { text, calls, .. } => {
                let text = if text.trim().is_empty() {
                    calls
                        .iter()
                        .take(8)
                        .map(|call| call.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                } else {
                    excerpt(text, limit)
                };
                ("Assistant", text)
            }
            ProjectedContent::ToolResult(result) => {
                ("Tool result", excerpt(&result.content, limit))
            }
        };
        if !text.is_empty() {
            remaining = remaining.saturating_sub(text.chars().count() + label.len() + 3);
            lines.push(format!("{label}: {text}"));
        }
    }
    lines.reverse();
    format!("Recent conversation excerpts:\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        project_messages, CheckpointId, ContentPart, ConversationId, ModelSpec, Origin, PromptSpec,
        Role, RunAction, RunId, RunKind,
    };

    fn prepared(context_window_tokens: u64) -> PreparedRun {
        let mut model = ModelSpec::new("model");
        model.context_window_tokens = Some(context_window_tokens);
        PreparedRun {
            run_id: RunId::new("run"),
            cursor_request_id: None,
            conversation_id: ConversationId::new("conversation"),
            kind: RunKind::Root,
            model,
            prompt: PromptSpec {
                instructions: String::new(),
                tools: Vec::new(),
            },
            initial_messages: Vec::new(),
            action: RunAction::Start,
            base_checkpoint_id: CheckpointId(1),
        }
    }

    #[test]
    fn automatic_compaction_reserves_output_and_overhead_for_every_action() {
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "x".repeat(400_000),
        )];
        let projected = project_messages(&messages).unwrap();
        let estimated = estimate_context_tokens(&prepared(1).prompt, &projected);
        let window = estimated + OUTPUT_TOKENS + MAX_OUTPUT_SAFETY_TOKENS;
        let mut prepared = prepared(window);
        prepared.model.max_output_tokens = Some(OUTPUT_TOKENS);
        assert!(context_budget(window, Some(OUTPUT_TOKENS)) >= estimated);
        assert!(context_budget(window - 10, Some(OUTPUT_TOKENS)) < estimated);

        assert!(!should_compact(&prepared, &projected, None));
        prepared.model.context_window_tokens = Some(window - 10);
        assert!(should_compact(&prepared, &projected, None));

        prepared.action = RunAction::Resume {
            pending_tool_round: None,
        };
        assert!(should_compact(&prepared, &projected, None));
    }

    #[test]
    fn the_reserve_leaves_room_for_the_estimate_to_run_behind() {
        // Reproduces a conversation that wedged itself against a 1M window.
        // The anchor said 947,797 tokens, so a fixed 10K reserve found room
        // and let the request through. Anthropic counted 1,017,628 and
        // refused it, and every retry repeated the same arithmetic.
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "hello",
        )];
        let projected = project_messages(&messages).unwrap();
        let anchor = ContextUsageAnchor {
            context_input_tokens: 947_797,
            message_count: 1,
        };
        assert!(should_compact(
            &prepared(1_000_000),
            &projected,
            Some(anchor)
        ));
    }

    #[test]
    fn the_reserve_accounts_for_output_and_scales_with_the_window() {
        assert_eq!(context_budget(200_000, Some(OUTPUT_TOKENS)), 180_000);
        assert_eq!(context_budget(1_000_000, Some(OUTPUT_TOKENS)), 900_000);
        assert_eq!(context_budget(200_000, None), 126_272);
        assert_eq!(context_budget(64_000, Some(65_536)), 8_192);
        assert_eq!(context_budget(0, None), 0);
        assert_eq!(context_budget(1, None), 0);
    }

    #[test]
    fn output_budget_is_capped_by_the_remaining_context_window() {
        let mut prepared = prepared(100_000);
        prepared.model.max_output_tokens = Some(40_000);

        assert_eq!(output_budget(&prepared, 20_000), Some(40_000));
        assert_eq!(output_budget(&prepared, 70_000), Some(21_808));
        assert_eq!(output_budget(&prepared, 110_000), Some(1));
    }

    #[test]
    fn provider_refusals_that_mean_the_prompt_did_not_fit_are_recognized() {
        assert!(is_context_overflow(
            "provider error: Anthropic 400 Bad Request: {\"type\":\"error\",\"error\":\
             {\"type\":\"invalid_request_error\",\"message\":\"prompt is too long: \
             1017628 tokens > 1000000 maximum\"}}"
        ));
        assert!(is_context_overflow("model_context_window_exceeded"));
        assert!(is_context_overflow("context_length_exceeded"));
        assert!(is_context_overflow(
            "This model's maximum context length is 128000 tokens"
        ));
        assert!(is_context_overflow(
            "provider error: Anthropic 400 Bad Request: {\"error\":{\"message\":\
             \"HTTP 400: from Kiro IDE: request payload is 447115 bytes after context \
             truncation; Kiro IDE limit is 393216 bytes\",\"type\":\"invalid_request_error\"}}"
        ));

        // Unrelated failures must not trigger a compaction, which would
        // destroy history to fix something compaction cannot fix.
        assert!(!is_context_overflow("401 Unauthorized: invalid api key"));
        assert!(!is_context_overflow("429 Too Many Requests"));
        assert!(!is_context_overflow(
            "This model does not support assistant message prefill"
        ));
        assert!(!is_context_overflow(
            "provider error: Anthropic 400 Bad Request: malformed request body"
        ));
        assert!(is_request_payload_overflow(
            "Anthropic 413 [upstream-request-too-large] This request exceeds the upstream model's size limit. Reduce the number or resolution of images, or switch to a model that supports larger requests."
        ));
    }

    #[test]
    fn only_non_current_messages_are_compactable_after_a_payload_overflow() {
        let current =
            CanonicalMessage::text("current", Role::User, Origin::Runtime, "current question");

        let current_messages = std::slice::from_ref(&current);
        assert!(partition(current_messages, current_messages).0.is_empty());

        let old = CanonicalMessage::text("old", Role::User, Origin::Runtime, "older question");
        let (compactable, retained) = partition(&[old.clone(), current.clone()], current_messages);
        assert_eq!(compactable, vec![old]);
        assert_eq!(retained, vec![current]);
    }

    fn user(id: &str, text: &str) -> ProjectedMessage {
        ProjectedMessage {
            message_id: id.into(),
            role: Role::User,
            content: ProjectedContent::Parts(vec![ContentPart::Text { text: text.into() }]),
        }
    }

    fn assistant(id: &str, text: &str) -> ProjectedMessage {
        ProjectedMessage {
            message_id: id.into(),
            role: Role::Assistant,
            content: ProjectedContent::Assistant {
                text: text.into(),
                thinking: String::new(),
                replay_state: None,
                calls: Vec::new(),
            },
        }
    }

    #[test]
    fn compaction_history_always_ends_with_a_user_message() {
        // Providers reject an assistant-terminated history as a prefill, which
        // made every automatic compaction fall back to the truncated summary.
        let history = vec![user("u1", "question"), assistant("a1", "answer")];
        let prepared = compaction_history(history, Some(200_000), OUTPUT_TOKENS);
        assert_eq!(prepared.last().unwrap().role, Role::User);
        assert_eq!(
            prepared.last().unwrap().message_id,
            "compaction:instruction"
        );

        // An already user-terminated history is left alone.
        let history = vec![assistant("a1", "answer"), user("u2", "next")];
        let prepared = compaction_history(history.clone(), Some(200_000), OUTPUT_TOKENS);
        assert_eq!(prepared, history);
    }

    #[test]
    fn compaction_history_is_trimmed_to_fit_the_context_window() {
        // Compaction runs because the conversation is too large, so the
        // summarize call must not replay a prompt that is over the window.
        let big = "x".repeat(400_000);
        let history = vec![
            user("u1", &big),
            assistant("a1", &big),
            user("u2", &big),
            assistant("a2", "recent answer"),
        ];
        let window = 200_000;
        let prepared = compaction_history(history, Some(window), OUTPUT_TOKENS);

        let budget = context_budget(window, Some(OUTPUT_TOKENS));
        assert!(estimate_projected_messages_tokens(&prepared) <= budget);
        assert_eq!(prepared.last().unwrap().role, Role::User);
        // The newest turn survives the trim and is never split.
        assert!(prepared.iter().any(|message| message.message_id == "u2"));
        assert!(prepared.iter().any(|message| message.message_id == "a2"));
        assert!(!prepared.iter().any(|message| message.message_id == "u1"));
    }

    #[test]
    fn compaction_history_keeps_the_newest_turn_even_when_it_is_over_budget() {
        // A history whose newest turn alone exceeds the budget is still sent
        // rather than trimmed to nothing: a summary of nothing would replace
        // the whole conversation.
        let history = vec![
            user("u1", "old"),
            assistant("a1", "old answer"),
            user("u2", &"x".repeat(400_000)),
            assistant("a2", "answer"),
        ];
        let prepared = compaction_history(history, Some(50_000), OUTPUT_TOKENS);
        assert_eq!(prepared[0].message_id, "u2");
        assert_eq!(prepared.last().unwrap().role, Role::User);
    }

    #[test]
    fn compaction_history_without_a_context_window_is_untouched_apart_from_termination() {
        let history = vec![user("u1", "question"), assistant("a1", "answer")];
        let prepared = compaction_history(history.clone(), None, OUTPUT_TOKENS);
        assert_eq!(prepared[..2], history[..]);
        assert_eq!(prepared.last().unwrap().role, Role::User);
    }

    #[test]
    fn provider_usage_anchor_only_estimates_messages_added_after_last_request() {
        let messages = vec![
            CanonicalMessage::text("old", Role::User, Origin::Runtime, "x".repeat(400_000)),
            CanonicalMessage::text("new", Role::User, Origin::Runtime, "short follow-up"),
        ];
        let projected = project_messages(&messages).unwrap();
        let anchor = ContextUsageAnchor {
            context_input_tokens: 103_904,
            message_count: 1,
        };
        let expected = 103_904 + estimate_projected_messages_tokens(&projected[1..]);

        assert_eq!(
            estimated_tokens(&prepared(200_000), &projected, Some(anchor)),
            expected
        );
        assert!(!should_compact(
            &prepared(200_000),
            &projected,
            Some(anchor)
        ));
    }

    #[test]
    fn provider_usage_anchor_triggers_after_new_messages_cross_budget() {
        let messages = vec![
            CanonicalMessage::text("old", Role::User, Origin::Runtime, "old"),
            CanonicalMessage::text("new", Role::User, Origin::Runtime, "x".repeat(80_000)),
        ];
        let projected = project_messages(&messages).unwrap();

        assert!(should_compact(
            &prepared(200_000),
            &projected,
            Some(ContextUsageAnchor {
                context_input_tokens: 180_000,
                message_count: 1,
            })
        ));
    }

    #[test]
    fn missing_anchor_uses_full_fallback() {
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "x".repeat(40_000),
        )];
        let projected = project_messages(&messages).unwrap();
        let prepared = prepared(200_000);

        assert_eq!(
            estimated_tokens(&prepared, &projected, None),
            estimate_context_tokens(&prepared.prompt, &projected)
        );
    }

    #[test]
    fn invalid_anchor_message_count_uses_full_fallback() {
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "x".repeat(40_000),
        )];
        let projected = project_messages(&messages).unwrap();
        let expected = estimate_context_tokens(&prepared(200_000).prompt, &projected);

        assert_eq!(
            estimated_tokens(
                &prepared(200_000),
                &projected,
                Some(ContextUsageAnchor {
                    context_input_tokens: 1,
                    message_count: 2,
                })
            ),
            expected
        );
    }

    #[test]
    fn compacted_history_is_validated_against_the_same_budget() {
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "x".repeat(400_000),
        )];
        let projected = project_messages(&messages).unwrap();
        let estimated = estimate_context_tokens(&prepared(1).prompt, &projected);
        let window = estimated + OUTPUT_TOKENS + MAX_OUTPUT_SAFETY_TOKENS;
        let mut prepared = prepared(window);
        prepared.model.max_output_tokens = Some(OUTPUT_TOKENS);
        assert!(context_budget(window, Some(OUTPUT_TOKENS)) >= estimated);
        assert!(context_budget(window - 10, Some(OUTPUT_TOKENS)) < estimated);

        assert_eq!(validate_compacted(&prepared, &projected), Ok(estimated));
        prepared.model.context_window_tokens = Some(window - 10);
        assert!(validate_compacted(&prepared, &projected)
            .unwrap_err()
            .contains("context overflow after compaction"));
    }

    #[test]
    fn compacted_overflow_reports_prompt_and_history_breakdown() {
        let mut prepared = prepared(16_384);
        prepared.prompt.tools.push(crate::model::ToolDefinition {
            name: "large_tool".into(),
            description: "x".repeat(40_000),
            parameters: serde_json::json!({"type": "object"}),
        });
        let messages = vec![CanonicalMessage::text(
            "user",
            Role::User,
            Origin::Runtime,
            "history".repeat(4_000),
        )];
        let projected = project_messages(&messages).unwrap();

        let error = validate_compacted(&prepared, &projected).unwrap_err();

        assert!(error.contains("prompt_tokens="));
        assert!(error.contains("instruction_tokens="));
        assert!(error.contains("tool_tokens="));
        assert!(error.contains("tool_count=1"));
        assert!(error.contains("tool_bytes="));
        assert!(error.contains("message_tokens="));
        assert!(error.contains("message_count=1"));
    }
}
