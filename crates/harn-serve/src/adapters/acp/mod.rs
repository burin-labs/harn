//! Agent Client Protocol (ACP) server implementation.
//!
//! Implements the ACP specification (<https://agentclientprotocol.com>) so that
//! harn can act as an agent runtime accessible from any host application
//! (IDEs, CLI tools, web apps, etc.).  Communication is JSON-RPC 2.0 over stdin/stdout, following the same
//! structural pattern as the existing `--bridge` mode.
//!
//! Module map: `transport` owns stdio/channel routing, `sessions` owns session
//! state and cancellation, `schema` owns capability and prompt normalization,
//! `auth` owns ACP credential normalization, and `bridge` owns outbound host
//! calls and update/log/progress emission.

pub mod agent_event_payloads;
mod auth;
mod bridge;
mod builtins;
mod checkpoint_tracking;
mod checkpoints;
mod child_egress;
mod client_capabilities;
mod commands;
mod confinement;
mod core;
mod delivery;
mod dispatch;
mod elicitation;
mod event_projection;
mod events;
mod execute;
mod hitl_response;
mod host_ownership;
mod host_responder;
mod inject;
mod integrations;
mod io;
mod live_clients;
mod modes;
mod module_progress;
mod plan_documents;
mod prepared_process;
mod prompt;
mod prompt_owner;
pub mod replay_inputs;
mod save_prompt;
mod schema;
mod session;
mod session_inputs;
mod session_options;
mod session_state;
mod session_watch;
mod sessions;
mod setup;
mod staged_writes;
mod task_admission;
#[cfg(test)]
mod tests;
mod transport;
mod types;
mod usage;
mod workspace_roots;

use auth::acp_auth_request_for_method;
pub fn is_supported_session_mode(mode_id: &str) -> bool {
    modes::is_known(mode_id)
}
use bridge::AcpBridge;
pub use bridge::{acp_plan_update, AcpOutput};
pub use confinement::{confine_acp_server_process, AcpServerConfinement};
pub use execute::PromptExecutionError as AcpPromptExecutionError;
pub use host_responder::{HostResponder, HostResponderBinder};
use live_clients::{
    apply_live_client_operation, is_live_client_method, write_live_client_operation,
};
#[cfg(test)]
use schema::configured_llm_route_for_capabilities;
use schema::{acp_agent_capabilities, normalize_acp_prompt, retarget_prompt_text};
pub use schema::{
    ACP_AGENT_NOTIFICATIONS, ACP_CLIENT_METHODS, ACP_SCHEMA_COMPATIBILITY,
    ACP_SESSION_UPDATE_VARIANTS, HARN_AGENT_EVENT_KINDS, HARN_AGENT_EVENT_METHOD,
    HARN_CONTENT_EXTENSION_FIELDS, HARN_PROMPT_RESULT_EXTENSION_FIELDS,
    HARN_PROVIDER_CATALOG_METHOD, HARN_SESSION_UPDATE_EXTENSIONS,
    HARN_STAGED_WRITES_PENDING_FIELDS, HARN_STAGED_WRITE_FIELDS,
    HARN_TOOL_LIFECYCLE_EXTENSION_FIELDS,
};
pub use sessions::{
    acp_persisted_session_item, resolve_acp_session_project_root, try_acp_persisted_session_item,
    AcpSessionProjectRootError,
};
use sessions::{
    cancel_session_command_handles, lookup_session_cancellation, preempt_session_interruption,
    prepare_session_request, resolve_acp_session_cwd, send_routed_error,
    session_project_root_for_cwd, ConcurrentSessionControl, ConcurrentSessionControls,
    PreparedSessionRequest, PromptCancellation, Session, SessionBudget, SessionCancellation,
    SessionInfo, SessionSpendRecorder,
};
pub use task_admission::{
    SessionTaskAdmission, TaskAdmissionError, TaskInjectionTarget, TaskPromptTarget,
    TASK_ADMISSION_STORAGE_UNAVAILABLE_RPC_CODE,
};
pub(crate) use transport::run_acp_channel_server_with_existing_handle;
pub use transport::{
    run_acp_channel_server, run_acp_channel_server_with_handle, run_acp_server,
    run_acp_websocket_server, AcpChannelHandle, AcpWebSocketServeOptions,
};
pub use types::{
    AcpContentBlock, AcpEmbeddedResource, AcpHarnMeta, AcpJsonRpcError, AcpJsonRpcErrorResponse,
    AcpJsonRpcId, AcpJsonRpcRequest, AcpJsonRpcResponse, AcpMeta, AcpPlanDocumentMutation,
    AcpPlanDocumentMutationParams, AcpPlanDocumentMutationResult, AcpPromptCorrelation,
    AcpPromptDelivery, AcpPromptErrorData, AcpPromptErrorSchema, AcpPromptFailureFacts,
    AcpRoutingAttempt, AcpSessionCancelToolCallParams, AcpSessionCloseResult,
    AcpSessionEnvironmentConfig, AcpSessionIdParams, AcpSessionInjectHostEventParams,
    AcpSessionLoadParams, AcpSessionLoadWithCheckpoint, AcpSessionNewParams,
    AcpSessionPromptParams, AcpSessionPromptReceipt, AcpSessionPromptResult,
    AcpSessionRestoreResult, ACP_METHOD_CANCEL_REQUEST, ACP_METHOD_INITIALIZE,
    ACP_METHOD_SESSION_CANCEL, ACP_METHOD_SESSION_CANCEL_TOOL_CALL, ACP_METHOD_SESSION_CLOSE,
    ACP_METHOD_SESSION_INJECT_HOST_EVENT, ACP_METHOD_SESSION_INPUTS, ACP_METHOD_SESSION_LOAD,
    ACP_METHOD_SESSION_NEW, ACP_METHOD_SESSION_PENDING_PROMPTS,
    ACP_METHOD_SESSION_PLAN_DOCUMENT_MUTATE, ACP_METHOD_SESSION_PROMPT, ACP_METHOD_SESSION_RESUME,
    ACP_PLAN_MUTATION_BUSY_CODE, ACP_PLAN_REVISION_CONFLICT_CODE,
    ACP_PLAN_REVISION_CONFLICT_SCHEMA, ACP_PROMPT_ERROR_DATA_SCHEMA, ACP_REQUEST_CANCELLED_CODE,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use async_trait::async_trait;
use futures::StreamExt;
use harn_vm::agent_events::{
    clear_session_sinks, flush_and_clear_session_sinks, flush_session_sinks, AgentEventSink,
};
use harn_vm::visible_text::VisibleTextState;
use serde::Deserialize;
use tokio::io::AsyncBufReadExt;
use tokio::sync::{mpsc, Notify};

use crate::{
    AdapterDescriptor, AuthMethodConfig, AuthPolicy, AuthRequest, AuthenticatedPrincipal,
    AuthorizationDecision, BudgetSpec,
};
use commands::{
    discover_commands, parse_slash_invocation, render_available_commands, DiscoveredCommand,
};
use events::AcpAgentEventSink;
use io::send_json_response;

const ACP_AUTH_REQUIRED_CODE: i64 = -32000;

/// Default loopback redirect for `mcp/authorize` when the client does not
/// supply one. TUI/headless clients capture this with a loopback listener
/// (matching `harn mcp login`); GUI clients pass their own URL scheme instead.
const MCP_DEFAULT_OAUTH_REDIRECT_URI: &str = "http://127.0.0.1:9783/oauth/callback";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct McpImportTokenParams {
    #[serde(alias = "resource")]
    url: String,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: Option<i64>,
    #[serde(default)]
    token_endpoint: Option<String>,
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
    #[serde(default, alias = "scopes")]
    scope: Option<String>,
}

/// Parse `state`, `code`, and the optional `iss` issuer out of a captured OAuth
/// redirect URL (e.g. `burin://oauth/callback?code=…&state=…&iss=…`). Returns
/// an error describing what the provider sent back when `code`/`state` are
/// absent (including a propagated `error`/`error_description` query).
fn parse_oauth_redirect_url(
    redirect_url: &str,
) -> Result<(String, String, Option<String>), String> {
    let parsed =
        url::Url::parse(redirect_url).map_err(|error| format!("invalid redirectUrl: {error}"))?;
    let query = |key: &str| {
        parsed
            .query_pairs()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.into_owned())
    };
    if let Some(error) = query("error") {
        let description = query("error_description")
            .map(|description| format!(": {description}"))
            .unwrap_or_default();
        return Err(format!("authorization failed: {error}{description}"));
    }
    let state = query("state").ok_or_else(|| "redirectUrl is missing state".to_string())?;
    let code = query("code").ok_or_else(|| "redirectUrl is missing code".to_string())?;
    Ok((state, code, query("iss")))
}

