#![recursion_limit = "256"]
#![allow(clippy::result_large_err, clippy::cloned_ref_to_slice_refs)]
// Tests may spawn raw: they own their threads and run no branch.
#![cfg_attr(test, allow(clippy::disallowed_methods))]
//! # harn-vm
//!
//! The Harn compiler, virtual machine, standard library, provider/LLM layer,
//! orchestration runtime, and host bridge.
//!
//! ## Stability
//!
//! This crate is consumed both by the in-tree surfaces (`harn-cli`,
//! `harn-serve`, the LSP and DAP) and by external embedders. The intended
//! embedding entry points are `Vm`, `Harness`, `compile_source`, and the
//! `llm`, `orchestration`, `agent_events`, `agent_sessions`, `config`, and
//! `security` modules. Other public items exist primarily for in-workspace use
//! and may change between minor releases; anything marked `#[doc(hidden)]` is
//! an implementation detail with no stability guarantee. The crate follows the
//! workspace version and is pre-1.0, so the public surface may still evolve.

/// Re-export of the unified clock substrate so downstream crates (CLI,
/// orchestrator, and cloud runtimes) can depend on a single canonical `Clock`
/// trait without each adding `harn-clock` as a direct dependency.
pub use harn_clock as clock;

pub use harn_vm_core::runtime_stack;
pub use runtime_stack::{on_vm_stack, RUNTIME_STACK_SIZE};

pub mod a2a;
pub mod actor_chain;
pub mod agent_events;
mod agent_lifecycle_cleanup;
#[cfg(test)]
mod agent_session_auxiliary_usage_tests;
pub(crate) mod agent_session_journal;
pub use agent_session_journal::install_workspace_roots as install_session_workspace_roots;
pub use agent_session_journal::{
    continue_saved_prompt, save_prompt, save_prompt_on_arrival, save_prompt_unopened, PromptSave,
    UnopenedSession, WaitingPrompt,
};
pub mod agent_session_restore;
pub mod agent_session_spend;
#[cfg(test)]
mod agent_session_terminal_evidence_tests;
pub mod agent_sessions;
pub mod agent_transcript_budget;
pub mod atomic_io;
pub mod autonomy;
#[cfg(feature = "cloud-aws")]
pub mod aws_sigv4;
#[cfg(not(feature = "cloud-aws"))]
#[path = "aws_sigv4_disabled.rs"]
pub mod aws_sigv4;
pub mod boundary;
pub mod bridge;
pub use bridge::{
    inject_leading_authorities, inject_leading_authority, leading_authority_param_count,
};
mod bounded_files;
pub use harn_vm_core::builtin_profile;
pub use harn_vm_core::bytecode_cache;
pub mod call_budget;
pub(crate) use harn_vm_core::cancellation;
pub use harn_vm_core::canonical_json;
pub mod channel_guardrails;
pub mod channels;
pub mod checkpoint;
pub mod codegen;
use harn_vm_core::chunk;
use harn_vm_core::compiler;
pub mod composition;
pub mod conditional_replace;
pub mod config;
pub mod connectors;
pub use harn_vm_core::context_manifest;
pub mod corrections;
pub use harn_vm_core::coverage;
pub(crate) mod durable_rate_limit;
pub mod duration_parse;
pub mod egress;
pub mod environment_registry;
pub mod event_log;
pub mod events;
pub mod external_agent;
pub mod flight_recorder;
pub mod harness;
pub mod harness_auth;
pub mod harness_crypto;
mod harness_methods;
pub mod harness_net;
pub mod harness_system;
pub mod harness_tenant;
pub mod host_attachments;
pub mod host_stdio;
pub mod native_vm;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod vm_tests;
pub(crate) use harn_vm_core::runtime_effects;
use harn_vm_core::source_compile;
pub use native_vm::NativeBuiltinCtxExt;
#[cfg(test)]
pub(crate) use native_vm::NativeCleanupTestExt;
pub use native_vm::{new_vm, NativeVmExt};
pub mod task_retry;
pub(crate) mod task_spawn;
pub(crate) mod tool_call_mutations;

/// Placement policy for child-interpreter subtasks.
///
/// Worker placement is the default. Embedders with a deliberately
/// single-threaded host may scope an execution tree to current-thread
/// placement explicitly.
pub mod subtask {
    pub use crate::native_vm::subtask::scope_placement;
    pub use crate::vm::subtask::{
        placement, SubtaskPlacement, SubtaskPlacementParseError, PLACEMENT_ENV, PLACEMENT_VALUES,
    };
}
pub mod http;
pub mod jsonrpc;
pub use harn_vm_core::linked_program;
pub mod llm;
pub mod llm_config;
pub mod local_selection;
pub mod mcp;
pub mod mcp_allowlist;
pub mod mcp_auth;
pub mod mcp_bulk_auth;
pub mod mcp_card;
pub mod mcp_client_roots;
pub mod mcp_elicit;
pub mod mcp_host;
pub mod mcp_identity;
pub mod mcp_input;
pub mod mcp_json_discovery;
pub mod mcp_oauth;
pub mod mcp_presets;
pub mod mcp_progress;
pub mod mcp_protocol;
pub mod mcp_registry;
pub mod mcp_sampling;
pub mod mcp_server;
pub mod mcp_tasks;
pub mod metadata;
pub use harn_vm_core::module_artifact;
pub use harn_vm_core::module_source;
pub mod observability;
pub mod op_interrupt;
pub mod orchestration;
pub mod runtime_content;
pub use runtime_content::{
    runtime_content_fingerprint, RuntimeBuildFeatures, RuntimeCompatibilityFingerprint,
    RuntimeContentFingerprint,
};
pub mod known_paths;
pub mod package_scripts;
mod persistent_state;
pub mod personas;
pub mod portable;
use harn_vm_core::prepared_module;
pub use harn_vm_core::process_liveness;
pub mod prepared_run;
pub mod process_sandbox;
pub mod profile;
pub mod prompt_content;
pub mod provenance;
pub mod provider_catalog;
pub mod receipts;
pub mod record_filter;
pub mod redact;
pub mod run_events;
pub mod run_tape;
pub mod runtime_context;
pub use harn_vm_core::runtime_limits;
pub mod runtime_paths;
pub use harn_vm_core::schema;
pub(crate) mod secret_patterns;
pub mod secrets;
pub mod security;
pub mod session_bundle;
pub mod session_inputs;
pub mod session_publication;
pub mod session_recap;
pub mod session_timeline;
pub mod sessions;
pub mod shells;
pub mod skills;
mod sse_frames;
pub mod stdlib;
pub mod verifier_provenance;
pub use harn_vm_core::stdlib_modules;
/// What the active backend does with a Unix-socket grant, so a launcher can
/// disclose the shape it actually applied rather than the shape the field
/// name suggests.
pub use stdlib::sandbox::unix_socket_enforcement;
/// Session-metadata change notification for surfaces that project a session.
pub use stdlib::session_change::{
    subscribe as subscribe_session_changes, SessionChangeSubscription,
};
pub use stdlib::session_store::{open_canonical_store, open_canonical_store_for_maintenance};
pub mod step_runtime;
pub mod store;
pub mod tenant;
pub(crate) mod term;
pub mod test_env;
pub mod testbench;
pub use harn_vm_core::text;
pub mod text_diff;
pub mod tool_annotations;
pub mod tool_call_cancellations;
mod tool_handler_scope;
pub mod tool_registry;
pub mod tool_surface;
pub mod tracing;
pub mod triggers;
pub mod trust_graph;
pub mod url_encoding;
pub use harn_vm_core::user_dirs;

