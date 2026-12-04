//! Compiles rules, skills, MCP metadata, and environment context.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use prost::Message;
use serde_json::Value;

use crate::{
    cursor::{
        protocol::proto::agent::v1 as pb, services::context_sync::RequestContextSynchronizer,
        tools::runtime::McpRoute,
    },
    model::{normalize_tool_name, ToolDefinition},
    store::BlobId,
    Error, Result,
};

const MCP_CATALOG_MAX_BYTES: usize = 24 * 1024;
const MCP_DESCRIPTION_MAX_CHARS: usize = 256;
const MCP_DEFINITION_PATH_MAX_CHARS: usize = 512;
const MCP_DYNAMIC_TOOL_PROMPT_MAX_BYTES: usize = 64 * 1024;
const MCP_DYNAMIC_TOOL_DESCRIPTION_MAX_CHARS: usize = 256;
const MCP_DYNAMIC_TOOL_SCHEMA_DESCRIPTION_MAX_CHARS: usize = 128;

pub async fn hydrate(
    request: &pb::AgentRunRequest,
    context_sync: &RequestContextSynchronizer,
) -> Result<pb::RequestContext> {
    let mut context = request_context(request).cloned().unwrap_or_default();
    let Some(parts) = request
        .action
        .as_ref()
        .and_then(|action| action.request_context_parts.as_ref())
    else {
        if is_background_completion(request) {
            return context_sync
                .load(request.conversation_id.as_deref().unwrap_or_default())
                .await;
        }
        return Ok(context);
    };

    if let Some(current) = context_sync
        .refresh_if_missing(
            parts,
            request.conversation_id.as_deref().unwrap_or_default(),
        )
        .await?
    {
        context.rules = current.rules;
        context.non_file_rules = current.non_file_rules;
        context.cloud_rule = current.cloud_rule;
        context.agent_skills = current.agent_skills;
        context.skill_options = current.skill_options;
        context.custom_subagents = current.custom_subagents;
        context.tools = current.tools;
        context.mcp_instructions = current.mcp_instructions;
        context.mcp_file_system_options = current.mcp_file_system_options;
        context.mcp_meta_tool_options = current.mcp_meta_tool_options;
        return Ok(context);
    }

    if let Some(part) = decode_part::<pb::RequestContextRulesPart>(
        "rules",
        &parts.rules_blob_id,
        parts.rules_byte_length,
        context_sync,
    )
    .await?
    {
        context.rules = part.rules;
        context.non_file_rules = part.non_file_rules;
        context.cloud_rule = part.cloud_rule;
    }
    if let Some(part) = decode_part::<pb::RequestContextSkillsPart>(
        "skills",
        &parts.skills_blob_id,
        parts.skills_byte_length,
        context_sync,
    )
    .await?
    {
        context.agent_skills = part.agent_skills;
        context.skill_options = part.skill_options;
    }
    if let Some(part) = decode_part::<pb::RequestContextSubagentsPart>(
        "subagents",
        &parts.subagents_blob_id,
        parts.subagents_byte_length,
        context_sync,
    )
    .await?
    {
        context.custom_subagents = part.custom_subagents;
    }
    if let Some(part) = decode_part::<pb::RequestContextMcpsPart>(
        "MCP",
        &parts.mcps_blob_id,
        parts.mcps_byte_length,
        context_sync,
    )
    .await?
    {
        context.tools = part.tools;
        context.mcp_instructions = part.mcp_instructions;
        context.mcp_file_system_options = part.mcp_file_system_options;
        context.mcp_meta_tool_options = part.mcp_meta_tool_options;
    }
    Ok(context)
}

fn is_background_completion(request: &pb::AgentRunRequest) -> bool {
    matches!(
        request
            .action
            .as_ref()
            .and_then(|action| action.action.as_ref()),
        Some(pb::conversation_action::Action::BackgroundTaskCompletionAction(_))
    )
}

async fn decode_part<T: Message + Default>(
    name: &str,
    raw_id: &[u8],
    expected_length: u32,
    context_sync: &RequestContextSynchronizer,
) -> Result<Option<T>> {
    if raw_id.is_empty() {
        if expected_length != 0 {
            return Err(Error::Protocol(format!(
                "{name} context has a byte length but no BlobID"
            )));
        }
        return Ok(None);
    }
    let id = BlobId::from_bytes(raw_id)?;
    let data = context_sync.get(&id).await?.ok_or_else(|| {
        Error::Protocol(format!(
            "{name} context Blob is missing: {}",
            id.to_base64()
        ))
    })?;
    if data.len() != expected_length as usize {
        return Err(Error::Protocol(format!(
            "{name} context Blob length mismatch: expected {expected_length}, got {}",
            data.len()
        )));
    }
    T::decode(data.as_slice())
        .map(Some)
        .map_err(|error| Error::Protocol(format!("invalid {name} context Blob: {error}")))
}