struct TimelineSubscription {
    session_id: Option<String>,
    handle: tokio::task::JoinHandle<()>,
}

fn string_param(params: &serde_json::Value, camel: &str, snake: &str) -> Option<String> {
    params
        .get(camel)
        .or_else(|| params.get(snake))
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn session_id_param(params: &serde_json::Value) -> Option<String> {
    string_param(params, "sessionId", "session_id")
}

#[cfg(feature = "hostlib")]
fn staged_fs_paths_param(params: &serde_json::Value) -> Vec<String> {
    params
        .get("paths")
        .and_then(serde_json::Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_session_timeline_query(
    params: &serde_json::Value,
) -> Result<harn_vm::session_timeline::SessionTimelineQuery, String> {
    let source = params.get("query").unwrap_or(params);
    let mut query: harn_vm::session_timeline::SessionTimelineQuery =
        serde_json::from_value(source.clone())
            .map_err(|error| format!("invalid session timeline query: {error}"))?;
    if query.session_id.is_none() {
        query.session_id = session_id_param(params);
    }
    if query.run_id.is_none() {
        query.run_id = string_param(params, "runId", "run_id");
    }
    if query.run_path.is_none() {
        query.run_path = string_param(params, "runPath", "run_path");
    }
    if query.project_id.is_none() {
        query.project_id = string_param(params, "projectId", "project_id");
    }
    Ok(query)
}

fn parse_session_recap_query(
    params: &serde_json::Value,
) -> Result<harn_vm::session_recap::SessionRecapQuery, String> {
    let source = params.get("query").unwrap_or(params);
    let mut query: harn_vm::session_recap::SessionRecapQuery =
        serde_json::from_value(source.clone())
            .map_err(|error| format!("invalid session recap query: {error}"))?;
    if query.session_id.is_empty() {
        query.session_id = session_id_param(params).unwrap_or_default();
    }
    if query.run_id.is_none() {
        query.run_id = string_param(params, "runId", "run_id");
    }
    if query.turn_id.is_none() {
        query.turn_id = string_param(params, "turnId", "turn_id");
    }
    Ok(query)
}

fn harn_meta(params: &serde_json::Value) -> Option<&serde_json::Map<String, serde_json::Value>> {
    params
        .get("_harn")
        .and_then(serde_json::Value::as_object)
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|meta| meta.get("harn"))
                .and_then(serde_json::Value::as_object)
        })
}