/// Initialize process-wide assets whose construction should happen before an
/// embedding host enters an async request or VM execution stack.
///
/// New embedding hosts should call [`initialize_runtime`] instead so startup
/// also validates the Harn-owned environment namespace. This asset-only
/// operation remains for compatibility, and VM construction retains it as a
/// fallback for embedders without an explicit bootstrap phase.
pub fn initialize_runtime_assets() {
    secret_patterns::initialize_default_secret_patterns();
    llm::agent_host_primitives::tool_result_budget::install_spill_root(|| {
        stdlib::fs::workspace_temp_root().map_err(|error| std::io::Error::other(error.to_string()))
    });
    harn_execution_policy::install_owned_scratch_resolver(
        stdlib::sandbox::workspace_env::root_in_owned_runtime_dir,
    );
}

/// A startup condition that must stop the process before any work begins.
#[derive(Debug)]
#[non_exhaustive]
pub enum RuntimeInitError {
    /// The Harn-owned environment namespace holds an unknown or malformed key.
    Environment(environment_registry::EnvironmentValidationError),
    /// A configured cache directory cannot be honored.
    CacheDir(bytecode_cache::CacheDirError),
    /// No standard library is installed; the host never called
    /// `harn_stdlib::install()`.
    StdlibCatalog(harn_stdlib_catalog::CatalogNotInstalled),
}

impl std::fmt::Display for RuntimeInitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Environment(error) => error.fmt(formatter),
            Self::CacheDir(error) => error.fmt(formatter),
            Self::StdlibCatalog(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RuntimeInitError {}

/// Validate the Harn-owned environment namespace and initialize process-wide
/// runtime assets through the same bootstrap boundary used by the CLI. The
/// host must have installed the standard library (`harn_stdlib::install()`)
/// first; without one this fails instead of running with no stdlib.
///
/// Returns a warning the caller should print once when startup succeeded but
/// something degraded — today, that caching is off because no cache directory
/// resolves. A *configured* value that cannot be honored is an `Err` instead:
/// an operator who set `HARN_CACHE_DIR` gets a hard failure rather than a
/// silent downgrade to no caching.
pub fn initialize_runtime() -> Result<Option<&'static str>, RuntimeInitError> {
    let warning = validate_runtime_configuration()?;
    initialize_runtime_assets();
    Ok(warning)
}

/// Validate startup configuration without warming execution assets.
///
/// Command-line hosts can call this before parsing help or version requests,
/// then call [`initialize_runtime_assets`] before execution. Standard library,
/// environment, and cache refusals match [`initialize_runtime`], including its
/// optional cache warning.
pub fn validate_runtime_configuration() -> Result<Option<&'static str>, RuntimeInitError> {
    harn_modules::ensure_stdlib_installed().map_err(RuntimeInitError::StdlibCatalog)?;
    environment_registry::validate_startup_environment().map_err(RuntimeInitError::Environment)?;
    bytecode_cache::check_cache_config().map_err(RuntimeInitError::CacheDir)
}

/// Crate-wide deterministic clock mock used by stdlib time builtins, the
/// trigger dispatcher, the cron scheduler, and Rust-side tests. Re-exports
/// the long-lived implementation under `triggers::test_util::clock` so all
/// callers go through one source of truth.
pub mod clock_mock {
    pub use crate::triggers::test_util::clock::scope_capability_clock;
    pub use crate::triggers::test_util::clock::{
        active_clock, active_mock_clock, advance, clear_overrides, install_override, instant_now,
        is_mocked, now_ms, now_utc, sleep, ClockInstant, ClockOverrideGuard, MockClock,
    };

    /// Runtime audit for capabilities that observe real wall-clock or
    /// monotonic time while a testbench mock is installed. See the module
    /// docs for the full design.
    pub mod leak_audit {
        pub use crate::triggers::test_util::clock_leak::{
            drain, enter_scope, install_scope, instant_now, reset, snapshot, wall_now, ClockLeak,
            ClockLeakScope, ClockLeakScopeGuard,
        };
    }
}

#[cfg(test)]
pub(crate) mod test_panic_silence;
#[cfg(test)]
pub(crate) mod sandbox_host {
    use crate as vm;
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/support/sandbox_host.rs"
    ));
}
pub(crate) use harn_vm_core::text_index;
pub use harn_vm_core::typecheck;
pub use harn_vm_core::value;
pub mod verification;
pub mod visible_text;
use harn_vm_core::vm;
pub use harn_vm_core::vm::subtask::spawn_lifecycle_cleanup;
pub mod waitpoints;
pub mod wire;
pub use harn_vm_core::windows_path;
pub mod workspace_anchor;
pub use harn_vm_core::workspace_path;
pub mod yaml;

pub use persistent_state::{
    register_persistent_state_builtins_at_root, scope_persistent_state_root, PersistentStateRoot,
    ScopedPersistentStateRoot, SessionStoreScope,
};
pub use prepared_module::{
    PreparedModuleCache, PreparedModuleCacheStats, PreparedModuleGenerationStats,
};

