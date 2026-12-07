//! Replaces a complete historical prefix for one RunInference run.

use std::collections::HashSet;

use crate::model::{ContentPart, ModelRequest, ProjectedContent, ProjectedMessage, Role};

pub(super) struct Compaction {
    model_id: String,
    prefix: Vec<ProjectedMessage>,
    summary: ProjectedMessage,
}

impl Compaction {
    pub(super) fn new(request: &ModelRequest) -> Option<Self> {
        let last_user = request
            .history
            .iter()
            .rposition(|message| message.role == Role::User)?;
        // A single user turn can contain several user messages (for example,
        // attached context followed by the actual query). Only a completed
        // assistant answer before them is evidence of an earlier turn.
        let current = request.history[..last_user].iter().rposition(|message| {
            matches!(&message.content, ProjectedContent::Assistant { calls, .. } if calls.is_empty())
        })? + 1;
        let (prefix, tail) = request.history.split_at(current);
        if prefix.is_empty() || prefix.iter().any(|message| message.role == Role::System) {
            return None;
        }
        let (prior_calls, prior_results) = tool_ids(prefix);
        let (current_calls, current_results) = tool_ids(tail);
        if prior_calls != prior_results
            || !prior_calls.is_disjoint(&current_results)
            || !prior_results.is_disjoint(&current_calls)
        {
            return None;
        }
        let summary = crate::run::summarize_history(prefix);
        Some(Self {
            model_id: request.model.model_id.clone(),
            prefix: prefix.to_vec(),
            summary: ProjectedMessage {
                message_id: "compaction:inference-history".into(),
                role: Role::User,
                content: ProjectedContent::Parts(vec![ContentPart::Text {
                    text: format!("<conversation_summary>\n{summary}\n</conversation_summary>"),
                }]),
            },
        })
    }

    pub(super) fn apply(&self, request: &mut ModelRequest) -> bool {
        if request.model.model_id != self.model_id || !request.history.starts_with(&self.prefix) {
            return false;
        }
        request
            .history
            .splice(..self.prefix.len(), [self.summary.clone()]);
        true
    }
}

fn tool_ids(messages: &[ProjectedMessage]) -> (HashSet<&str>, HashSet<&str>) {
    let mut calls = HashSet::new();
    let mut results = HashSet::new();
    for message in messages {
        match &message.content {
            ProjectedContent::Assistant {
                calls: assistant_calls,
                ..
            } => {
                calls.extend(assistant_calls.iter().map(|call| call.call_id.as_str()));
            }
            ProjectedContent::ToolResult(result) => {
                results.insert(result.call_id.as_str());
            }
            ProjectedContent::Parts(_) => {}
        }
    }
    (calls, results)
}