/// 把本地 md 规则目录(rules 服务的存储)合并进请求上下文,
/// 使 BYOK 运行在 IDE 未携带这些规则时也能消费它们。
/// 与 IDE 已发规则按内容去重;读取失败只告警,不影响运行。
pub fn merge_local_rules(context: &mut pb::RequestContext, rules_dir: &Path) {
    let records = match crate::cursor::services::knowledge::RuleStore::open(rules_dir.into())
        .and_then(|store| store.list())
    {
        Ok(records) => records,
        Err(error) => {
            tracing::warn!(%error, "cannot read local rules; continuing without them");
            return;
        }
    };
    let existing = context
        .rules
        .iter()
        .chain(context.non_file_rules.iter())
        .map(|rule| rule.content.trim().to_owned())
        .chain(context.cloud_rule.iter().map(|rule| rule.trim().to_owned()))
        .collect::<HashSet<_>>();
    for record in records {
        if record.knowledge.trim().is_empty() || existing.contains(record.knowledge.trim()) {
            continue;
        }
        context.non_file_rules.push(pb::CursorRule {
            content: record.knowledge,
            ..Default::default()
        });
    }
}

pub fn request_context(request: &pb::AgentRunRequest) -> Option<&pb::RequestContext> {
    let action = request.action.as_ref()?;
    action
        .request_context_parts
        .as_ref()
        .and_then(|parts| parts.dynamic_context.as_ref())
        .or_else(|| match action.action.as_ref()? {
            pb::conversation_action::Action::UserMessageAction(action) => {
                action.request_context.as_ref()
            }
            pb::conversation_action::Action::ExecutePlanAction(action) => {
                action.request_context.as_ref()
            }
            _ => None,
        })
}

pub fn compile_context(context: &pb::RequestContext, today: &str) -> String {
    let mut sections = Vec::new();
    let mut transcripts = None;
    if let Some(env) = &context.env {
        let workspace = env
            .workspace_paths
            .first()
            .map(String::as_str)
            .unwrap_or("");
        let repo = context.git_repos.iter().find(|repo| repo.path == workspace);
        sections.push(format!(
            "<user_info>\nOS Version: {}\n\nShell: {}\n\nWorkspace Path: {}\n\nIs directory a git repo: {}\n\nTerminals folder: {}\n\nToday's date: {}\n\nNote: Prefer using absolute paths over relative paths as tool call args when possible.\n</user_info>",
            env.os_version,
            env.shell,
            workspace,
            repo.map(|repo| format!("Yes, at {}", repo.path)).unwrap_or_else(|| "No".into()),
            env.terminals_folder,
            today,
        ));
        if !env.agent_transcripts_folder.is_empty() {
            transcripts = Some(format!(
                "<agent_transcripts>\nAgent transcripts (past chats) live in {}. They have names like <uuid>.jsonl, cite parent chat transcripts to the user as [<title for chat <=6 words>\n](<uuid excluding .jsonl>). Don't discuss the folder structure.\n</agent_transcripts>",
                env.agent_transcripts_folder
            ));
        }
    }
    sections.extend(context.git_repos.iter().map(|repo| {
        format!(
            "<git_status>\nThis is the git status at the start of the conversation. Note that this status is a snapshot in time, and will not update during the conversation.\n\n\nGit repo: {}\n\n```\n{}\n```\n</git_status>",
            repo.path, repo.status
        )
    }));
    sections.extend(transcripts);
    let skill_contents = context
        .agent_skills
        .iter()
        .map(|skill| skill.content.as_str())
        .filter(|content| !content.is_empty())
        .collect::<HashSet<_>>();
    let mut rules = context
        .rules
        .iter()
        .chain(context.non_file_rules.iter())
        .filter(|rule| {
            !rule.content.trim().is_empty()
                && !is_skill_rule(rule)
                && !skill_contents.contains(rule.content.as_str())
        })
        .map(|rule| format!("<user_rule>\n{}\n</user_rule>", rule.content))
        .collect::<Vec<_>>();
    rules.extend(
        context
            .cloud_rule
            .iter()
            .map(|rule| format!("<user_rule>\n{rule}\n</user_rule>")),
    );
    if !rules.is_empty() {
        sections.push(format!("<rules>\n{}\n</rules>", rules.join("\n")));
    }
    let skills = context
        .agent_skills
        .iter()
        .filter(|skill| !skill.disable_model_invocation)
        .map(|skill| {
            format!(
                "<agent_skill fullPath=\"{}\">{}</agent_skill>",
                xml(&skill.full_path),
                xml(&skill.description),
            )
        })
        .collect::<Vec<_>>();
    if !skills.is_empty() {
        sections.push(format!(
            "<agent_skills>\n<available_skills>\n{}\n</available_skills>\n</agent_skills>",
            skills.join("\n")
        ));
    }
    let subagents = context
        .custom_subagents
        .iter()
        .map(|agent| {
            format!(
                "<subagent name=\"{}\">{}</subagent>",
                xml(&agent.name),
                agent.description
            )
        })
        .collect::<Vec<_>>();
    if !subagents.is_empty() {
        sections.push(format!(
            "<subagents>\n{}\n</subagents>",
            subagents.join("\n")
        ));
    }
    if let Some(catalog) = context
        .mcp_meta_tool_options
        .as_ref()
        .and_then(compile_mcp_catalog)
    {
        sections.push(catalog);
    }
    sections.join("\n\n")
}