fn string_meta_field(
    meta: &serde_json::Map<String, serde_json::Value>,
    camel: &str,
    snake: &str,
) -> Option<String> {
    meta.get(camel)
        .or_else(|| meta.get(snake))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
}

fn control_actor_from_params(params: &serde_json::Value) -> serde_json::Value {
    let Some(meta) = harn_meta(params) else {
        return serde_json::json!({
            "clientId": "legacy-acp-client",
            "role": "host_owner",
            "source": "acp",
        });
    };
    if let Some(actor) = meta.get("actor").and_then(serde_json::Value::as_object) {
        let mut actor = actor.clone();
        actor
            .entry("source".to_string())
            .or_insert_with(|| serde_json::json!("acp"));
        actor
            .entry("role".to_string())
            .or_insert_with(|| serde_json::json!("host_owner"));
        actor
            .entry("clientId".to_string())
            .or_insert_with(|| serde_json::json!("legacy-acp-client"));
        return serde_json::Value::Object(actor);
    }

    let mut actor = serde_json::Map::new();
    actor.insert(
        "clientId".to_string(),
        serde_json::json!(string_meta_field(meta, "clientId", "client_id")
            .unwrap_or_else(|| "legacy-acp-client".to_string())),
    );
    if let Some(connection_id) = string_meta_field(meta, "connectionId", "connection_id") {
        actor.insert("connectionId".to_string(), serde_json::json!(connection_id));
    }
    if let Some(display_name) = string_meta_field(meta, "displayName", "display_name") {
        actor.insert("displayName".to_string(), serde_json::json!(display_name));
    }
    actor.insert(
        "role".to_string(),
        serde_json::json!(
            string_meta_field(meta, "role", "role").unwrap_or_else(|| "host_owner".to_string())
        ),
    );
    actor.insert(
        "source".to_string(),
        serde_json::json!(
            string_meta_field(meta, "source", "source").unwrap_or_else(|| { "acp".to_string() })
        ),
    );
    serde_json::Value::Object(actor)
}

fn control_id() -> String {
    format!("ctrl_{}", uuid::Uuid::now_v7().simple())
}

fn now_rfc3339() -> String {
    // No `Clock` reaches the ACP session handlers; see
    // `harn_clock::system_now_rfc3339`.
    harn_clock::system_now_rfc3339()
}

fn session_list_filter<'a>(
    params: &'a serde_json::Value,
    camel: &str,
    snake: &str,
) -> Option<&'a serde_json::Value> {
    params
        .get(camel)
        .or_else(|| params.get(snake))
        .or_else(|| {
            params
                .get("filter")
                .and_then(|filter| filter.get(camel).or_else(|| filter.get(snake)))
        })
        .or_else(|| {
            params
                .get("_meta")
                .and_then(|meta| meta.get("harn"))
                .and_then(|harn| harn.get(camel).or_else(|| harn.get(snake)))
        })
}

fn session_workspace_anchor_filter(params: &serde_json::Value) -> Option<&serde_json::Value> {
    session_list_filter(params, "workspaceAnchor", "workspace_anchor")
}

fn session_cwd_filter(params: &serde_json::Value) -> Option<&str> {
    session_list_filter(params, "cwd", "cwd").and_then(serde_json::Value::as_str)
}

fn session_live_state_filter(params: &serde_json::Value) -> Option<Vec<String>> {
    let value = session_list_filter(params, "liveState", "live_state")
        .or_else(|| session_list_filter(params, "state", "state"))?;
    if let Some(raw) = value.as_str() {
        return Some(vec![raw.to_string()]);
    }
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    })
}

fn workspace_anchor_filter_matches(
    anchor: Option<&harn_vm::workspace_anchor::WorkspaceAnchor>,
    filter: Option<&serde_json::Value>,
) -> bool {
    let Some(filter) = filter else {
        return true;
    };
    let Some(anchor) = anchor else {
        return false;
    };
    if let Some(raw) = filter.as_str() {
        return harn_vm::workspace_anchor::WorkspaceAnchor::canonicalize_path(
            std::path::Path::new(raw),
        )
        .is_ok_and(|expected| expected == anchor.primary);
    }
    if let Some(primary) = filter.get("primary").and_then(serde_json::Value::as_str) {
        return harn_vm::workspace_anchor::WorkspaceAnchor::canonicalize_path(
            std::path::Path::new(primary),
        )
        .is_ok_and(|expected| expected == anchor.primary);
    }
    harn_vm::workspace_anchor::WorkspaceAnchor::from_json(filter).is_ok_and(|expected| {
        expected.primary == anchor.primary && expected.additional_roots == anchor.additional_roots
    })
}

fn mount_mode_param(
    params: &serde_json::Value,
) -> Result<Option<harn_vm::workspace_anchor::MountMode>, String> {
    let Some(raw) = params
        .get("mountMode")
        .or_else(|| params.get("mount_mode"))
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(None);
    };
    let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
    harn_vm::workspace_anchor::MountMode::parse(&normalized).map(Some)
}

fn live_state_filter_matches(live_state: &str, filter: Option<&[String]>) -> bool {
    filter.is_none_or(|states| states.iter().any(|state| state == live_state))
}