pub use actor_chain::{
    ActorChain, ActorChainEntry, ActorChainError, Principal, ScopeAttenuationMode,
    ScopeAttenuationPolicy, ScopeAttenuationViolation,
};
pub use call_budget::{
    charge_mcp_call, charge_pg_query, install_mcp_call_budget, install_pg_query_budget,
    mcp_calls_spent, pg_queries_spent, McpCallBudgetGuard, PgQueryBudgetGuard,
};
pub use checkpoint::register_checkpoint_builtins;
pub use chunk::*;
pub use compiler::*;
pub use connectors::{
    active_connector_client, active_metrics_registry, clear_active_connector_clients,
    clear_active_metrics_registry, connector_export_denied_builtin_reason,
    connector_export_denied_harness_method_reason, connector_export_effect_class,
    cron::{CatchupMode, CronConnector},
    declared_secret_ids, default_connector_export_policy,
    harn_module::{
        load_contract as load_harn_connector_contract, HarnConnector, HarnConnectorContract,
    },
    hmac::{verify_hmac_signed, SIGNATURE_VERIFY_AUDIT_TOPIC},
    install_active_connector_clients, install_active_metrics_registry,
    postprocess_normalized_event, scope_active_connector_clients, ActivationHandle,
    ActiveConnectorClientsGuard, ClientError, Connector, ConnectorClient, ConnectorClientResolver,
    ConnectorCtx, ConnectorError, ConnectorExportEffectClass, ConnectorHttpResponse,
    ConnectorMetricsSnapshot, ConnectorNormalizeResult, ConnectorRegistry, GenericWebhookConnector,
    HarnConnectorEffectPolicies, MetricsRegistry, PostNormalizeOutcome, ProviderPayloadSchema,
    RateLimitConfig, RateLimiterFactory, RawInbound, StreamConnector, TriggerBinding, TriggerKind,
    TriggerRegistry, VmConnectorClients, WebhookSignatureVariant,
};
pub use corrections::{
    append_correction_record, apply_corrections_to_policy, correction_query_filters_from_json,
    correction_record_from_json, policy_with_corrections, query_correction_records,
    CorrectionQueryFilters, CorrectionRecord, CorrectionScope, CORRECTIONS_TOPIC,
    CORRECTION_EVENT_KIND, CORRECTION_SCHEMA_V0,
};
pub use harn_kernel::BuiltinId;
pub use harness::{
    DenyEvent, Harness, HarnessAgent, HarnessCall, HarnessChannels, HarnessClock, HarnessEnv,
    HarnessFs, HarnessKind, HarnessLlm, HarnessMemory, HarnessNet, HarnessObs, HarnessPostgres,
    HarnessProcess, HarnessRandom, HarnessSecrets, HarnessSqlite, HarnessStdio, HarnessSystem,
    HarnessTenant, HarnessTerm, HarnessTesting, MockHarnessBuilder, VmHarness,
};
pub use harness_auth::{
    current_auth_principal, enter_auth_principal, AuthPrincipal, AuthPrincipalScopeGuard,
    MISSING_PRINCIPAL_MESSAGE,
};
pub use harness_net::{
    bypass_enabled as net_policy_bypass_enabled, NetMatcher, NetPolicy, NetPolicyAudit,
    NetPolicyDecision, NetPolicyDefault, NetPolicyRule, OnViolation, HARN_NET_POLICY_BYPASS_ENV,
    NET_POLICY_AUDIT_TOPIC,
};
pub use harness_tenant::{
    current_tenant_id, enter_tenant, TenantScopeGuard, MISSING_TENANT_MESSAGE,
};
pub use http::{register_http_builtins, reset_http_state};
pub use llm::register_llm_builtins;
pub use llm::trigger_predicate::TriggerPredicateBudget;
pub use llm::{
    current_agent_session_id, install_llm_cost_budget, install_llm_cost_budget_seeded,
    install_llm_token_budget, install_llm_token_budget_seeded, peek_llm_cost_budget,
    peek_llm_token_budget, register_session_end_hook, set_llm_cost_budget, set_llm_token_budget,
    LlmBudgetGuard, LlmCostBudgetHandle, LlmTokenBudgetGuard, LlmTokenBudgetHandle,
    MachineSpendPolicy, MachineSpendQuota, MachineSpendReceipt, SessionEndHookRegistration,
};
pub use mcp::{connect_mcp_server_from_json, connect_mcp_server_from_spec, register_mcp_builtins};
pub use mcp_allowlist::{
    build_catalog as build_mcp_catalog, catalog_for_request as mcp_catalog_for_request,
    AdvertisedItem as McpAdvertisedItem, CatalogRequest as McpCatalogRequest, McpAllowlist,
    McpAllowlistItem, McpCatalog, McpCatalogItem, McpCatalogServer, McpItemKind,
    MCP_ALLOWLIST_SCHEMA_VERSION,
};
pub use mcp_card::{fetch_server_card, load_server_card_from_path, CardError};
pub use mcp_host::{
    cache_stats as mcp_host_cache_stats, set_allowlist as set_mcp_host_allowlist,
    AllowlistDecision as McpHostAllowlistDecision, AllowlistGuard as McpHostAllowlistGuard,
    BreakerState as McpHostBreakerState, CacheStats as McpHostCacheStats, McpHostStatus,
    SpawnOptions as McpHostSpawnOptions, SupervisionPolicy as McpHostSupervisionPolicy,
};
pub use mcp_registry::{
    active_handle as mcp_active_handle, ensure_active as mcp_ensure_active,
    get_registration as mcp_get_registration, install_active as mcp_install_active,
    is_registered as mcp_is_registered, register_servers as mcp_register_servers,
    release as mcp_release, reset as mcp_reset_registry, snapshot_status as mcp_snapshot_status,
    sweep_expired as mcp_sweep_expired, McpServerPreparation, RegisteredMcpServer, RegistryStatus,
};
pub use mcp_server::{
    reset_mcp_serve_publication, take_mcp_serve_metadata, take_mcp_serve_prompts,
    take_mcp_serve_registry, take_mcp_serve_rejection, take_mcp_serve_resource_templates,
    take_mcp_serve_resources, tool_registry_to_mcp_tools, McpPromptDef, McpResourceDef,
    McpResourceTemplateDef, McpScriptRegistry, McpScriptSurface, McpServerMetadata, McpToolSet,
};
pub use metadata::register_metadata_builtins;
pub use observability::audit::{audit_events as audit_obs_events, AuditFinding, AuditFindingKind};
pub use observability::execution_scope::{
    current_execution_scope, enter_execution_scope, mint_execution_scope, ExecutionId,
    ExecutionScopeGuard, InvalidExecutionId,
};
pub use observability::request_id::{current_request_id, enter_request_id, RequestIdScopeGuard};
pub use orchestration::{
    benchmark_adapted_replay_pair, benchmark_replay_trace, build_replay_benchmark_report,
    OpenCodeJsonlAdapter, ReplayBenchmarkCloudIngest, ReplayBenchmarkError,
    ReplayBenchmarkFixtureReceipt, ReplayBenchmarkFixtureReport, ReplayBenchmarkMetrics,
    ReplayBenchmarkReport, ReplayBenchmarkSuiteIdentity, ReplayBenchmarkSummary,
    ReplayCategoryMetric, ReplayDebuggingProxyMetrics, ReplayRuntimeCostMetrics,
    ReplayTraceAdapter, OPENCODE_JSONL_ADAPTER_ID, OPENCODE_JSONL_ADAPTER_SCHEMA_VERSION,
    REPLAY_BENCHMARK_CLOUD_INGEST_KIND, REPLAY_BENCHMARK_REPORT_SCHEMA_VERSION,
};
pub use orchestration::{
    canonicalize_run, first_divergence, run_replay_oracle_trace, ReplayAllowlistRule,
    ReplayDivergence, ReplayExpectation, ReplayOracleError, ReplayOracleReport, ReplayOracleTrace,
    ReplayTraceRun, ReplayTraceRunCounts, REPLAY_TRACE_SCHEMA_VERSION,
};
pub use orchestration::{
    install_handoff_routes, snapshot_handoff_routes, HandoffRouteConfig,
    HandoffRouteDecisionRecord, HandoffRouteTargetConfig,
};
pub use personas::{
    disable_persona, fire_schedule as fire_persona_schedule, fire_trigger as fire_persona_trigger,
    format_ms as format_persona_ms, now_ms as persona_now_ms, parse_rfc3339_ms as parse_persona_ms,
    pause_persona, persona_status, record_persona_spend, register_persona_supervision_sink,
    register_persona_value_sink, report_repair_worker_status, restore_persona_checkpoint,
    resume_persona, PersonaAssignmentStatus, PersonaBudgetPolicy, PersonaBudgetStatus,
    PersonaCheckpointAction, PersonaCheckpointRestoreOutcome, PersonaCheckpointRestoreRequest,
    PersonaCheckpointResume, PersonaCheckpointUpdate, PersonaHandoffInboxItem, PersonaLease,
    PersonaLifecycleState, PersonaQueuePositionUpdate, PersonaQueuedWork, PersonaReceiptUpdate,
    PersonaRepairWorkerLifecycle, PersonaRepairWorkerStatusUpdate, PersonaRunCost,
    PersonaRunReceipt, PersonaRuntimeBinding, PersonaStatus, PersonaSupervisionEvent,
    PersonaSupervisionSink, PersonaSupervisionSinkRegistration, PersonaTriggerEnvelope,
    PersonaValueEvent, PersonaValueEventKind, PersonaValueReceipt, PersonaValueSink,
    PersonaValueSinkRegistration, StageDecl, StageExit, PERSONA_RUNTIME_TOPIC,
};
pub use provenance::{
    build_signed_receipt, load_or_generate_agent_signing_key, verify_receipt, ProvenanceReceipt,
    ReceiptBuildOptions, ReceiptVerificationReport,
};
pub use receipts::{
    Receipt, ReceiptSink, ReceiptStatus, ReceiptValidationError, RedactingReceiptSink,
    RedactionClass, RECEIPT_SCHEMA_ID, RECEIPT_SCHEMA_JSON, RECEIPT_SCHEMA_VERSION,
};
pub use record_filter::{normalize_record_filter_expression, CompiledRecordFilter};
pub use runtime_limits::{
    RuntimeLimitDescription, RuntimeLimitEntry, RuntimeLimits, RuntimeLimitsReport,
    RUNTIME_LIMIT_DESCRIPTIONS,
};
pub use schema::json_to_vm_value;
pub use sessions::{
    CreateSession, ExpireSession, Session, SessionAttributes, SessionError, SessionStore,
    TouchSession, SESSIONS_TOPIC,
};
pub use source_compile::{compile_source, compile_source_at_path, compile_source_named};
/// The single owner of ignore policy for every Harn filesystem walk.
///
/// Re-exported so embedders that enumerate files on behalf of Harn scripts
/// (today: the `harn-hostlib` deterministic-tool builtins) skip exactly the
/// same paths the in-VM builtins do.
pub use stdlib::fs::ignore_policy;
#[doc(hidden)]
pub use stdlib::fs::invalidate_cached_file_text;
pub use stdlib::hitl::{
    append_hitl_response, append_hitl_response_on, ApprovalRequest, HitlHostResponse,
    HITL_APPROVALS_TOPIC, HITL_DUAL_CONTROL_TOPIC, HITL_ESCALATIONS_TOPIC, HITL_QUESTIONS_TOPIC,
};
/// Per-turn memo for turn-stable host reads. See [`stdlib::host::turn_cache`].
pub use stdlib::host::turn_cache as host_turn_cache;
pub use stdlib::host::{
    clear_host_call_bridge, dispatch_host_operation, host_call_ready, install_host_call_bridge,
    set_host_call_bridge, HostCallBridge, HostCallBridgeGuard, HostCallDispatchFuture,
};
pub use stdlib::io::{
    reserve_stdio_for_current_thread, set_stdout_passthrough, take_stderr_buffer,
    StdioReservationGuard,
};
pub use stdlib::long_running::cancel_handle as cancel_long_running_handle;
pub use stdlib::observability::install_default_backend as install_obs_default_backend;
pub use stdlib::template::{
    lookup_prompt_consumers, lookup_prompt_span, prompt_render_indices, PromptSourceSpan,
    PromptSpanKind,
};
pub use stdlib::waitpoint::{
    process_waitpoint_resume_event, service_waitpoints_once, WAITPOINT_RESUME_TOPIC,
};
pub use stdlib::{register_core_stdlib, register_vm_stdlib};
pub use store::register_store_builtins;
pub use tenant::{
    tenant_event_topic_prefix, tenant_secret_namespace, tenant_topic, validate_tenant_id, ApiKeyId,
    TenantApiKeyRecord, TenantBudget, TenantEventLog, TenantRecord, TenantRegistrySnapshot,
    TenantResolutionError, TenantScope, TenantSecretProvider, TenantStatus, TenantStore,
    TENANT_EVENT_TOPIC_PREFIX, TENANT_REGISTRY_DIR, TENANT_REGISTRY_FILE,
    TENANT_SECRET_NAMESPACE_PREFIX,
};
pub use triggers::{
    append_dispatch_cancel_request, begin_in_flight, binding_autonomy_budget_would_exceed,
    binding_budget_would_exceed, binding_version_as_of, classify_trigger_dlq_error,
    clear_dispatcher_state, clear_orchestrator_budget, clear_trigger_registry,
    current_trigger_binding_snapshots, drain, dynamic_deregister, dynamic_register,
    expected_predicate_cost_usd_micros, finish_in_flight, install_manifest_triggers,
    install_orchestrator_budget, micros_to_usd, note_autonomous_decision,
    note_orchestrator_budget_cost, orchestrator_budget_would_exceed, parse_flow_control_duration,
    pause, pin_trigger_binding, provider_metadata, record_predicate_cost_sample, redact_headers,
    register_provider_metadata, registered_provider_metadata, registered_provider_schema_names,
    reset_binding_budget_windows, reset_provider_catalog, resolve_live_or_as_of,
    resolve_live_trigger_binding, resolve_trigger_binding_as_of, resume,
    run_trigger_harness_fixture, scheduler_in_flight_by_key, scheduler_ready_stats_by_key,
    snapshot_dispatcher_stats, snapshot_orchestrator_budget, snapshot_trigger_bindings,
    unpin_trigger_binding, usd_to_micros, worker_claims_topic_name, worker_job_topic_name,
    worker_response_topic_name, ClaimedWorkerJob, DispatchCancelRequest, DispatchError,
    DispatchOutcome, DispatchStatus, Dispatcher, DispatcherDrainReport, DispatcherStatsSnapshot,
    ExtensionProviderPayload, FairnessKey, HeaderRedactionPolicy, InboxIndex,
    OrchestratorBudgetConfig, OrchestratorBudgetSnapshot, ProviderCatalog, ProviderCatalogError,
    ProviderId, ProviderMetadata, ProviderOutboundMethod, ProviderPayload, ProviderRuntimeMetadata,
    ProviderSecretRequirement, ReadyKeyStats, RecordedTriggerBinding, RetryPolicy, SchedulableJob,
    SchedulerKeyStat, SchedulerPolicy, SchedulerSnapshot, SchedulerState, SchedulerStrategy,
    SignatureStatus, SignatureVerificationMetadata, StreamEventPayload, TenantId, TraceId,
    TriggerBatchConfig, TriggerBindingSnapshot, TriggerBindingSource, TriggerBindingSpec,
    TriggerBudgetExhaustionStrategy, TriggerConcurrencyConfig, TriggerDebounceConfig,
    TriggerDispatchOutcome, TriggerEvent, TriggerEventId, TriggerExpressionSpec,
    TriggerFlowControlConfig, TriggerHandlerSpec, TriggerHarnessResult, TriggerId,
    TriggerMetricsSnapshot, TriggerPredicateSpec, TriggerPriorityOrderConfig,
    TriggerRateLimitConfig, TriggerRegistryError, TriggerRetryConfig, TriggerSingletonConfig,
    TriggerState, TriggerThrottleConfig, WorkerQueue, WorkerQueueClaimHandle,
    WorkerQueueEnqueueReceipt, WorkerQueueInspectSnapshot, WorkerQueueJob, WorkerQueueJobState,
    WorkerQueuePriority, WorkerQueueResponseRecord, WorkerQueueState, WorkerQueueSummary,
    DEFAULT_INBOX_RETENTION_DAYS, DEFAULT_STARVATION_AGE_MS, TRIGGERS_LIFECYCLE_TOPIC,
    TRIGGER_ATTEMPTS_TOPIC, TRIGGER_CANCEL_REQUESTS_TOPIC, TRIGGER_DLQ_TOPIC,
    TRIGGER_INBOX_CLAIMS_TOPIC, TRIGGER_INBOX_ENVELOPES_TOPIC, TRIGGER_INBOX_LEGACY_TOPIC,
    TRIGGER_INBOX_OBSERVABILITY_TOPIC, TRIGGER_OPERATION_AUDIT_TOPIC, TRIGGER_OUTBOX_TOPIC,
    TRIGGER_TEST_FIXTURES, WORKER_QUEUE_CATALOG_TOPIC,
};
pub use trust_graph::{
    append_active_scope_attenuation_alert, append_active_trust_record,
    append_scope_attenuation_alert, append_trust_record, export_trust_chain,
    group_trust_records_by_trace, policy_for_agent, policy_for_autonomy_tier,
    query_trust_graph_records, query_trust_records, resolve_agent_autonomy_tier,
    summarize_trust_records, topic_for_agent, trust_score_for, verify_trust_chain, AutonomyTier,
    TrustAgentSummary, TrustChainExport, TrustChainExportMetadata, TrustChainExportProducer,
    TrustChainReport, TrustGraphRecord, TrustOutcome, TrustQueryFilters, TrustRecord,
    TrustRecordActionKind, TrustScore, TrustTraceGroup, METADATA_KEY_ACTOR_CHAIN,
    METADATA_KEY_ACTOR_CHAIN_ALERT, METADATA_KEY_EFFECTS_GRANT, METADATA_KEY_EFFECTS_USED,
    METADATA_KEY_PARENT_RECORD_ID, OPENTRUSTGRAPH_ACCEPTED_SCHEMAS, OPENTRUSTGRAPH_CHAIN_SCHEMA_V0,
    OPENTRUSTGRAPH_SCHEMA_V0, OPENTRUSTGRAPH_SCHEMA_V0_1, TRUST_ACTION_RELEASE,
    TRUST_GRAPH_GLOBAL_TOPIC, TRUST_GRAPH_LEGACY_GLOBAL_TOPIC, TRUST_GRAPH_LEGACY_TOPIC_PREFIX,
    TRUST_GRAPH_RECORDS_TOPIC, TRUST_GRAPH_TOPIC_PREFIX,
};
pub use value::*;
pub use vm::*;