fn compile_mcp_catalog(options: &pb::McpMetaToolOptions) -> Option<String> {
    let instruction = "Use definition_path when present. Otherwise call GetMcpTools for one specific server and tool to retrieve its schema before calling it with CallMcpTool. If a tool is not listed, use GetMcpTools to discover it. Avoid fetching the full catalog unless necessary.";
    let open = format!("<mcp_meta_tools>\n{instruction}\n<mcp_meta_tool_servers>\n");
    let close = "\n</mcp_meta_tool_servers>\n</mcp_meta_tools>";
    const FOOTER_RESERVE: usize = 160;
    if open.len() + close.len() + FOOTER_RESERVE > MCP_CATALOG_MAX_BYTES {
        return None;
    }

    let mut descriptors = options.mcp_descriptors.iter().collect::<Vec<_>>();
    descriptors.sort_by(|left, right| {
        left.server_identifier
            .cmp(&right.server_identifier)
            .then_with(|| left.server_name.cmp(&right.server_name))
    });

    let mut output = open;
    let mut omitted_servers = 0;
    let mut omitted_tools = 0;
    let mut has_tools = false;
    for server in descriptors {
        if server.server_identifier.trim().is_empty() {
            continue;
        }
        let tools = server
            .tools
            .iter()
            .filter(|tool| !tool.tool_name.trim().is_empty())
            .collect::<Vec<_>>();
        if tools.is_empty() {
            continue;
        }
        has_tools = true;

        let display_name = if server.server_name.trim().is_empty() {
            &server.server_identifier
        } else {
            &server.server_name
        };
        let server_header = format!(
            "<mcp_meta_tool_server name=\"{}\" identifier=\"{}\">\n<tools>\n",
            xml(display_name),
            xml(&server.server_identifier),
        );
        let server_close = "\n</tools>\n</mcp_meta_tool_server>\n";
        if output.len() + server_header.len() + server_close.len() + close.len() + FOOTER_RESERVE
            > MCP_CATALOG_MAX_BYTES
        {
            omitted_servers += 1;
            omitted_tools += tools.len();
            continue;
        }

        output.push_str(&server_header);
        let mut visible_tools = 0;
        for tool in tools {
            let entry = compile_mcp_tool(tool);
            if output.len() + entry.len() + server_close.len() + close.len() + FOOTER_RESERVE
                > MCP_CATALOG_MAX_BYTES
            {
                omitted_tools += 1;
                continue;
            }
            output.push_str(&entry);
            output.push('\n');
            visible_tools += 1;
        }
        if visible_tools == 0 {
            omitted_servers += 1;
        }
        output.push_str(server_close);
    }

    if omitted_servers != 0 || omitted_tools != 0 {
        output.push_str(&format!(
            "<mcp_catalog_omitted servers=\"{omitted_servers}\" tools=\"{omitted_tools}\" />\n"
        ));
    }
    output.push_str(close);
    debug_assert!(output.len() <= MCP_CATALOG_MAX_BYTES);
    tracing::info!(
        catalog_bytes = output.len(),
        omitted_servers,
        omitted_tools,
        "compiled bounded Cursor MCP catalog"
    );
    has_tools.then_some(output)
}