fn nonnegative_usize_param(
    params: &serde_json::Value,
    names: &[&str],
    label: &str,
) -> Result<Option<usize>, String> {
    for name in names {
        let Some(value) = params.get(*name) else {
            continue;
        };
        return match value.as_i64() {
            Some(value) if value >= 0 => Ok(Some(value as usize)),
            _ => Err(format!("Invalid {label}: must be >= 0")),
        };
    }
    Ok(None)
}

fn budget_config_value(spec: &BudgetSpec) -> String {
    let mut value = serde_json::Map::new();
    if let Some(mode) = spec.llm_admission {
        value.insert("llm_admission".to_string(), serde_json::json!(mode));
    }
    if let Some(cost) = spec.llm_cost_usd {
        value.insert("llm_cost_usd".to_string(), serde_json::json!(cost));
    }
    if let Some(tokens) = spec.llm_tokens {
        value.insert("llm_tokens".to_string(), serde_json::json!(tokens));
    }
    if let Some(calls) = spec.mcp_calls {
        value.insert("mcp_calls".to_string(), serde_json::json!(calls));
    }
    if let Some(queries) = spec.pg_queries {
        value.insert("pg_queries".to_string(), serde_json::json!(queries));
    }
    serde_json::to_string(&serde_json::Value::Object(value)).unwrap_or_else(|_| "{}".to_string())
}

fn normalize_budget_spec(mut spec: BudgetSpec) -> Option<BudgetSpec> {
    if spec.llm_admission.is_none() {
        spec.llm_cost_usd = spec
            .llm_cost_usd
            .and_then(|value| value.is_finite().then_some(value.max(0.0)));
    }
    (!spec.is_empty()).then_some(spec)
}

fn budget_field<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    names: &[&str],
) -> Option<&'a serde_json::Value> {
    names.iter().find_map(|name| object.get(*name))
}

fn parse_budget_cost_field(
    object: &serde_json::Map<String, serde_json::Value>,
    names: &[&str],
    label: &str,
) -> Result<Option<f64>, String> {
    let Some(value) = budget_field(object, names) else {
        return Ok(None);
    };
    let Some(number) = value.as_f64() else {
        return Err(format!(
            "invalid_budget: {label} must be a non-negative number"
        ));
    };
    if !number.is_finite() || number < 0.0 {
        return Err(format!(
            "invalid_budget: {label} must be a non-negative finite number"
        ));
    }
    Ok(Some(number))
}

fn parse_budget_count_field(
    object: &serde_json::Map<String, serde_json::Value>,
    names: &[&str],
    label: &str,
) -> Result<Option<u64>, String> {
    let Some(value) = budget_field(object, names) else {
        return Ok(None);
    };
    value
        .as_u64()
        .map(Some)
        .ok_or_else(|| format!("invalid_budget: {label} must be a non-negative integer"))
}

fn parse_budget_config_value(raw: &str) -> Result<SessionBudget, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == modes::BUDGET_INHERIT_VALUE {
        return Ok(SessionBudget::Inherit);
    }
    if matches!(trimmed, modes::BUDGET_OFF_VALUE | "none" | "unlimited") {
        return Ok(SessionBudget::Unlimited);
    }
    let value: serde_json::Value = serde_json::from_str(trimmed).map_err(|error| {
        format!(
            "invalid_budget: expected @inherit, off, or JSON object with llm_cost_usd/llm_tokens fields: {error}"
        )
    })?;
    if value.is_null() {
        return Ok(SessionBudget::Inherit);
    }
    let Some(object) = value.as_object() else {
        return Err(
            "invalid_budget: expected a JSON object with llm_cost_usd, llm_tokens, mcp_calls, or pg_queries".to_string(),
        );
    };
    let spec = BudgetSpec {
        llm_admission: budget_field(object, &["llm_admission", "llmAdmission"])
            .map(|value| {
                serde_json::from_value(value.clone())
                    .map_err(|_| "invalid_budget: llm_admission must be conservative".to_string())
            })
            .transpose()?,
        llm_cost_usd: parse_budget_cost_field(
            object,
            &["llm_cost_usd", "llmCostUsd"],
            "llm_cost_usd",
        )?,
        llm_tokens: parse_budget_count_field(object, &["llm_tokens", "llmTokens"], "llm_tokens")?,
        mcp_calls: parse_budget_count_field(object, &["mcp_calls", "mcpCalls"], "mcp_calls")?,
        pg_queries: parse_budget_count_field(object, &["pg_queries", "pgQueries"], "pg_queries")?,
    };
    if spec.is_empty() {
        return Err("invalid_budget: budget object must include at least one limit".to_string());
    }
    spec.conservative_ceiling()
        .map_err(|error| format!("invalid_budget: {error}"))?;
    Ok(SessionBudget::Custom(spec))
}

fn append_profile_json_line(
    path: &std::path::Path,
    session_id: &str,
    turn: u64,
    rollup: &harn_vm::profile::RunProfile,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "failed to create profile directory {}: {error}",
                    parent.display()
                )
            })?;
        }
    }
    let line = serde_json::to_string(&serde_json::json!({
        "turn": turn,
        "session_id": session_id,
        "rollup": rollup,
    }))
    .map_err(|error| format!("failed to serialize profile: {error}"))?;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("failed to open {}: {error}", path.display()))?;
    writeln!(file, "{line}")
        .map_err(|error| format!("failed to append {}: {error}", path.display()))
}

/// The actual engine future, polled on the ACP server's local executor.
pub type AcpPromptExecution<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<String, AcpPromptExecutionError>> + 'a>,
>;