#[cfg(feature = "vm-bench-internals")]
#[doc(hidden)]
pub mod bench_internals;

/// Lowers resolved Harn declarations to JSON Schema for public host boundaries.
///
/// The resolver owns aliases, structs, enums, imports, and generic
/// instantiation. Building it once from the visible module declarations keeps
/// transports and SDK generators from reproducing Harn's type system.
pub struct TypeSchemaResolver {
    compiler: compiler::Compiler,
    nominal_types: std::collections::BTreeMap<String, SchemaNominalType>,
    wire_scope: wire::scope::DeclarationScope,
}

#[derive(Clone)]
enum SchemaNominalType {
    Struct {
        type_params: Vec<harn_parser::TypeParam>,
        fields: Vec<harn_parser::StructField>,
    },
    Enum {
        type_params: Vec<harn_parser::TypeParam>,
        variants: Vec<harn_parser::EnumVariant>,
    },
}

impl TypeSchemaResolver {
    /// A resolver with no user declarations in scope.
    pub fn empty() -> Self {
        Self {
            compiler: compiler::Compiler::new(),
            nominal_types: std::collections::BTreeMap::new(),
            wire_scope: wire::scope::DeclarationScope::default(),
        }
    }

    /// Collect every visible type declaration in `program`.
    pub fn from_program(program: &[harn_parser::SNode]) -> Self {
        let mut compiler = compiler::Compiler::new();
        compiler.collect_type_aliases(program);
        let mut nominal_types = std::collections::BTreeMap::new();
        for node in program {
            let (_, declaration) = harn_parser::peel_attributes(node);
            match &declaration.node {
                harn_parser::Node::StructDecl {
                    name,
                    type_params,
                    fields,
                    ..
                } => {
                    nominal_types.insert(
                        name.clone(),
                        SchemaNominalType::Struct {
                            type_params: type_params.clone(),
                            fields: fields.clone(),
                        },
                    );
                }
                harn_parser::Node::EnumDecl {
                    name,
                    type_params,
                    variants,
                    ..
                } => {
                    nominal_types.insert(
                        name.clone(),
                        SchemaNominalType::Enum {
                            type_params: type_params.clone(),
                            variants: variants.clone(),
                        },
                    );
                }
                _ => {}
            }
        }
        Self {
            compiler,
            nominal_types,
            wire_scope: wire::scope::DeclarationScope::from_program(program),
        }
    }

