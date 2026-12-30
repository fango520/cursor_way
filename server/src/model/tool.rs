//! Defines Tool calls, results, and Tool round identities.
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ProviderReplayState;

pub fn normalize_tool_name(name: &str) -> String {
    let normalized = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if normalized.is_empty() {
        "_".into()
    } else {
        normalized
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// Returns the schema accepted by OpenAI-compatible function/tool endpoints.
///
/// Cursor can send a valid JSON Schema union at the root of an agent tool
/// descriptor. OpenAI-compatible gateways commonly require the root of
/// `function.parameters` to be an object schema and reject root `oneOf`,
/// `anyOf`, `allOf`, `enum`, `const`, or `not`. Keep the original schema in
/// Cursor/MCP state and flatten only the provider-facing copy.
pub fn openai_function_parameters(parameters: &Value) -> Value {
    let Some(root) = parameters.as_object() else {
        return serde_json::json!({"type": "object", "properties": {}});
    };

    let mut schema = root.clone();
    let mut properties = schema
        .remove("properties")
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let mut changed = false;
    let mut required = schema
        .remove("required")
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect::<Vec<_>>();

    for key in ["oneOf", "anyOf", "allOf"] {
        let Some(serde_json::Value::Array(branches)) = schema.remove(key) else {
            continue;
        };
        changed = true;
        for branch in branches {
            let Some(branch) = branch.as_object() else {
                continue;
            };
            if let Some(branch_properties) = branch.get("properties").and_then(Value::as_object) {
                for (name, value) in branch_properties {
                    properties
                        .entry(name.clone())
                        .or_insert_with(|| value.clone());
                }
            }
            if key == "allOf" {
                if let Some(branch_required) = branch.get("required").and_then(Value::as_array) {
                    required.extend(
                        branch_required
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned),
                    );
                }
            }
        }
    }

    for key in ["enum", "const", "not"] {
        if schema.remove(key).is_some() {
            changed = true;
        }
    }

    let root_type_is_object = schema
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind == "object");
    if !root_type_is_object {
        changed = true;
        schema.insert("type".into(), Value::String("object".into()));
    }

    if !changed {
        return parameters.clone();
    }

    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        required.sort();
        required.dedup();
        schema.insert(
            "required".into(),
            Value::Array(required.into_iter().map(Value::String).collect()),
        );
    } else {
        schema.remove("required");
    }
    Value::Object(schema)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub index: usize,
    pub call_id: String,
    pub model_call_id: String,
    pub name: String,
    pub arguments_text: String,
    pub arguments: Value,
    pub argument_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolResult {
    pub call_id: String,
    pub content: String,
    pub is_error: bool,
    pub image: Option<ToolImageReference>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolImageReference {
    pub blob_id: String,
    pub mime_type: String,
    pub path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ToolRoundAssistant {
    pub text: String,
    pub thinking: String,
    pub model_call_id: String,
    pub replay_state: Option<ProviderReplayState>,
}

#[cfg(test)]
mod tests {
    use super::openai_function_parameters;
    use serde_json::json;

    #[test]
    fn flattens_root_union_for_openai_function_schema() {
        let schema = json!({
            "oneOf": [
                {
                    "type": "object",
                    "properties": {"path": {"type": "string"}},
                    "required": ["path"]
                },
                {
                    "type": "object",
                    "properties": {"uri": {"type": "string"}},
                    "required": ["uri"]
                }
            ]
        });

        let normalized = openai_function_parameters(&schema);
        assert_eq!(normalized["type"], "object");
        assert!(normalized.get("oneOf").is_none());
        assert!(normalized["properties"].get("path").is_some());
        assert!(normalized["properties"].get("uri").is_some());
        assert!(normalized.get("required").is_none());
    }

    #[test]
    fn removes_disallowed_root_keywords_but_preserves_nested_unions() {
        let schema = json!({
            "type": "object",
            "enum": [{"value": "x"}],
            "properties": {
                "value": {"anyOf": [{"type": "string"}, {"type": "number"}]}
            }
        });

        let normalized = openai_function_parameters(&schema);
        assert_eq!(normalized["type"], "object");
        assert!(normalized.get("enum").is_none());
        assert_eq!(
            normalized["properties"]["value"],
            schema["properties"]["value"]
        );
    }

    #[test]
    fn preserves_regular_object_schema() {
        let schema = json!({
            "type": "object",
            "properties": {"path": {"type": "string"}},
            "required": ["path"]
        });
        assert_eq!(openai_function_parameters(&schema), schema);
    }
}
