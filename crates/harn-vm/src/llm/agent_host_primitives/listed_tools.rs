//! Which of the tools connected servers list an agent can use.
//!
//! A turn prepares one catalog for all its tools, so a single tool the catalog
//! refuses would end the turn. Such a tool is left out here, and named.

use std::collections::HashSet;

use harn_orchestration::agent_events::tool::{DenialGate, ToolDenial};

use crate::agent_sessions::{refused_tool, replace_refused_tools};
use crate::tool_registry::{tool_registry_catalog, PreparedToolCatalog};
use crate::value::{VmError, VmValue};

/// Longest reason passed on; it can quote what the server sent.
const MAX_REASON_CHARS: usize = 300;

/// A listed tool left out of the session, by its dispatch name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RefusedTool {
    pub(crate) server: String,
    pub(crate) name: String,
    pub(crate) reason: String,
}

fn text(tool: &serde_json::Value, field: &str) -> String {
    tool[field].as_str().unwrap_or_default().to_string()
}

fn prepare(tools: &[serde_json::Value]) -> Result<(), String> {
    let registry = serde_json::json!({"_type": "tool_registry", "tools": tools});
    let refusal = match tool_registry_catalog(&crate::schema::json_to_vm_value(&registry)) {
        Ok(catalog) => match PreparedToolCatalog::prepare(catalog) {
            Ok(_) => return Ok(()),
            Err(error) => error.to_string(),
        },
        Err(VmError::Runtime(message)) => message,
        Err(error) => error.to_string(),
    };
    Err(plain(
        refusal
            .trim_start_matches("invalid tool catalog: ")
            .trim_start_matches("tools[0]."),
    ))
}

/// One short line, whatever the server put into its text.
fn plain(reason: &str) -> String {
    let spaced = reason.chars().map(|character| {
        if character.is_control() || character.is_whitespace() {
            ' '
        } else {
            character
        }
    });
    spaced.take(MAX_REASON_CHARS).collect()
}

/// Split tagged tools into those one catalog can hold and those left out.
pub(super) fn admit(tools: Vec<serde_json::Value>) -> (Vec<serde_json::Value>, Vec<RefusedTool>) {
    if prepare(&tools).is_ok() {
        return (tools, Vec::new());
    }
    let (mut admitted, mut refused) = (Vec::new(), Vec::new());
    let mut names = HashSet::new();
    let mut refuse = |tool: &serde_json::Value, reason: String| {
        refused.push(RefusedTool {
            server: text(tool, "mcp_server"),
            name: text(tool, "name"),
            reason,
        });
    };
    for tool in tools {
        let name = text(&tool, "name");
        if names.contains(&name) {
            refuse(&tool, "another listed tool has the same name".into());
        } else if let Err(reason) = prepare(std::slice::from_ref(&tool)) {
            refuse(&tool, reason);
        } else {
            names.insert(name);
            admitted.push(tool);
        }
    }
    // Each fits alone. Together two can still claim the same command.
    if prepare(&admitted).is_err() {
        let mut together = Vec::new();
        for tool in std::mem::take(&mut admitted) {
            together.push(tool);
            if let Err(reason) = prepare(&together) {
                refuse(&together.pop().expect("the tool just added"), reason);
            }
        }
        admitted = together;
    }
    (admitted, refused)
}

/// Keep the tools the session can use. The person reads once per session which
/// were left out and why, and a call to one gets the same reason.
pub(super) async fn mount(
    ctx: &crate::vm::AsyncBuiltinCtx,
    session_id: &str,
    servers: &[String],
    tools: Vec<serde_json::Value>,
) -> Result<Vec<serde_json::Value>, VmError> {
    let (admitted, refused) = admit(tools);
    for server in servers {
        let names: Vec<String> = admitted
            .iter()
            .filter(|tool| tool["mcp_server"] == server.as_str())
            .map(|tool| text(tool, "name"))
            .collect();
        crate::tracing::emit_tool_mount(&names, "mcp", Some(server));
    }
    for tool in replace_refused_tools(session_id, servers, refused) {
        let prefix = format!("{}__", tool.server);
        let listed = tool.name.strip_prefix(&prefix).unwrap_or(&tool.name);
        let message = format!(
            "The tool {listed:?} of the server {:?} can't be used: {}. Its other tools aren't affected.",
            tool.server, tool.reason
        );
        let fields = serde_json::json!({
            "server": tool.server, "tool": listed, "reason": tool.reason
        });
        let mut vm = ctx.child_vm();
        vm.call_named_builtin(
            "log_warn",
            vec![
                VmValue::string(message),
                crate::schema::json_to_vm_value(&fields),
            ],
        )
        .await?;
        ctx.forward_output(&vm.take_output());
    }
    Ok(admitted)
}

/// The refusal for a call to a tool a connected server lists and this session
/// left out.
pub(super) fn denial(
    session_id: &str,
    tools: Option<&VmValue>,
    tool_name: &str,
) -> Option<ToolDenial> {
    if super::tool_catalog::entry_for(tools, tool_name).is_some() {
        return None;
    }
    let tool = refused_tool(session_id, tool_name)?;
    super::agent_runtime::session_mcp_client(session_id, &tool.server)?;
    Some(ToolDenial::terminal(
        DenialGate::ToolCeiling,
        None,
        format!("tool {tool_name:?} is not available: {}", tool.reason),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reason_is_one_short_line() {
        assert_eq!(super::plain("a\nb\u{1b}[0m\u{2028}c"), "a b [0m c");
        assert_eq!(super::plain(&"x".repeat(400)).len(), 300);
    }
}