    /// JSON Schema for one `TypeExpr`, expanding any named alias first. `None`
    /// when the (expanded) type has no JSON-Schema form (function types, ...).
    pub fn json_schema_for_type_expr(
        &self,
        type_expr: &harn_parser::TypeExpr,
    ) -> Option<serde_json::Value> {
        self.prepare_wire_type(type_expr, self.wire_scope.source.clone())
            .ok()
            .map(|wire| wire.json_schema())
            .or_else(|| self.json_schema_for_type_expr_inner(type_expr, &mut Vec::new()))
    }

    /// Public tool output omits the explicit handler-result envelope while
    /// preserving the payload's canonical wire schema and referenced types.
    pub fn json_schema_for_tool_output_type_expr(
        &self,
        type_expr: &harn_parser::TypeExpr,
    ) -> Option<serde_json::Value> {
        if let Ok(wire) = self.prepare_wire_type(type_expr, self.wire_scope.source.clone()) {
            return Some(tool_registry::handler_result::wire_handler_output_schema(
                &wire,
            ));
        }
        self.json_schema_for_type_expr(type_expr)
            .map(tool_registry::tool_handler_output_schema)
    }

    /// Input projection keeps the established structural contract: inline
    /// shapes and aliases lower to JSON Schema, while nominal declarations do
    /// not advertise a wire form until the argument bridge can hydrate that
    /// form into a nominal runtime value.
    pub fn json_schema_for_input_type_expr(
        &self,
        type_expr: &harn_parser::TypeExpr,
    ) -> Option<serde_json::Value> {
        if let Ok(wire) = self.prepare_wire_type(type_expr, self.wire_scope.source.clone()) {
            return Some(wire.json_schema());
        }
        let expanded = self.compiler.expand_alias(type_expr);
        let schema = compiler::Compiler::type_expr_to_schema_value(&expanded)?;
        let json_schema = schema::schema_to_json_schema_value(&schema).ok()?;
        Some(llm::vm_value_to_json(&json_schema))
    }

