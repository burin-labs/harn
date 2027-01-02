use super::handle_local::coerce_integer_like_tool_args;

/// Durable native call shared by every provider adapter.
///
/// Provider-specific continuation data has one explicit extension envelope;
/// arbitrary provider wire fields never become conversation fields.
#[derive(Debug, serde::Serialize)]
struct ConversationToolCall {
    id: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    toolset_name: Option<String>,
    arguments: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_metadata: Option<serde_json::Value>,
}

impl ConversationToolCall {
    fn from_result(value: &serde_json::Value) -> Self {
        let id = value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let name = value
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let arguments = value
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({}));
        let mut provider_metadata = value
            .get("provider_metadata")
            .filter(|metadata| metadata.is_object())
            .cloned();
        if let Some(signature) = crate::llm::providers::gemini_tool_call_thought_signature(value) {
            let metadata = provider_metadata.get_or_insert_with(|| serde_json::json!({}));
            metadata["gemini"]["thought_signature"] = serde_json::json!(signature);
        }
        Self {
            id,
            name,
            toolset_name: value
                .get("toolset_name")
                .and_then(serde_json::Value::as_str)
                .filter(|namespace| !namespace.is_empty())
                .map(str::to_owned),
            arguments,
            provider_metadata,
        }
    }
}

/// Build Harn's provider-neutral assistant tool-call message.
///
/// Durable conversation history never stores a provider wire shape. Every
/// provider adapter projects this `{id, name, arguments}` contract at egress.
pub(crate) fn build_assistant_tool_message(
    text: &str,
    tool_calls: &[serde_json::Value],
) -> serde_json::Value {
    let tool_calls = tool_calls
        .iter()
        .map(ConversationToolCall::from_result)
        .collect::<Vec<_>>();
    serde_json::json!({
        "role": "assistant",
        "content": text,
        "tool_calls": tool_calls,
    })
}

/// Build a durable assistant message for transcript/run-record storage.
/// Prefer canonical structured blocks when available so hosts can restore
/// richer assistant state without reparsing visible text.
pub(crate) fn build_assistant_response_message(
    text: &str,
    blocks: &[serde_json::Value],
    tool_calls: &[serde_json::Value],
    reasoning: Option<&str>,
) -> serde_json::Value {
    let portable_blocks = blocks
        .iter()
        .filter(|block| !crate::llm::reasoning_history::is_signed_anthropic_block(block))
        .cloned()
        .collect::<Vec<_>>();
    let mut message = if !tool_calls.is_empty() {
        build_assistant_tool_message(text, tool_calls)
    } else if !portable_blocks.is_empty() {
        serde_json::json!({
            "role": "assistant",
            "content": portable_blocks,
        })
    } else {
        serde_json::json!({
            "role": "assistant",
            "content": text,
        })
    };
    crate::llm::reasoning_history::attach_anthropic_continuation(&mut message, blocks);
    if let Some(reasoning) = reasoning.filter(|value| !value.is_empty()) {
        message["reasoning"] = serde_json::json!(reasoning);
    }
    message
}