/// Product facts for binding an engine turn to its prepared authority.
pub struct AcpPromptExecutionContext<'a> {
    pub session_id: &'a str,
    pub cwd: &'a Path,
    pub project_root: &'a Path,
    /// Harn's resolved mode and confinement policy, without a host re-derivation.
    pub capability_policy: Option<&'a harn_vm::orchestration::CapabilityPolicy>,
    /// The resolved budget installed for this turn, including live session
    /// updates. Hosts must not reconstruct it from startup configuration.
    pub budget: &'a BudgetSpec,
    /// The existing prompt bridge, including its cancellation-aware host calls.
    pub host_bridge: &'a harn_vm::bridge::HostBridge,
    cancelled: &'a std::sync::atomic::AtomicBool,
}

impl AcpPromptExecutionContext<'_> {
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

#[async_trait(?Send)]
pub trait AcpRuntimeConfigurator: Send + Sync {
    /// Override recording for one session without changing process environment.
    fn flight_recorder(
        &self,
        _session_id: &str,
    ) -> Option<harn_vm::flight_recorder::FlightRecorderOptions> {
        None
    }
    /// Bind authority and credentials around the actual VM execution, including
    /// host capabilities and model calls. UI enqueue scopes cannot reach this
    /// executor. Refusing here leaves the execution future unpolled.
    async fn run_prompt(
        &self,
        _context: AcpPromptExecutionContext<'_>,
        execution: AcpPromptExecution<'_>,
    ) -> Result<String, AcpPromptExecutionError> {
        execution.await
    }

    async fn configure(
        &self,
        _vm: &mut harn_vm::Vm,
        _source_path: Option<&std::path::Path>,
    ) -> Result<(), String> {
        Ok(())
    }

    /// Customize the per-execution harness after the VM baseline is restored.
    ///
    /// This is the host-owned seam for process-local capabilities such as an
    /// in-memory secret provider. The harness is never serialized into ACP
    /// state, and the default preserves the standard real-runtime behavior.
    fn configure_harness(&self, harness: harn_vm::Harness) -> harn_vm::Harness {
        harness
    }

    /// Host-verified provider endpoints that travel with this server's
    /// runtime configuration rather than its serializable provider catalog.
    fn runtime_provider_endpoint_overrides(
        &self,
    ) -> harn_vm::llm_config::RuntimeProviderEndpointOverrides {
        Default::default()
    }

    /// Start warming host-owned caches for a session that just opened over
    /// `project_root`, so its first prompt does not pay for them.
    ///
    /// Called once per admitted session, before any prompt, and only when
    /// process confinement covers `project_root`. It must return without
    /// waiting on the warm and must not change capability or sandbox policy.
    fn warm_session_workspace(&self, _project_root: &std::path::Path) {}

    /// A session that [`Self::warm_session_workspace`] was called for has
    /// closed. Called once per such session, so a host can release what it
    /// keeps for `project_root` once no open session needs it.
    fn release_session_workspace(&self, _project_root: &std::path::Path) {}
}

#[derive(Clone, Default)]
pub struct NoopAcpRuntimeConfigurator;

#[async_trait(?Send)]
impl AcpRuntimeConfigurator for NoopAcpRuntimeConfigurator {}

#[derive(Clone)]
struct EndpointOverrideRuntimeConfigurator {
    inner: Arc<dyn AcpRuntimeConfigurator>,
    endpoints: harn_vm::llm_config::RuntimeProviderEndpointOverrides,
}

#[async_trait(?Send)]
impl AcpRuntimeConfigurator for EndpointOverrideRuntimeConfigurator {
    fn flight_recorder(
        &self,
        session_id: &str,
    ) -> Option<harn_vm::flight_recorder::FlightRecorderOptions> {
        self.inner.flight_recorder(session_id)
    }
    async fn run_prompt(
        &self,
        context: AcpPromptExecutionContext<'_>,
        execution: AcpPromptExecution<'_>,
    ) -> Result<String, AcpPromptExecutionError> {
        self.inner.run_prompt(context, execution).await
    }

    async fn configure(
        &self,
        vm: &mut harn_vm::Vm,
        source_path: Option<&std::path::Path>,
    ) -> Result<(), String> {
        self.inner.configure(vm, source_path).await
    }

    fn configure_harness(&self, harness: harn_vm::Harness) -> harn_vm::Harness {
        self.inner.configure_harness(harness)
    }

    fn runtime_provider_endpoint_overrides(
        &self,
    ) -> harn_vm::llm_config::RuntimeProviderEndpointOverrides {
        self.endpoints.clone()
    }

    fn warm_session_workspace(&self, project_root: &std::path::Path) {
        self.inner.warm_session_workspace(project_root);
    }

    fn release_session_workspace(&self, project_root: &std::path::Path) {
        self.inner.release_session_workspace(project_root);
    }
}

#[derive(Clone, Default)]
pub struct AcpProfileConfig {
    pub text: bool,
    pub json_path: Option<PathBuf>,
}

impl AcpProfileConfig {
    pub fn is_enabled(&self) -> bool {
        self.text || self.json_path.is_some()
    }
}