    fn json_schema_for_type_expr_inner(
        &self,
        type_expr: &harn_parser::TypeExpr,
        resolving: &mut Vec<harn_parser::TypeExpr>,
    ) -> Option<serde_json::Value> {
        const MAX_SCHEMA_TYPE_NEST: usize = 128;
        let expanded = self.compiler.expand_alias(type_expr);
        if resolving.len() >= MAX_SCHEMA_TYPE_NEST || resolving.contains(&expanded) {
            return Some(serde_json::json!({}));
        }

        if let Some((name, args)) = nominal_reference(&expanded) {
            if let Some(declaration) = self.nominal_types.get(name).cloned() {
                resolving.push(expanded.clone());
                let schema = self.json_schema_for_nominal(name, &declaration, args, resolving);
                resolving.pop();
                return schema;
            }
        }

        if !contains_nominal_reference(&expanded, &self.nominal_types) {
            let schema = compiler::Compiler::type_expr_to_schema_value(&expanded)?;
            let json_schema = schema::schema_to_json_schema_value(&schema).ok()?;
            return Some(llm::vm_value_to_json(&json_schema));
        }

        use harn_parser::TypeExpr;
        match expanded {
            TypeExpr::Shape(fields) => {
                let mut properties = serde_json::Map::new();
                let mut required = Vec::new();
                for field in fields {
                    let mut field_schema =
                        self.json_schema_for_type_expr_inner(&field.type_expr, resolving)?;
                    if field.optional {
                        field_schema = serde_json::json!({
                            "anyOf": [field_schema, {"type": "null"}],
                        });
                    } else {
                        required.push(serde_json::Value::String(field.name.clone()));
                    }
                    properties.insert(field.name, field_schema);
                }
                Some(serde_json::json!({
                    "type": "object",
                    "properties": properties,
                    "required": required,
                }))
            }
            TypeExpr::List(inner) => Some(serde_json::json!({
                "type": "array",
                "items": self.json_schema_for_type_expr_inner(&inner, resolving)?,
            })),
            TypeExpr::Tuple(elements) => {
                let prefix_items = elements
                    .iter()
                    .map(|element| self.json_schema_for_type_expr_inner(element, resolving))
                    .collect::<Option<Vec<_>>>()?;
                Some(serde_json::json!({
                    "type": "array",
                    "prefixItems": prefix_items,
                    "items": false,
                    "minItems": elements.len(),
                    "maxItems": elements.len(),
                }))
            }
            TypeExpr::DictType(key, value) if matches!(key.as_ref(), TypeExpr::Named(name) if name == "string") => {
                Some(serde_json::json!({
                    "type": "object",
                    "additionalProperties": self
                        .json_schema_for_type_expr_inner(&value, resolving)?,
                }))
            }
            TypeExpr::Union(members) => Some(serde_json::json!({
                "anyOf": members
                    .iter()
                    .map(|member| self.json_schema_for_type_expr_inner(member, resolving))
                    .collect::<Option<Vec<_>>>()?,
            })),
            TypeExpr::Intersection(members) => Some(serde_json::json!({
                "allOf": members
                    .iter()
                    .map(|member| self.json_schema_for_type_expr_inner(member, resolving))
                    .collect::<Option<Vec<_>>>()?,
            })),
            TypeExpr::Owned(inner) => self.json_schema_for_type_expr_inner(&inner, resolving),
            _ => None,
        }
    }