fn compile_mcp_tool(tool: &pb::McpToolDescriptor) -> String {
    let mut lines = vec![format!("<mcp_tool name=\"{}\">", xml(&tool.tool_name))];
    if let Some(path) = tool.definition_path.as_deref().filter(|value| {
        !value.trim().is_empty() && value.chars().count() <= MCP_DEFINITION_PATH_MAX_CHARS
    }) {
        lines.push(format!("<definition_path>{}</definition_path>", xml(path)));
    }
    if let Some(description) = tool
        .description
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        lines.push(format!(
            "<description>{}</description>",
            xml(&truncate_chars(description, MCP_DESCRIPTION_MAX_CHARS))
        ));
    }
    lines.push("</mcp_tool>".into());
    lines.join("\n")
}

fn truncate_chars(value: &str, limit: usize) -> String {
    let mut characters = value.chars();
    let truncated = characters.by_ref().take(limit).collect::<String>();
    if characters.next().is_some() {
        format!("{truncated}...")
    } else {
        truncated
    }
}

pub fn meta_mcp_routes(context: &pb::RequestContext) -> HashMap<(String, String), McpRoute> {
    context
        .mcp_meta_tool_options
        .as_ref()
        .into_iter()
        .flat_map(|options| &options.mcp_descriptors)
        .filter(|server| !server.server_identifier.trim().is_empty())
        .flat_map(|server| {
            server.tools.iter().filter_map(move |tool| {
                if tool.tool_name.trim().is_empty() {
                    return None;
                }
                let provider_identifier = if server.server_name.trim().is_empty() {
                    server.server_identifier.clone()
                } else {
                    server.server_name.clone()
                };
                Some((
                    (server.server_identifier.clone(), tool.tool_name.clone()),
                    McpRoute {
                        name: format!("{}-{}", server.server_identifier, tool.tool_name),
                        provider_identifier,
                        tool_name: tool.tool_name.clone(),
                        description: tool.description.clone().unwrap_or_default(),
                    },
                ))
            })
        })
        .collect()
}

pub fn prompt_dynamic_mcp_tools(
    dynamic: &BTreeMap<String, (pb::McpToolDefinition, ToolDefinition)>,
    context: &pb::RequestContext,
    context_window_tokens: Option<u64>,
) -> Vec<ToolDefinition> {
    let routes = meta_mcp_routes(context);
    let mut routed_count = 0;
    let mut inline_schema_bytes = 0;
    let mut prompt_tools = dynamic
        .values()
        .filter_map(|(wire, definition)| {
            let can_call_through_meta_tool =
                routes.iter().any(|((server_id, tool_name), route)| {
                    tool_name == &wire.tool_name
                        && (server_id == &wire.provider_identifier
                            || route.provider_identifier == wire.provider_identifier
                            || route.name == wire.name)
                });
            if can_call_through_meta_tool {
                routed_count += 1;
                return None;
            }

            inline_schema_bytes +=
                serde_json::to_vec(definition).map_or(0, |encoded| encoded.len());
            let mut definition = definition.clone();
            definition.description = truncate_chars(
                &definition.description,
                MCP_DYNAMIC_TOOL_DESCRIPTION_MAX_CHARS,
            );
            compact_dynamic_schema(
                &mut definition.parameters,
                MCP_DYNAMIC_TOOL_SCHEMA_DESCRIPTION_MAX_CHARS,
            );
            Some(definition)
        })
        .collect::<Vec<_>>();

    let prompt_budget_bytes = dynamic_tool_prompt_budget(context_window_tokens);
    let mut prompt_tool_bytes = dynamic_tools_bytes(&prompt_tools);
    let mut schema_descriptions_removed = 0;
    let mut schema_collapsed_count = 0;

    if prompt_tool_bytes > prompt_budget_bytes {
        for tool in &mut prompt_tools {
            if strip_schema_descriptions(&mut tool.parameters) {
                schema_descriptions_removed += 1;
            }
        }
        prompt_tool_bytes = dynamic_tools_bytes(&prompt_tools);
    }

    if prompt_tool_bytes > prompt_budget_bytes {
        let mut largest_schemas = (0..prompt_tools.len()).collect::<Vec<_>>();
        largest_schemas.sort_by_key(|index| {
            std::cmp::Reverse(
                serde_json::to_vec(&prompt_tools[*index].parameters)
                    .map_or(0, |encoded| encoded.len()),
            )
        });
        for index in largest_schemas {
            if prompt_tool_bytes <= prompt_budget_bytes {
                break;
            }
            let tool = &mut prompt_tools[index];
            let old_bytes = serde_json::to_vec(&tool.parameters).map_or(0, |encoded| encoded.len());
            tool.parameters = serde_json::json!({"type": "object"});
            let new_bytes = serde_json::to_vec(&tool.parameters).map_or(0, |encoded| encoded.len());
            prompt_tool_bytes = prompt_tool_bytes
                .saturating_sub(old_bytes)
                .saturating_add(new_bytes);
            schema_collapsed_count += 1;
        }
    }

    if prompt_tool_bytes > prompt_budget_bytes {
        for tool in &mut prompt_tools {
            tool.description = truncate_chars(&tool.description, 64);
        }
        prompt_tool_bytes = dynamic_tools_bytes(&prompt_tools);
    }
    if prompt_tool_bytes > prompt_budget_bytes {
        for tool in &mut prompt_tools {
            tool.description.clear();
        }
        prompt_tool_bytes = dynamic_tools_bytes(&prompt_tools);
    }

    tracing::info!(
        dynamic_tool_count = dynamic.len(),
        meta_routed_tool_count = routed_count,
        inline_tool_count = prompt_tools.len(),
        inline_schema_bytes,
        prompt_tool_bytes,
        prompt_budget_bytes,
        tools_with_schema_descriptions_removed = schema_descriptions_removed,
        schema_collapsed_count,
        over_budget_bytes = prompt_tool_bytes.saturating_sub(prompt_budget_bytes),
        "compiled bounded Cursor dynamic MCP tools"
    );
    prompt_tools
}