/// Normalize tool call arguments before dispatch.
///
/// The VM walks the active policy's
/// `tool_annotations[name].arg_schema.arg_aliases` table and rewrites any
/// aliases present in the arguments object to their canonical keys. This
/// is purely driven by pipeline declarations — the VM has no hardcoded
/// tool-name branches. If a tool isn't annotated, no aliases are rewritten.
///
/// When `tools` (the registered tool schemas) is provided, schema-declared
/// tagged argument envelopes are flattened and string values are coerced onto
/// unambiguous schema expectations — `"True"` → `true` for a bool param, a
/// JSON-array string → list for a list param. This is the single chokepoint
/// every dispatched call passes through, so it covers the native and text
/// channels alike.
pub(crate) fn normalize_tool_args(
    name: &str,
    args: serde_json::Value,
    tools: Option<&crate::value::VmValue>,
) -> serde_json::Value {
    let schema = super::collect_tool_schemas(tools, None)
        .into_iter()
        .find(|schema| schema.name == name);
    let args = super::compat::unwrap_single_key_discriminator_envelope(args, schema.as_ref());
    let mut obj = match args {
        serde_json::Value::Object(obj) => obj,
        other => return other,
    };

    let annotations = crate::llm::agent_host_primitives::tool_catalog::annotations_for(tools, name);
    if let Some(annotations) = annotations.as_ref() {
        for (alias, canonical) in &annotations.arg_schema.arg_aliases {
            if obj.contains_key(canonical) {
                continue;
            }
            if let Some(value) = obj.remove(alias) {
                obj.insert(canonical.clone(), value);
            }
        }
    }
    super::compat::drop_unused_optional_args(
        &mut obj,
        schema.as_ref(),
        &crate::tool_annotations::path_inputs::parameters(annotations.as_ref()),
    );

    // Strip a leaked tool-call heredoc wrapper from any string argument that is
    // *entirely* a `<<TAG\n...\nTAG` heredoc. The model is taught the
    // `content: <<EOF\n...\nEOF` envelope, then sometimes delivers the value
    // through a channel that never ran the heredoc grammar — a native JSON
    // string `"<<EOF\n...\nEOF"`, or chat-template/DSML markup — so the opener
    // and closing sentinel leak verbatim into the written file (e.g. Zig:
    // `expected type expression, found '<<'`). This is the single chokepoint
    // every dispatched call passes through, so it covers native and text
    // channels alike; `unwrap_fully_wrapping_heredoc` is strict enough to leave
    // a value that merely contains `<<` (a shift operator, a real mid-file
    // `<<EOF`) byte-identical.
    for value in obj.values_mut() {
        strip_wrapping_heredoc_in_place(value);
    }

    // Numbers last, so a value sent as JSON text is treated like a plain one.
    let mut normalized =
        super::compat::coerce_args_to_schema(serde_json::Value::Object(obj), schema.as_ref());
    coerce_integer_like_tool_args(&mut normalized);
    normalized
}

/// Drop optional path arguments a model sent empty, against the annotations
/// in force at dispatch.
///
/// `normalize_tool_args` runs before the session's execution policy is
/// installed, so a path parameter declared only by that policy's tool
/// annotations is not yet known there, and its `""` reached path validation
/// and was refused. Strict tool schemas make a model fill every optional field,
/// so that refusal cost a turn on most calls to such a tool (harn#9816).
pub(crate) fn drop_unused_optional_path_args(
    name: &str,
    args: &mut serde_json::Value,
    tools: Option<&crate::value::VmValue>,
    annotations: Option<&crate::tool_annotations::ToolAnnotations>,
) {
    let serde_json::Value::Object(obj) = args else {
        return;
    };
    let schema = super::collect_tool_schemas(tools, None)
        .into_iter()
        .find(|schema| schema.name == name);
    super::compat::drop_unused_optional_args(
        obj,
        schema.as_ref(),
        &crate::tool_annotations::path_inputs::parameters(annotations),
    );
}

/// Drop omitted optional paths, spell home-relative paths out in full, then
/// refuse any malformed path left, against the tool's annotations as dispatch
/// resolves them (catalog, then the installed session policy).
pub(crate) fn prepare_path_args(
    name: &str,
    args: &mut serde_json::Value,
    tools: Option<&crate::value::VmValue>,
) -> Result<(), String> {
    use crate::tool_annotations::path_inputs;
    let annotations = crate::llm::agent_host_primitives::tool_catalog::annotations_for(tools, name);
    drop_unused_optional_path_args(name, args, tools, annotations.as_ref());
    path_inputs::expand_home(
        args,
        &path_inputs::parameters(annotations.as_ref()),
        crate::user_dirs::home_dir().as_deref(),
    );
    path_inputs::validate_arguments(args, annotations.as_ref())
}

/// Recursively unwrap a leaked, fully-wrapping `<<TAG\n...\nTAG` heredoc from
/// every string leaf of a tool-argument value. Recurses into nested
/// objects/arrays so a batched `ops: [{ new_body: "<<EOF\n...\nEOF" }]` (the
/// shape weak models emit through the native/markup channels) is healed the same
/// way a top-level `content` is. Non-string, non-container leaves are untouched.
fn strip_wrapping_heredoc_in_place(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if let Some(unwrapped) = crate::llm::tools::unwrap_fully_wrapping_heredoc(text) {
                *text = unwrapped;
            }
        }
        serde_json::Value::Array(items) => {
            for item in items.iter_mut() {
                strip_wrapping_heredoc_in_place(item);
            }
        }
        serde_json::Value::Object(map) => {
            for nested in map.values_mut() {
                strip_wrapping_heredoc_in_place(nested);
            }
        }
        _ => {}
    }
}