/// Build with [`AcpServerConfig::new`] and the `with_*` methods; new launch
/// inputs are added as fields without breaking embedders.
#[derive(Clone)]
#[non_exhaustive]
pub struct AcpServerConfig {
    /// Trusted host inputs captured before engine startup, never ACP JSON.
    pub launcher_environment: harn_vm::security::LauncherEnvironment,
    /// The operator's launch-time choice of environment policy for a client
    /// whose `session/new` names none. `None` keeps such a request refused.
    pub launcher_session_environment: Option<harn_vm::security::EnvironmentPolicyKind>,
    /// Trusted launch authority, independent of client environment grants.
    pub host_inference_boundary: Option<harn_vm::llm::api::InferenceBoundary>,
    /// Trusted machine/user billing authority, retained across transport threads.
    pub machine_spend_quota: Option<harn_vm::llm::MachineSpendQuota>,
    pub pipeline: Option<String>,
    pub auth_policy: AuthPolicy,
    pub authenticated_principal: Option<AuthenticatedPrincipal>,
    pub runtime_configurator: Arc<dyn AcpRuntimeConfigurator>,
    /// Trusted host admission policy; RPC metadata cannot enable or disable it.
    pub task_admission: Option<Arc<dyn SessionTaskAdmission>>,
    /// Binds a per-session answerer for `host/capabilities` and `host/call`
    /// instead of asking the connected client. `None` sends them to the client.
    pub host_responder: Option<Arc<dyn HostResponderBinder>>,
    pub llm_config_overrides: Option<harn_vm::llm_config::ProvidersConfig>,
    pub llm_capability_overrides: Option<harn_vm::llm::capabilities::CapabilitiesFile>,
    pub profile: AcpProfileConfig,
    pub flight_recorder: harn_vm::flight_recorder::FlightRecorderOptions,
    pub budget: Option<BudgetSpec>,
    pub sandbox: AcpSandboxConfig,
}

/// Process policy the ACP embedder contributes to each sandboxed turn.
///
/// `read_only_roots` widens Harn file reads for host-owned assets such as
/// bundled pipelines. `process` is process-only and affects the OS child
/// process sandbox without granting Harn file builtins access to those paths.
#[derive(Clone, Debug, Default)]
pub struct AcpSandboxConfig {
    pub read_only_roots: Vec<String>,
    pub process: harn_vm::orchestration::ProcessSandboxPolicy,
    /// An embedder's explicit confinement choice, overriding what the
    /// configured roots would otherwise imply.
    ///
    /// Without this an embedder could only ever ARM confinement, never decline
    /// it: `policy_for_mode` inferred `Worktree` from the presence of process
    /// config, so a host that wanted a deliberately unconfined run had no way
    /// to say so and would silently get a confined one. `None` keeps the
    /// historical inference exactly as it was.
    pub requested_profile: Option<harn_vm::orchestration::SandboxProfile>,
    /// Hosts a confined child may reach. `Some` runs one deny-by-default proxy
    /// for this server and limits each child with network authority to it, so
    /// an empty list means no destination at all. `None` leaves child network
    /// to the mode policy, and the list has no effect without process
    /// confinement, since nothing would hold a child to the proxy. Sessions
    /// share the proxy and its approvals, so a server using this holds one user
    /// and one trust domain.
    pub child_network_allow: Option<Vec<String>>,
}

impl AcpServerConfig {
    pub fn new(pipeline: Option<String>) -> Self {
        Self {
            launcher_environment: harn_vm::security::LauncherEnvironment::capture(),
            launcher_session_environment: None,
            host_inference_boundary: None,
            machine_spend_quota: harn_vm::llm::MachineSpendQuota::current(),
            pipeline,
            auth_policy: AuthPolicy::allow_all(),
            authenticated_principal: None,
            runtime_configurator: Arc::new(NoopAcpRuntimeConfigurator),
            task_admission: None,
            host_responder: None,
            llm_config_overrides: None,
            llm_capability_overrides: None,
            profile: AcpProfileConfig::default(),
            flight_recorder: harn_vm::flight_recorder::FlightRecorderOptions::from_environment(),
            budget: None,
            sandbox: AcpSandboxConfig::default(),
        }
    }

    pub fn for_pipeline(path: impl Into<String>) -> Self {
        Self::new(Some(path.into()))
    }

    /// Supply one host-resolved launch context without process-global mutation.
    pub fn with_launcher_environment(
        mut self,
        environment: harn_vm::security::LauncherEnvironment,
    ) -> Self {
        self.launcher_environment = environment;
        self
    }

    /// State, at launch, the environment policy for clients that send none.
    ///
    /// A client that never heard of `environmentPolicy` (any standard ACP
    /// editor) can then open a session, and what its children may read is
    /// still a decision someone wrote down: the operator, on this server's
    /// command line. A policy the client does send always wins.
    pub fn with_launcher_session_environment(
        mut self,
        kind: harn_vm::security::EnvironmentPolicyKind,
    ) -> Self {
        self.launcher_session_environment = Some(kind);
        self
    }

    pub fn with_runtime_configurator(
        mut self,
        runtime_configurator: Arc<dyn AcpRuntimeConfigurator>,
    ) -> Self {
        let endpoints = self
            .runtime_configurator
            .runtime_provider_endpoint_overrides();
        self.runtime_configurator = if endpoints.is_empty() {
            runtime_configurator
        } else {
            Arc::new(EndpointOverrideRuntimeConfigurator {
                inner: runtime_configurator,
                endpoints,
            })
        };
        self
    }

    /// Serve each session's host requests from a responder `binder` binds to
    /// that session's root, so a client that is not a host (a standard ACP
    /// editor) can still run a turn.
    pub fn with_host_responder(mut self, binder: Arc<dyn HostResponderBinder>) -> Self {
        self.host_responder = Some(binder);
        self
    }

    pub fn with_auth_policy(mut self, auth_policy: AuthPolicy) -> Self {
        self.auth_policy = auth_policy;
        self
    }