    fn json_schema_for_nominal(
        &self,
        name: &str,
        declaration: &SchemaNominalType,
        args: &[harn_parser::TypeExpr],
        resolving: &mut Vec<harn_parser::TypeExpr>,
    ) -> Option<serde_json::Value> {
        let type_params = match declaration {
            SchemaNominalType::Struct { type_params, .. }
            | SchemaNominalType::Enum { type_params, .. } => type_params,
        };
        if type_params.len() != args.len() {
            return None;
        }
        let bindings = type_params
            .iter()
            .zip(args.iter().cloned())
            .map(|(param, arg)| (param.name.clone(), arg))
            .collect::<std::collections::BTreeMap<_, _>>();

        match declaration {
            SchemaNominalType::Struct { fields, .. } => {
                let fields = fields
                    .iter()
                    .map(|field| harn_parser::ShapeField {
                        name: field.name.clone(),
                        type_expr: field
                            .type_expr
                            .as_ref()
                            .map(|ty| harn_parser::substitute_type_expr(ty, &bindings))
                            .unwrap_or_else(|| harn_parser::TypeExpr::Named("unknown".into())),
                        optional: field.optional,
                        span: field.span,
                    })
                    .collect();
                self.json_schema_for_type_expr_inner(
                    &harn_parser::TypeExpr::Shape(fields),
                    resolving,
                )
            }
            SchemaNominalType::Enum { variants, .. } => {
                let branches = variants
                    .iter()
                    .map(|variant| {
                        let prefix_items = variant
                            .fields
                            .iter()
                            .map(|field| {
                                let type_expr = field.type_expr.as_ref()?;
                                let instantiated =
                                    harn_parser::substitute_type_expr(type_expr, &bindings);
                                let mut schema =
                                    self.json_schema_for_type_expr_inner(&instantiated, resolving)?;
                                if let serde_json::Value::Object(object) = &mut schema {
                                    object.insert(
                                        "title".to_string(),
                                        serde_json::Value::String(field.name.clone()),
                                    );
                                }
                                Some(schema)
                            })
                            .collect::<Option<Vec<_>>>()?;
                        Some(serde_json::json!({
                            "type": "object",
                            "properties": {
                                "enum": {"const": name},
                                "variant": {"const": variant.name},
                                "fields": {
                                    "type": "array",
                                    "prefixItems": prefix_items,
                                    "items": false,
                                    "minItems": variant.fields.len(),
                                    "maxItems": variant.fields.len(),
                                },
                            },
                            "required": ["enum", "variant", "fields"],
                            "additionalProperties": false,
                        }))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(serde_json::json!({"oneOf": branches}))
            }
        }
    }

    /// JSON Schema `object` for a parameter list (a served tool's `inputSchema`),
    /// expanding aliases per parameter.
    pub fn json_schema_for_typed_params(
        &self,
        params: &[harn_parser::TypedParam],
    ) -> serde_json::Value {
        let fields = params
            .iter()
            .map(|param| {
                let ty = param
                    .type_expr
                    .clone()
                    .unwrap_or_else(|| harn_parser::TypeExpr::Named("unknown".into()));
                harn_parser::ShapeField {
                    name: param.name.clone(),
                    type_expr: if param.rest {
                        harn_parser::TypeExpr::List(Box::new(ty))
                    } else {
                        ty
                    },
                    optional: param.default_value.is_some() || param.rest,
                    span: param.span,
                }
            })
            .collect();
        if let Ok(wire) = self.prepare_wire_type(
            &harn_parser::TypeExpr::Shape(fields),
            self.wire_scope.source.clone(),
        ) {
            return wire.json_schema();
        }
        let mut properties = serde_json::Map::new();
        let mut definitions = serde_json::Map::new();
        let mut required = Vec::new();

        for param in params {
            let mut item_schema = param
                .type_expr
                .as_ref()
                .and_then(|type_expr| self.json_schema_for_input_type_expr(type_expr))
                .unwrap_or_else(|| serde_json::json!({}));
            if let Some(object) = item_schema.as_object_mut() {
                object.remove("$schema");
                if let Some(serde_json::Value::Object(nested)) = object.remove("$defs") {
                    for (name, schema) in nested {
                        definitions.entry(name).or_insert(schema);
                    }
                }
            }
            let param_schema = if param.rest {
                serde_json::json!({"type": "array", "items": item_schema})
            } else {
                item_schema
            };
            if param.default_value.is_none() && !param.rest {
                required.push(serde_json::Value::String(param.name.clone()));
            }
            properties.insert(param.name.clone(), param_schema);
        }

        let mut schema = serde_json::Map::new();
        schema.insert(
            "type".to_string(),
            serde_json::Value::String("object".to_string()),
        );
        schema.insert(
            "properties".to_string(),
            serde_json::Value::Object(properties),
        );
        if !definitions.is_empty() {
            schema.insert("$defs".into(), serde_json::Value::Object(definitions));
        }
        if !required.is_empty() {
            schema.insert("required".to_string(), serde_json::Value::Array(required));
        }
        // The declared parameter list is the complete caller-owned API, so the
        // advertised object is closed. Without this, an unknown named key
        // validates against the advertised schema and is then silently dropped
        // while binding arguments, which is a call the catalog said it would
        // not accept being reported as a success.
        schema.insert(
            "additionalProperties".to_string(),
            serde_json::Value::Bool(false),
        );
        serde_json::Value::Object(schema)
    }
}

fn nominal_reference(
    type_expr: &harn_parser::TypeExpr,
) -> Option<(&str, &[harn_parser::TypeExpr])> {
    match type_expr {
        harn_parser::TypeExpr::Named(name) => Some((name, &[])),
        harn_parser::TypeExpr::Applied { name, args } => Some((name, args)),
        _ => None,
    }
}

fn contains_nominal_reference(
    type_expr: &harn_parser::TypeExpr,
    nominal_types: &std::collections::BTreeMap<String, SchemaNominalType>,
) -> bool {
    use harn_parser::TypeExpr;
    match type_expr {
        TypeExpr::Named(name) => nominal_types.contains_key(name),
        TypeExpr::Applied { name, args } => {
            nominal_types.contains_key(name)
                || args
                    .iter()
                    .any(|arg| contains_nominal_reference(arg, nominal_types))
        }
        TypeExpr::Union(types) | TypeExpr::Intersection(types) | TypeExpr::Tuple(types) => types
            .iter()
            .any(|ty| contains_nominal_reference(ty, nominal_types)),
        TypeExpr::Shape(fields) => fields
            .iter()
            .any(|field| contains_nominal_reference(&field.type_expr, nominal_types)),
        TypeExpr::OpenShape { fields, rests } => {
            fields
                .iter()
                .any(|field| contains_nominal_reference(&field.type_expr, nominal_types))
                || rests
                    .iter()
                    .any(|rest| contains_nominal_reference(rest, nominal_types))
        }
        TypeExpr::List(inner)
        | TypeExpr::Iter(inner)
        | TypeExpr::Generator(inner)
        | TypeExpr::Stream(inner)
        | TypeExpr::Owned(inner) => contains_nominal_reference(inner, nominal_types),
        TypeExpr::DictType(key, value) => {
            contains_nominal_reference(key, nominal_types)
                || contains_nominal_reference(value, nominal_types)
        }
        TypeExpr::FnType {
            params,
            return_type,
        } => {
            params
                .iter()
                .any(|param| contains_nominal_reference(param, nominal_types))
                || contains_nominal_reference(return_type, nominal_types)
        }
        TypeExpr::Never | TypeExpr::LitString(_) | TypeExpr::LitInt(_) => false,
    }
}

/// Raw lowering with no program declarations in scope. Prefer
/// [`TypeSchemaResolver::from_program`] when serving a module so named
/// declarations resolve instead of erasing to `{}`.
pub fn json_schema_for_type_expr(type_expr: &harn_parser::TypeExpr) -> Option<serde_json::Value> {
    TypeSchemaResolver::empty().json_schema_for_type_expr(type_expr)
}

pub fn json_schema_for_typed_params(params: &[harn_parser::TypedParam]) -> serde_json::Value {
    TypeSchemaResolver::empty().json_schema_for_typed_params(params)
}

#[cfg(test)]
mod schema_alias_resolver_tests {
    use super::*;
    use serde_json::json;

    fn fn_params_schema(src: &str) -> serde_json::Value {
        let program = harn_parser::parse_source(src).expect("parse test source");
        let resolver = TypeSchemaResolver::from_program(&program);
        for node in &program {
            let (_, inner) = harn_parser::peel_attributes(node);
            if let harn_parser::Node::FnDecl { params, .. } = &inner.node {
                return resolver.json_schema_for_typed_params(params);
            }
        }
        panic!("no fn decl in test source");
    }

    fn assert_validation(
        schema: &serde_json::Value,
        valid: &[serde_json::Value],
        invalid: &[serde_json::Value],
    ) {
        let validator = jsonschema::validator_for(schema).expect("valid parameter schema");
        for instance in valid {
            assert!(
                validator.is_valid(instance),
                "rejected valid instance: {instance}"
            );
        }
        for instance in invalid {
            assert!(
                !validator.is_valid(instance),
                "accepted malformed instance: {instance}"
            );
        }
    }

    #[test]
    fn named_shape_alias_projects_like_inline_shape() {
        let inline = fn_params_schema("pub fn f(p: {kind: string, path: string}) {}");
        let aliased =
            fn_params_schema("type Src = {kind: string, path: string}\npub fn f(p: Src) {}");
        let valid = [json!({"p": {"kind": "local", "path": "/fixture"}})];
        let invalid = [
            json!({}),
            json!({"p": null}),
            json!({"p": {}}),
            json!({"p": {"kind": 7, "path": "/fixture"}}),
            json!({"p": {"kind": "local"}}),
            json!({"p": {"kind": "local", "path": "/fixture", "extra": true}}),
        ];
        assert_validation(&inline, &valid, &invalid);
        assert_validation(&aliased, &valid, &invalid);
    }

    #[test]
    fn rest_parameters_project_as_optional_arrays_of_the_declared_item_type() {
        let schema = fn_params_schema("pub fn collect(prefix: string, ...values: int) {}");
        assert_eq!(schema["required"], json!(["prefix"]));
        assert_validation(
            &schema,
            &[
                json!({"prefix": "items"}),
                json!({"prefix": "items", "values": []}),
                json!({"prefix": "items", "values": [1, 2]}),
            ],
            &[
                json!({}),
                json!({"prefix": null}),
                json!({"prefix": "items", "values": 1}),
                json!({"prefix": "items", "values": ["wrong"]}),
            ],
        );
    }

    #[test]
    fn literal_union_alias_projects_json_enum() {
        let schema = fn_params_schema("type Kind = \"local\" | \"ssh\"\npub fn f(p: Kind) {}");
        assert_validation(
            &schema,
            &[json!({"p": "local"}), json!({"p": "ssh"})],
            &[
                json!({}),
                json!({"p": "other"}),
                json!({"p": 1}),
                json!({"p": null}),
            ],
        );
    }

    #[test]
    fn unknown_named_type_still_erases_to_empty() {
        let schema = fn_params_schema("pub fn f(p: Unknown) {}");
        assert_validation(
            &schema,
            &[
                json!({"p": null}),
                json!({"p": true}),
                json!({"p": {"arbitrary": "value"}}),
                json!({"p": [1, 2]}),
            ],
            &[json!({}), json!([])],
        );
    }
}

fn reset_llm_state_for_thread_reset() {
    llm::reset_llm_state();
    #[cfg(test)]
    reset_thread_local_state_test_hooks::before_llm_global_reset();
    // This full wipe is necessary between Harn programs to clear durable
    // cooldowns that would otherwise stall a later run under a paused clock.
    llm::reset_rate_limit_registry();
    llm_config::clear_user_overrides();
    llm_config::clear_runtime_provider_endpoint_overrides();
}

#[cfg(test)]
mod reset_thread_local_state_test_hooks {
    use std::sync::{Arc, Mutex, OnceLock};

    type Hook = Arc<dyn Fn() + Send + Sync + 'static>;

    static BEFORE_LLM_GLOBAL_RESET: OnceLock<Mutex<Option<Hook>>> = OnceLock::new();

    fn before_llm_global_reset_hook() -> &'static Mutex<Option<Hook>> {
        BEFORE_LLM_GLOBAL_RESET.get_or_init(|| Mutex::new(None))
    }

    pub(crate) struct HookGuard;

    impl Drop for HookGuard {
        fn drop(&mut self) {
            let mut hook = before_llm_global_reset_hook()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *hook = None;
        }
    }

    pub(crate) fn install_before_llm_global_reset(hook: Hook) -> HookGuard {
        let mut slot = before_llm_global_reset_hook()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *slot = Some(hook);
        HookGuard
    }

    pub(crate) fn before_llm_global_reset() {
        let hook = before_llm_global_reset_hook()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook();
        }
    }
}