fn dynamic_tool_prompt_budget(context_window_tokens: Option<u64>) -> usize {
    context_window_tokens
        .map(|window| {
            window
                .saturating_div(2)
                .clamp(4 * 1024, MCP_DYNAMIC_TOOL_PROMPT_MAX_BYTES as u64) as usize
        })
        .unwrap_or(MCP_DYNAMIC_TOOL_PROMPT_MAX_BYTES)
}

fn compact_dynamic_schema(value: &mut Value, description_limit: usize) {
    match value {
        Value::Object(object) => {
            for key in [
                "example",
                "examples",
                "title",
                "markdownDescription",
                "$comment",
            ] {
                object.remove(key);
            }
            if let Some(Value::String(description)) = object.get_mut("description") {
                *description = truncate_chars(description, description_limit);
            }
            for value in object.values_mut() {
                compact_dynamic_schema(value, description_limit);
            }
        }
        Value::Array(values) => {
            for value in values {
                compact_dynamic_schema(value, description_limit);
            }
        }
        _ => {}
    }
}

fn strip_schema_descriptions(value: &mut Value) -> bool {
    match value {
        Value::Object(object) => {
            let removed = object.remove("description").is_some();
            object.values_mut().fold(removed, |removed, value| {
                strip_schema_descriptions(value) || removed
            })
        }
        Value::Array(values) => values.iter_mut().fold(false, |removed, value| {
            strip_schema_descriptions(value) || removed
        }),
        _ => false,
    }
}

fn dynamic_tools_bytes(tools: &[ToolDefinition]) -> usize {
    tools.iter().fold(0_usize, |total, tool| {
        total.saturating_add(serde_json::to_vec(tool).map_or(0, |encoded| encoded.len()))
    })
}

fn is_skill_rule(rule: &pb::CursorRule) -> bool {
    Path::new(&rule.full_path)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("SKILL.md"))
}

pub fn selected_context(user: &pb::UserMessage) -> Option<String> {
    let selected = user.selected_context.as_ref()?;
    let mut sections = selected.extra_context.clone();
    sections.extend(
        selected
            .files
            .iter()
            .map(|file| format!("<file path=\"{}\">\n{}\n</file>", file.path, file.content)),
    );
    sections.extend(
        selected
            .code_selections
            .iter()
            .map(|value| format!("<code path=\"{}\">\n{}\n</code>", value.path, value.content)),
    );
    sections.extend(selected.terminals.iter().map(|value| {
        format!(
            "<terminal title=\"{}\">\n{}\n</terminal>",
            value.title.as_deref().unwrap_or_default(),
            value.content
        )
    }));
    sections.extend(selected.terminal_selections.iter().map(|value| {
        format!(
            "<terminal_selection title=\"{}\">\n{}\n</terminal_selection>",
            value.title.as_deref().unwrap_or_default(),
            value.content
        )
    }));
    sections.extend(selected.cursor_rules.iter().filter_map(|value| {
        value.rule.as_ref().map(|rule| {
            format!(
                "<rule path=\"{}\">\n{}\n</rule>",
                rule.full_path, rule.content
            )
        })
    }));
    sections.extend(selected.cursor_commands.iter().map(|value| {
        format!(
            "<command name=\"{}\">\n{}\n</command>",
            value.name, value.content
        )
    }));
    sections.extend(selected.selected_skills.iter().map(|value| {
        format!(
            "<skill path=\"{}\">\n{}\n{}\n</skill>",
            value.full_path, value.description, value.content
        )
    }));
    sections.extend(selected.external_links.iter().map(|value| {
        format!(
            "External link: {}{}",
            value.url,
            value
                .pdf_content
                .as_deref()
                .map(|content| format!("\n{content}"))
                .unwrap_or_default()
        )
    }));
    Some(sections.join("\n\n"))
}