    pub fn with_authenticated_principal(mut self, principal: AuthenticatedPrincipal) -> Self {
        self.authenticated_principal = Some(principal);
        self
    }

    pub fn with_llm_overrides(
        mut self,
        llm_config: Option<harn_vm::llm_config::ProvidersConfig>,
        llm_capabilities: Option<harn_vm::llm::capabilities::CapabilitiesFile>,
    ) -> Self {
        self.llm_config_overrides = llm_config;
        self.llm_capability_overrides = llm_capabilities;
        self
    }

    /// Route one provider through a host-verified endpoint for this ACP
    /// server. The endpoint is scoped to requests and never enters the TOML
    /// catalog or provider-catalog projection.
    pub fn with_runtime_provider_endpoint(
        mut self,
        provider: impl Into<String>,
        base_url: impl Into<String>,
    ) -> Result<Self, String> {
        let mut endpoints = self
            .runtime_configurator
            .runtime_provider_endpoint_overrides();
        endpoints.insert(provider, base_url)?;
        self.runtime_configurator = Arc::new(EndpointOverrideRuntimeConfigurator {
            inner: self.runtime_configurator,
            endpoints,
        });
        Ok(self)
    }

    pub fn with_profile(mut self, profile: AcpProfileConfig) -> Self {
        self.profile = profile;
        self
    }

    pub fn with_flight_recorder(
        mut self,
        options: harn_vm::flight_recorder::FlightRecorderOptions,
    ) -> Self {
        self.flight_recorder = options;
        self
    }

    pub fn with_budget(mut self, budget: BudgetSpec) -> Self {
        self.budget = normalize_budget_spec(budget);
        self
    }

    /// Share one durable allowance with CLI and other embedded sessions.
    /// Client RPC metadata cannot replace this host-owned authority.
    pub fn with_machine_spend_quota(mut self, quota: harn_vm::llm::MachineSpendQuota) -> Self {
        self.machine_spend_quota = Some(quota);
        self
    }

    pub fn with_llm_cost_budget(mut self, max_cost_usd: f64) -> Self {
        let mut budget = self.budget.unwrap_or_default();
        budget.llm_cost_usd = Some(max_cost_usd);
        self.budget = normalize_budget_spec(budget);
        self
    }

    pub fn with_llm_token_budget(mut self, max_tokens: u64) -> Self {
        let mut budget = self.budget.unwrap_or_default();
        budget.llm_tokens = Some(max_tokens);
        self.budget = normalize_budget_spec(budget);
        self
    }

    pub fn with_sandbox(mut self, sandbox: AcpSandboxConfig) -> Self {
        self.sandbox = sandbox.canonicalized();
        self
    }
}

impl AcpSandboxConfig {
    /// Whether the embedder contributed any sandbox policy.
    ///
    /// Read-only roots are Harn file-read authority even when the embedder did
    /// not request OS process confinement. Keep that distinction explicit via
    /// [`Self::has_process_confinement`]: callers deciding whether to retain a
    /// per-turn policy use this method, while callers arming an OS or network
    /// sandbox use the narrower predicate.
    pub fn is_configured(&self) -> bool {
        !self.read_only_roots.is_empty()
            || self.has_process_confinement()
            || self.requested_profile.is_some()
    }

    /// Whether the embedder opted into process-level OS confinement.
    pub fn has_process_confinement(&self) -> bool {
        self.process.presets.is_some()
            || !self.process.read_roots.is_empty()
            || !self.process.write_roots.is_empty()
            || self.process.allow_tcp_loopback
            || !self.process.unix_socket_roots.is_empty()
            || self.process.ssh_agent_socket.is_some()
            || self.process.allow_child_workspace_write
            || self.denies_paths()
    }

    /// Whether the embedder denied a path. A denial holds only for a confined
    /// turn, so it asks for confinement by itself.
    pub(super) fn denies_paths(&self) -> bool {
        !self.process.read_deny_roots.is_empty()
            || !self.process.read_deny_patterns.is_empty()
            || !self.process.closed_folders.is_empty()
    }

    pub fn with_read_only_roots(roots: Vec<String>) -> Self {
        Self {
            read_only_roots: canonicalize_sandbox_roots(roots),
            process: harn_vm::orchestration::ProcessSandboxPolicy::default(),
            requested_profile: None,
            child_network_allow: None,
        }
    }

    pub fn with_process(process: harn_vm::orchestration::ProcessSandboxPolicy) -> Self {
        Self {
            read_only_roots: Vec::new(),
            process,
            requested_profile: None,
            child_network_allow: None,
        }
    }

    fn canonicalized(mut self) -> Self {
        self.read_only_roots = canonicalize_sandbox_roots(self.read_only_roots);
        self.process.read_roots = canonicalize_sandbox_roots(self.process.read_roots);
        self.process.write_roots = canonicalize_sandbox_roots(self.process.write_roots);
        self
    }
}

/// Canonicalize embedder-supplied sandbox roots, dropping blank entries.
/// Falls back to the trimmed input when canonicalization fails so a root
/// that does not exist on disk yet is still carried verbatim.
fn canonicalize_sandbox_roots(roots: Vec<String>) -> Vec<String> {
    roots
        .into_iter()
        .filter_map(|root| {
            let trimmed = root.trim();
            if trimmed.is_empty() {
                return None;
            }
            let canonical = std::fs::canonicalize(trimmed)
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|_| trimmed.to_string());
            Some(canonical)
        })
        .collect()
}