/// Reset all thread-local state that can leak between test runs.
pub fn reset_thread_local_state() {
    #[cfg(test)]
    {
        // `reset_thread_local_state` is also used by in-process unit tests. It
        // clears process-global LLM config/rate-limit state, so share the same
        // lock used by LLM env tests; otherwise a sibling reset can erase a
        // parked rate-limit test's registry while the test still owns a permit.
        let _guard = llm::env_guard();
        reset_llm_state_for_thread_reset();
    }
    #[cfg(not(test))]
    reset_llm_state_for_thread_reset();

    http::reset_http_state();
    channels::reset_channel_state();
    event_log::reset_active_event_log();
    egress::clear_explicit_egress_policy_requirement_for_host();
    egress::clear_ssrf_guard_requirement_for_host();
    stdlib::reset_stdlib_state();
    connectors::clear_active_connector_clients();
    orchestration::clear_runtime_hooks();
    orchestration::clear_file_edit_queue();
    orchestration::clear_execution_policy_stacks();
    orchestration::clear_command_policies();
    orchestration::clear_pipeline_on_finish();
    orchestration::reset_lifecycle_receipt_registry();
    orchestration::agent_inbox::reset();
    tool_call_cancellations::reset_registry();
    redact::clear_policy_stack();
    security::reset_thread_state();
    triggers::clear_dispatcher_state();
    triggers::clear_trigger_registry();
    events::reset_event_sinks();
    tracing::set_tracing_enabled(false);
    tracing::reset_tracing();
    // `builtin_profile` is deliberately NOT reset here. Its recorder is
    // process-global (`static ENABLED` / `static TOTALS`), and this function
    // runs from ~150 test setups and from production entry points like
    // `execute_conformance_source` and the orchestrator lifecycle. Every one
    // of those calls disarmed the recorder that a concurrently running
    // profiled run had just enabled, so `harn run --profile` reported
    // `vm/residual 100%` and named nothing. `builtin_profile::enable()`
    // already discards the previous run's totals, so the profiling entry
    // point owns the lifecycle without help from here. Same reasoning as
    // `llm::rate_limit::reset_runtime_rate_limit_overrides` and the
    // `long_running::reset_state` exclusion in `stdlib::reset_stdlib_state`.
    agent_events::reset_all_sinks();
    agent_sessions::reset_session_store();
    mcp_registry::reset();
    mcp_host::reset_for_tests();
    call_budget::reset_call_budget_state();
    clock_mock::leak_audit::reset();
}

#[cfg(test)]
mod reset_leak_tests {
    //! Regression coverage for harn#2660: process-/thread-global
    //! registries that accumulated one entry per test because they were
    //! never drained by `reset_thread_local_state`. Each case populates a
    //! registry through its real entry point, runs the reset, and asserts
    //! the registry is empty again.
    use super::*;
    use crate::value::VmValue;

    #[test]
    fn reset_drains_pending_file_edit_notifications() {
        orchestration::queue_file_edited("stale.harn", serde_json::json!({"operation": "write"}));

        reset_thread_local_state();

        assert!(
            orchestration::drain_file_edits().is_empty(),
            "a later VM run must not receive file edits queued by the previous run"
        );
    }

    /// The recorder is enabled per RUN but lives for the PROCESS, so an
    /// embedder that runs one script with `--profile` and the next without it
    /// would keep paying for bookkeeping nobody reads and fold the second
    /// run's builtins into the first run's totals. Enablement therefore ends
    /// with the run that asked for it — the guard `enable()` returns — and NOT
    /// in `reset_thread_local_state`, which fires from ~150 test setups and
    /// from production entry points that know nothing about an in-flight
    /// profiled run.
    #[test]
    fn builtin_profile_recording_ends_with_its_run_not_with_a_global_reset() {
        let _lock = builtin_profile::test_lock()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let recording = builtin_profile::enable();
        builtin_profile::record("run_shell", std::time::Duration::from_millis(5));
        assert!(builtin_profile::is_enabled());
        assert!(!builtin_profile::snapshot().is_empty());

        reset_thread_local_state();

        assert!(
            builtin_profile::is_enabled(),
            "an unrelated global reset must not disarm an in-flight profiled run"
        );
        assert!(
            !builtin_profile::snapshot().is_empty(),
            "an unrelated global reset must not drop totals the run still owns"
        );

        drop(recording);

        assert!(
            !builtin_profile::is_enabled(),
            "a profiled run must not leave the recorder on for the next one"
        );
        assert!(
            builtin_profile::snapshot().is_empty(),
            "builtin totals must be empty once the run's guard drops"
        );
    }

    /// The changed-path map is the authoritative source for a sub-agent's
    /// `files_written` receipt, is process-global, and is drained only at
    /// teardown — which a session that errors never reaches. A later session
    /// reusing the id would report writes it never made.
    #[test]
    fn reset_drains_session_changed_paths() {
        let session = "sess-leak";
        agent_sessions::open_or_create(Some(session.to_string())).expect("open fixture session");
        agent_sessions::record_session_changed_path(session, "/tmp/written-by-a-dead-run.txt");
        assert!(!agent_sessions::session_changed_paths(session).is_empty());
        reset_thread_local_state();
        assert!(
            agent_sessions::session_changed_paths(session).is_empty(),
            "a receipt must not inherit an abandoned session's writes"
        );
    }

    #[test]
    fn reset_drains_agent_inbox() {
        orchestration::agent_inbox::reset();
        orchestration::agent_inbox::push("sess-2660", "note", "leak", "test");
        assert!(orchestration::agent_inbox::session_count() > 0);
        reset_thread_local_state();
        assert_eq!(
            orchestration::agent_inbox::session_count(),
            0,
            "agent_inbox must be empty after reset"
        );
    }

    #[test]
    fn reset_drains_tool_call_cancellation_registry() {
        tool_call_cancellations::reset_registry();
        // Leak the guard so the entry survives until the reset runs —
        // this mirrors a dispatch abandoned mid-flight.
        let registered = tool_call_cancellations::register("sess-2660", "call-1", "tool");
        if let Some((_handle, guard)) = registered {
            std::mem::forget(guard);
        }
        assert!(tool_call_cancellations::registry_len() > 0);
        reset_thread_local_state();
        assert_eq!(
            tool_call_cancellations::registry_len(),
            0,
            "tool-call cancellation registry must be empty after reset"
        );
    }

    #[test]
    fn reset_drains_routing_policy_registry() {
        llm::routing::clear_policy_registry();
        let mut config: crate::value::DictMap = crate::value::DictMap::new();
        config.put("chain", VmValue::strings(["mock:mock"]));
        llm::routing::build_routing_policy(&config).expect("intern a routing policy");
        assert!(llm::routing::policy_registry_len() > 0);
        reset_thread_local_state();
        assert_eq!(
            llm::routing::policy_registry_len(),
            0,
            "routing policy registry must be empty after reset"
        );
    }

    #[test]
    fn reset_holds_llm_env_guard_while_wiping_llm_globals() {
        let observed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let observed_hook = std::sync::Arc::clone(&observed);
        let _hook = reset_thread_local_state_test_hooks::install_before_llm_global_reset(
            std::sync::Arc::new(move || {
                assert!(
                    matches!(
                        llm::env_lock().try_lock(),
                        Err(std::sync::TryLockError::WouldBlock)
                    ),
                    "reset_thread_local_state must hold env_guard before wiping LLM globals"
                );
                observed_hook.store(true, std::sync::atomic::Ordering::SeqCst);
            }),
        );

        reset_thread_local_state();
        assert!(
            observed.load(std::sync::atomic::Ordering::SeqCst),
            "LLM global reset hook should have run"
        );
    }
}