pub fn dynamic_mcp(
    request: &pb::AgentRunRequest,
    context: &pb::RequestContext,
) -> Result<BTreeMap<String, (pb::McpToolDefinition, ToolDefinition)>> {
    let direct = request
        .mcp_tools
        .iter()
        .flat_map(|tools| tools.mcp_tools.iter());
    let contextual = context.tools.iter();
    let mut output = BTreeMap::new();
    for wire in direct.chain(contextual) {
        if wire.name.is_empty() {
            return Err(Error::Protocol(
                "MCP tool definition is missing name".into(),
            ));
        }
        let parameters = match wire.input_schema_json.as_deref() {
            Some(json) if !json.trim().is_empty() => serde_json::from_str(json)?,
            _ => prost_value(wire.input_schema.as_ref().ok_or_else(|| {
                Error::Protocol(format!("MCP tool {} is missing input schema", wire.name))
            })?),
        };
        let parameters = normalize_mcp_parameters(&wire.name, parameters)?;
        let name = normalize_tool_name(&wire.name);
        let definition = ToolDefinition {
            name: name.clone(),
            description: wire.description.clone(),
            parameters,
        };
        if output
            .insert(name.clone(), (wire.clone(), definition))
            .is_some()
        {
            return Err(Error::Protocol(format!(
                "duplicate MCP tool name after normalization: {name}"
            )));
        }
    }
    Ok(output)
}

fn normalize_mcp_parameters(tool_name: &str, mut parameters: Value) -> Result<Value> {
    let schema = parameters
        .as_object_mut()
        .ok_or_else(|| invalid_mcp_parameters(tool_name))?;
    match schema.get("type") {
        Some(Value::String(schema_type)) if schema_type == "object" => return Ok(parameters),
        Some(_) => return Err(invalid_mcp_parameters(tool_name)),
        None => {}
    }
    let object_only_union = ["anyOf", "oneOf"].into_iter().any(|keyword| {
        schema
            .get(keyword)
            .and_then(Value::as_array)
            .is_some_and(|branches| {
                !branches.is_empty()
                    && branches.iter().all(|branch| {
                        branch
                            .as_object()
                            .and_then(|branch| branch.get("type"))
                            .and_then(Value::as_str)
                            == Some("object")
                    })
            })
    });
    if !object_only_union {
        return Err(invalid_mcp_parameters(tool_name));
    }
    // OpenAI-compatible function schemas (and the corresponding schema
    // validators used by other providers) require the root schema to declare
    // an object type. Cursor's app-control MCP sometimes sends an object-only
    // `anyOf`/`oneOf` schema without that root annotation. Preserve the union
    // while adding the annotation to the model-facing copy.
    schema.insert("type".into(), Value::String("object".into()));
    Ok(parameters)
}

fn invalid_mcp_parameters(tool_name: &str) -> Error {
    Error::Protocol(format!(
        "MCP tool {tool_name} input schema must describe an object"
    ))
}

fn prost_value(value: &prost_types::Value) -> Value {
    use prost_types::value::Kind;
    match value.kind.as_ref() {
        None | Some(Kind::NullValue(_)) => Value::Null,
        Some(Kind::NumberValue(value)) => serde_json::Number::from_f64(*value)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        Some(Kind::StringValue(value)) => Value::String(value.clone()),
        Some(Kind::BoolValue(value)) => Value::Bool(*value),
        Some(Kind::StructValue(value)) => Value::Object(
            value
                .fields
                .iter()
                .map(|(key, value)| (key.clone(), prost_value(value)))
                .collect(),
        ),
        Some(Kind::ListValue(value)) => {
            Value::Array(value.values.iter().map(prost_value).collect())
        }
    }
}

fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_context_descriptors_do_not_inline_input_schemas() {
        let context = pb::RequestContext {
            mcp_meta_tool_options: Some(pb::McpMetaToolOptions {
                enabled: true,
                mcp_descriptors: vec![pb::McpDescriptor {
                    server_identifier: "docs".into(),
                    server_name: "Documentation".into(),
                    tools: vec![pb::McpToolDescriptor {
                        tool_name: "search".into(),
                        description: Some("Search documentation".into()),
                        input_schema_json: Some(
                            r#"{"type":"object","properties":{"query":{"type":"string"}}}"#.into(),
                        ),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            }),
            ..Default::default()
        };

        let compiled = compile_context(&context, "today");

        assert!(compiled.contains("Documentation"));
        assert!(compiled.contains("search"));
        assert!(compiled.contains("Search documentation"));
        assert!(!compiled.contains("<input_schema>"));
        assert!(!compiled.contains("\"properties\""));
    }

    #[test]
    fn large_mcp_catalog_is_bounded_and_points_to_lazy_discovery() {
        let descriptor = pb::McpDescriptor {
            server_identifier: "large-server".into(),
            server_name: "Large server".into(),
            tools: (0..256)
                .map(|index| pb::McpToolDescriptor {
                    tool_name: format!("tool_{index:03}"),
                    description: Some("description ".repeat(1_000)),
                    input_schema_json: Some(
                        r#"{"type":"object","properties":{"query":{"type":"string"}}}"#.into(),
                    ),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let context = pb::RequestContext {
            mcp_meta_tool_options: Some(pb::McpMetaToolOptions {
                enabled: true,
                mcp_descriptors: vec![descriptor],
            }),
            ..Default::default()
        };

        let compiled = compile_context(&context, "today");

        assert!(
            compiled.len() <= 32 * 1024,
            "MCP request context was {} bytes",
            compiled.len()
        );
        assert!(compiled.contains("GetMcpTools"));
        assert!(compiled.contains("omitted"));
        assert!(!compiled.contains("\"properties\""));
    }

    #[test]
    fn only_mcp_tools_with_a_generic_route_are_lazy_loaded() {
        let definition = |name: &str, provider_identifier: &str, tool_name: &str| {
            let wire = pb::McpToolDefinition {
                name: name.into(),
                provider_identifier: provider_identifier.into(),
                tool_name: tool_name.into(),
                description: format!("{name} description"),
                input_schema_json: Some(r#"{"type":"object"}"#.into()),
                ..Default::default()
            };
            let prompt = ToolDefinition {
                name: name.into(),
                description: wire.description.clone(),
                parameters: serde_json::json!({"type": "object"}),
            };
            (name.into(), (wire, prompt))
        };
        let dynamic = BTreeMap::from([
            definition("docs-search", "docs", "search"),
            definition("documentation-search", "Documentation", "search"),
            definition("local-command", "Local", "command"),
        ]);
        let context = pb::RequestContext {
            mcp_meta_tool_options: Some(pb::McpMetaToolOptions {
                enabled: true,
                mcp_descriptors: vec![pb::McpDescriptor {
                    server_name: "Documentation".into(),
                    server_identifier: "docs".into(),
                    tools: vec![pb::McpToolDescriptor {
                        tool_name: "search".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            }),
            ..Default::default()
        };

        let tools = prompt_dynamic_mcp_tools(&dynamic, &context, Some(128_000));

        assert_eq!(
            tools
                .iter()
                .map(|tool| tool.name.as_str())
                .collect::<Vec<_>>(),
            ["local-command"]
        );
    }

    #[test]
    fn unmatched_provider_keeps_dynamic_schema_even_if_tool_name_is_unique() {
        let wire = pb::McpToolDefinition {
            name: "opaque-provider_lookup".into(),
            provider_identifier: "opaque-provider".into(),
            tool_name: "lookup".into(),
            description: "Lookup a record".into(),
            input_schema_json: Some(
                r#"{"type":"object","properties":{"id":{"type":"string"}}}"#.into(),
            ),
            ..Default::default()
        };
        let dynamic = BTreeMap::from([(
            wire.name.clone(),
            (
                wire,
                ToolDefinition {
                    name: "opaque-provider_lookup".into(),
                    description: "Lookup a record".into(),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": { "id": { "type": "string" } }
                    }),
                },
            ),
        )]);
        let context = pb::RequestContext {
            mcp_meta_tool_options: Some(pb::McpMetaToolOptions {
                enabled: true,
                mcp_descriptors: vec![pb::McpDescriptor {
                    server_name: "Records".into(),
                    server_identifier: "records-server".into(),
                    tools: vec![pb::McpToolDescriptor {
                        tool_name: "lookup".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
            }),
            ..Default::default()
        };

        let prompt_tools = prompt_dynamic_mcp_tools(&dynamic, &context, Some(128_000));

        assert_eq!(prompt_tools.len(), 1);
        assert_eq!(prompt_tools[0].name, "opaque-provider_lookup");
        assert_eq!(
            prompt_tools[0].parameters["properties"]["id"]["type"],
            "string"
        );
    }

    #[test]
    fn duplicate_tool_names_are_not_lazily_routed_without_an_identifier_match() {
        let wire = pb::McpToolDefinition {
            name: "opaque-provider_search".into(),
            provider_identifier: "opaque-provider".into(),
            tool_name: "search".into(),
            description: "Search".into(),
            input_schema_json: Some(r#"{"type":"object"}"#.into()),
            ..Default::default()
        };
        let dynamic = BTreeMap::from([(
            wire.name.clone(),
            (
                wire,
                ToolDefinition {
                    name: "opaque-provider_search".into(),
                    description: "Search".into(),
                    parameters: serde_json::json!({"type": "object"}),
                },
            ),
        )]);
        let context = pb::RequestContext {
            mcp_meta_tool_options: Some(pb::McpMetaToolOptions {
                enabled: true,
                mcp_descriptors: ["docs", "code"]
                    .into_iter()
                    .map(|server_identifier| pb::McpDescriptor {
                        server_name: format!("{server_identifier} server"),
                        server_identifier: server_identifier.into(),
                        tools: vec![pb::McpToolDescriptor {
                            tool_name: "search".into(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    })
                    .collect(),
            }),
            ..Default::default()
        };

        let prompt_tools = prompt_dynamic_mcp_tools(&dynamic, &context, Some(128_000));

        assert_eq!(prompt_tools.len(), 1);
        assert_eq!(prompt_tools[0].name, "opaque-provider_search");
    }

    #[test]
    fn oversized_dynamic_mcp_catalog_keeps_tools_within_prompt_budget() {
        let dynamic = (0..211)
            .map(|index| {
                let name = format!("server_{index:03}_tool");
                let wire = pb::McpToolDefinition {
                    name: name.clone(),
                    provider_identifier: format!("server_{index:03}"),
                    tool_name: "tool".into(),
                    description: "Tool description. ".repeat(80),
                    input_schema_json: None,
                    ..Default::default()
                };
                let properties = (0..24)
                    .map(|field| {
                        (
                            format!("field_{field:02}"),
                            serde_json::json!({
                                "type": "string",
                                "description": "Parameter description. ".repeat(40)
                            }),
                        )
                    })
                    .collect::<serde_json::Map<_, _>>();
                let prompt = ToolDefinition {
                    name: name.clone(),
                    description: wire.description.clone(),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": properties,
                        "required": ["field_00"]
                    }),
                };
                (name, (wire, prompt))
            })
            .collect::<BTreeMap<_, _>>();

        let prompt_tools =
            prompt_dynamic_mcp_tools(&dynamic, &pb::RequestContext::default(), Some(128_000));

        let prompt_bytes = prompt_tools
            .iter()
            .map(|tool| serde_json::to_vec(tool).unwrap().len())
            .sum::<usize>();
        assert_eq!(prompt_tools.len(), 211);
        assert!(prompt_bytes <= dynamic_tool_prompt_budget(Some(128_000)));
        assert!(prompt_tools
            .iter()
            .all(|tool| tool.parameters["type"] == "object"));
        assert!(prompt_tools
            .iter()
            .any(|tool| tool.name == "server_000_tool"));
        assert!(prompt_tools
            .iter()
            .any(|tool| tool.name == "server_210_tool"));
    }

    fn rule(content: &str) -> pb::CursorRule {
        pb::CursorRule {
            content: content.into(),
            ..Default::default()
        }
    }

    #[test]
    fn merge_local_rules_appends_and_dedupes_by_content() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("a.md"), "shared rule").unwrap();
        std::fs::write(directory.path().join("b.md"), "local only rule").unwrap();
        std::fs::write(directory.path().join("c.md"), "   \n").unwrap();

        let mut context = pb::RequestContext {
            non_file_rules: vec![rule("  shared rule  ")],
            ..Default::default()
        };
        merge_local_rules(&mut context, directory.path());

        let contents = context
            .non_file_rules
            .iter()
            .map(|rule| rule.content.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            contents,
            ["  shared rule  ", "local only rule"],
            "IDE-sent duplicate is kept once and blank local rules are skipped"
        );
    }

    #[test]
    fn merge_local_rules_survives_a_missing_directory() {
        let directory = tempfile::tempdir().unwrap();
        let mut context = pb::RequestContext::default();
        merge_local_rules(&mut context, &directory.path().join("nested/rules"));
        assert!(context.non_file_rules.is_empty());
    }
}