/// Cached compiled pipeline. The ACP server re-uses the same pipeline file
/// across every `session/prompt`; recompiling on each turn was the dominant
/// per-turn overhead inside the VM (~80ms on auto.harn) before this cache.
/// The bytecode-cache key admits the complete imported source graph; path,
/// mtime, and pipeline selection keep their existing invalidation behavior.
struct CompileCacheEntry {
    path: PathBuf,
    mtime: SystemTime,
    target_pipeline: Option<String>,
    source_key: harn_vm::bytecode_cache::CacheKey,
    chunk: harn_vm::Chunk,
}

/// Cached VM baseline for a file-backed ACP pipeline. This is intentionally
/// separate from bytecode caching: source can compile from cache while VM
/// setup is invalidated by cwd, project-root discovery, target pipeline, or
/// ACP mode changes.
struct VmBaselineCacheEntry {
    path: PathBuf,
    mtime: SystemTime,
    target_pipeline: Option<String>,
    source_key: harn_vm::bytecode_cache::CacheKey,
    cwd: PathBuf,
    project_root: Option<PathBuf>,
    store_scope: harn_vm::SessionStoreScope,
    mode_id: String,
    baseline: harn_vm::VmBaseline,
}

/// ACP server that reads JSON-RPC requests from a transport and writes
/// responses / notifications back to that same transport.
pub struct AcpServer {
    replay_inputs: Option<Arc<replay_inputs::InputRecorder>>,
    client_capabilities: Arc<std::sync::RwLock<client_capabilities::ClientCapabilities>>,
    launcher_environment: harn_vm::security::LauncherEnvironment,
    launcher_session_environment: Option<harn_vm::security::EnvironmentPolicyKind>,
    host_responder: Option<Arc<dyn HostResponderBinder>>,
    host_inference_boundary: Option<harn_vm::llm::api::InferenceBoundary>,
    machine_spend_quota: Option<harn_vm::llm::MachineSpendQuota>,
    descriptor: AdapterDescriptor,
    /// Optional pipeline file to execute on each `session/prompt`.
    pipeline: Option<String>,
    /// Shared harn-serve auth policy for adapter entrypoints.
    auth_policy: AuthPolicy,
    /// Principal authenticated through ACP's connection-level `authenticate` method.
    authenticated_principal: Option<AuthenticatedPrincipal>,
    /// CLI/project hook used to install package-provided runtime extensions.
    runtime_configurator: Arc<dyn AcpRuntimeConfigurator>,
    /// Active sessions keyed by session ID.
    sessions: HashMap<String, Session>,
    /// Typed controls shared with the transport router so they can preempt an
    /// in-flight `session/prompt` without creating a second session owner.
    concurrent_controls: ConcurrentSessionControls,
    /// Live timeline subscriptions created by Harn-specific ACP extension
    /// methods. Each task fans event-log appends into notifications.
    timeline_subscriptions: HashMap<String, TimelineSubscription>,
    outbound: Arc<harn_vm::bridge::OutboundRequests>,
    elicitations: Arc<elicitation::UrlElicitations>,
    /// Cancel flags are shared with the transport reader so
    /// `session/cancel` can interrupt a blocked `session/prompt` turn.
    session_cancellations: Arc<std::sync::Mutex<HashMap<String, SessionCancellation>>>,
    /// Transport output sink.
    output: AcpOutput,
    /// Compiled-pipeline cache. One slot — the ACP server runs a single
    /// pipeline file for its lifetime, so we only ever cache one chunk.
    compile_cache: Option<CompileCacheEntry>,
    /// Prepared VM baseline cache for the same file-backed pipeline.
    vm_baseline_cache: Option<VmBaselineCacheEntry>,
    /// Per-turn profile emission settings.
    profile: AcpProfileConfig,
    flight_recorder: harn_vm::flight_recorder::FlightRecorderOptions,
    /// Provider/catalog overlays installed by the embedder for this server.
    llm_config_overrides: Option<harn_vm::llm_config::ProvidersConfig>,
    /// Host-verified endpoint sidecar paired with the catalog overlay.
    runtime_provider_endpoint_overrides: harn_vm::llm_config::RuntimeProviderEndpointOverrides,
    llm_capability_overrides: Option<harn_vm::llm::capabilities::CapabilitiesFile>,
    /// Server-level budget inherited by sessions unless they override it.
    default_budget: Option<BudgetSpec>,
    sandbox: AcpSandboxConfig,
    child_egress: child_egress::ChildEgress,
    /// Active bulk-OAuth driver from the most recent `mcp/authorize_batch`
    /// (harn#3357). Held across requests so a follow-up `mcp/oauth_callback`
    /// whose `state` belongs to a batch flow routes through the driver
    /// (streaming `Exchanging`/`Connected` status notifications) instead of the
    /// single-URL completion path. `None` until the first batch is begun;
    /// replaced wholesale by each new batch.
    active_bulk_auth: std::sync::Mutex<Option<Arc<harn_vm::mcp_bulk_auth::McpBulkAuth>>>,
    /// Sessions this server has opened. Shared with the session-change
    /// notifier so it forwards only what this client actually has.
    known_sessions: session_watch::KnownSessions,
    /// Keeps this server subscribed to committed session-metadata changes for
    /// as long as it is alive; dropping it unregisters the notifier.
    _session_change_subscription: harn_vm::SessionChangeSubscription,
}

impl Drop for AcpServer {
    fn drop(&mut self) {
        transport::cancel_transport_sessions(&self.session_cancellations);
        for (_, subscription) in self.timeline_subscriptions.drain() {
            subscription.handle.abort();
        }
    }
}
