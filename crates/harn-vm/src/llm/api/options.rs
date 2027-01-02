//! Option and payload types for `llm_call`: `LlmCallOptions`,
//! `LlmRequestPayload`, plus the `tool_search` / `thinking` sub-configs.

use crate::llm::providers::schema_compat::project_output_schema_for_provider;
use crate::llm_config::DataPosture;
use crate::value::VmValue;

/// Sender for streaming text deltas from an in-flight LLM call.
pub type DeltaSender = tokio::sync::mpsc::UnboundedSender<String>;

pub use harn_llm::request::{
    LlmApiMode, LlmRequestPayload, LlmRouteAlternative, LlmRouteFallback, LlmRoutePolicy,
    LlmRoutingDecision, LogprobsConfig, MirostatConfig, OutputFormat, PromptCacheTtl,
    ReasoningEffort, ReminderLifecycleEmission, ThinkingConfig, TokenBias, ToolSearchConfig,
    ToolSearchMode, ToolSearchVariant, Verbosity,
};

fn emit_reminder(reminder: &ReminderLifecycleEmission) {
    let payload = serde_json::json!({
        "session_id": &reminder.session_id,
        "turn_number": reminder.turn_number,
        "reminder_id": &reminder.reminder_id,
        "tags": &reminder.tags,
        "dedupe_key": &reminder.dedupe_key,
        "source": &reminder.source,
        "role_hint": &reminder.role_hint,
        "authority": &reminder.authority,
        "rendered_role": &reminder.rendered_role,
        "body_bytes": reminder.body_bytes,
        "rendered_bytes": reminder.rendered_bytes,
        "ttl_turns": &reminder.ttl_turns,
        "propagate": &reminder.propagate,
        "originating_agent_id": &reminder.originating_agent_id,
    });
    crate::llm::helpers::emit_reminder_lifecycle_event(
        crate::llm::helpers::REMINDER_FIRED_EVENT_KIND,
        payload,
    );

    if let Some(session_id) = reminder.session_id.as_deref().filter(|id| !id.is_empty()) {
        crate::llm::agent_runtime::emit_agent_event_sync(
            &crate::agent_events::AgentEvent::ReminderEmitted {
                session_id: session_id.to_string(),
                reminder_id: reminder.reminder_id.clone(),
                tags: reminder.tags.clone(),
                body: reminder.body.clone(),
                role_hint: reminder.role_hint.clone(),
                authority: reminder.authority.clone(),
                rendered_role: reminder.rendered_role.clone(),
                source: reminder.source.clone(),
                ttl_turns: reminder.ttl_turns,
            },
        );
    }
}

/// One applied request setting, the value it resolved to, and the
/// configuration layer that decided it.
///
/// A provider quirk costs hours when a value silently came from somewhere the
/// author did not look (a catalog default, a steer away from the requested
/// tool channel, an ambient reasoning policy). Every call records these rows
/// on its `provider_call_request` transcript event under `resolution`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ResolvedSetting {
    pub setting: &'static str,
    /// The caller's raw value, when the caller set one.
    pub requested: Option<String>,
    pub applied: String,
    /// `caller.<option>`, `catalog.<field>`, `catalog.steer`,
    /// `reasoning_policy`, `default`, or `derived`.
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// All options for an LLM API call, extracted once from user-facing args.
#[derive(Clone, Debug)]
pub struct LlmCallOptions {
    // --- Routing ---
    pub provider: String,
    pub model: String,
    /// Typed origin-to-route decision. Script-facing extraction always sets
    /// this before credential lookup; hand-built internal options may leave it
    /// absent and receive a route-local projection at the transport boundary.
    pub model_resolution: Option<crate::llm_config::ModelResolution>,
    pub api_key: String,
    pub api_mode: LlmApiMode,
    pub route_policy: LlmRoutePolicy,
    pub fallback_chain: Vec<String>,
    pub route_fallbacks: Vec<LlmRouteFallback>,
    pub routing_decision: Option<LlmRoutingDecision>,
    /// First-class routing policy handle (from `routing_policy({...})`).
    /// When set, `llm_call` dispatches the request through the
    /// failover-aware executor in [`crate::llm::routing`] instead of
    /// the single-shot `execute_llm_call` path. The `provider`/`model`
    /// fields above still hold the "first link" defaults so callers
    /// that ignore the policy (e.g. transcript builders) see a
    /// coherent placeholder.
    pub routing_policy: Option<std::sync::Arc<crate::llm::routing::RoutingPolicyConfig>>,
    /// Optional provider region override (e.g. AWS Bedrock `us-east-1`).
    /// Set from a routing-policy chain link's `region` field, or left
    /// `None` to fall back to the provider's env/profile-resolved region.
    /// Only multi-region providers (currently Bedrock) act on it; others
    /// ignore it. `None` preserves the historical env-only behaviour.
    pub region: Option<String>,

    // --- Observability ---
    /// Agent session id, when this call is driven from `run_agent_loop_internal`.
    /// Forwarded to the SSE transport so streaming native tool-call deltas
    /// (#693) can emit `AgentEvent::ToolCall` / `AgentEvent::ToolCallUpdate`
    /// against the right session even before the dispatch phase fires its
    /// own lifecycle events. `None` for raw `harness.llm.call(...)` invocations
    /// from script context — those have no agent session to attach to.
    pub session_id: Option<String>,
    /// Local transcript routing and capture policy; never provider request fields.
    pub llm_transcript_dir: Option<String>,
    pub llm_transcript_raw: Option<bool>,
    /// Semantic stage owned by an orchestration loop for this call. Raw LLM
    /// calls leave this unset so telemetry can distinguish unavailable
    /// attribution from a stage that made no calls.
    pub call_stage: Option<String>,
    /// Stable fairness identity for shared provider rate-limit admission.
    /// Defaults to `session_id`; embedding hosts may set it explicitly to
    /// group several independent sessions under one consumer budget.
    pub rate_limit_consumer_id: Option<String>,
    /// Internal routing signal: another link remains available if this link
    /// exceeds its bounded fair-admission wait.
    pub(crate) rate_limit_reroute_on_timeout: bool,
    /// Mock fixture scope this call declares (`mock_scope` in the options
    /// dict). Routes the call to a scoped fixture bucket when a mock provider
    /// serves it; ignored by real providers. `None` resolves to the default
    /// shared bucket.
    pub mock_scope: Option<String>,
    /// Simulator-only completion sentinel copied from the agent loop.
    /// Real providers ignore it.
    pub done_sentinel: Option<String>,
    /// Simulator-only completion form: `done_block`, `plain_text`, or `none`.
    pub done_sentinel_form: Option<String>,
    /// Where each resolved dispatch field (provider/model/wire_format/
    /// thinking/tool_format) came from. Populated by the pipeline resolver
    /// (via an internal `_dispatch_provenance` entry in the agent-loop options dict) and
    /// emitted verbatim into the `resolved_dispatch` transcript record so a
    /// consumer can tell an operator pin from a value silently
    /// `inherited_from_primary`. `None` for raw `harness.llm.call(...)` invocations
    /// and internal calls that no resolver annotated.
    pub dispatch_provenance: Option<crate::llm::resolved_dispatch::DispatchProvenance>,
    /// Agent-loop reminder provider configuration. Parsed for option-table
    /// visibility and transcript/replay fidelity; raw `harness.llm.call(...)` does
    /// not evaluate reminder providers.
    #[allow(dead_code)]
    pub reminders: Option<serde_json::Value>,
    /// Pending reminder lifecycle records for this call. The API layer
    /// emits them after preflight validation succeeds and before the
    /// request is served by a mock, fake, replay, or real provider.
    pub reminder_lifecycle: Vec<ReminderLifecycleEmission>,
    /// Exact message provenance captured while projection and directive
    /// placement still own those facts. Private attachment metadata is removed
    /// before provider dispatch; only this typed manifest reaches observers.
    pub message_lineage: Option<crate::llm::message_lineage::MessageLineageManifest>,

    // --- Conversation ---
    pub messages: Vec<serde_json::Value>,
    pub system: Option<String>,
    /// The assembly root selected at the script boundary. Replacement roots
    /// stay exclusive through provider-bound normalization.
    pub(crate) system_prompt_root: crate::llm::prompt::PromptRoot,
    /// Typed bill of materials for the assembled system prompt. This travels
    /// with the request and is validated immediately before transcript
    /// retention/provider dispatch.
    pub(crate) context_manifest: crate::llm::prompt::ContextAssemblyManifest,
    /// Optional short summary string prepended to the system prompt.
    /// Populated by auto-compaction at mid-loop boundaries; callers
    /// typically leave this `None`.
    pub transcript_summary: Option<String>,

    // --- Generation ---
    pub max_tokens: i64,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<i64>,
    pub logprobs: Option<LogprobsConfig>,
    pub logit_bias: Vec<TokenBias>,
    pub min_p: Option<f64>,
    pub repetition_penalty: Option<f64>,
    pub prediction: Option<String>,
    pub verbosity: Option<Verbosity>,
    pub mirostat: Option<MirostatConfig>,
    pub stop: Option<Vec<String>>,
    pub seed: Option<i64>,
    pub frequency_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    pub parallel_tool_calls: Option<bool>,
    /// Portable generation options selected by a caller, context, preset, or
    /// routing step. Catalog-owned model defaults are intentionally absent:
    /// they may mirror a provider's fixed server value without requiring a
    /// wire field. Runtime admission checks this set for every resolved route.
    pub(crate) portable_option_intent:
        std::collections::BTreeSet<crate::llm::capabilities::PortableOption>,
    /// Internal empirical-probe contract captured at option extraction. This
    /// travels with spawned transport work so async task boundaries cannot
    /// silently restore catalog shaping or bounded retries.
    pub(crate) provider_contract_probe: Option<crate::llm::capabilities::PortableOption>,

    // --- Serving tier ---
    /// Opt into the model's accelerated-serving ("fast mode") tier. Maps to
    /// the per-provider knob declared in the catalog (`speed` for Anthropic,
    /// `service_tier` for OpenAI) and bills at the premium `serving_tiers`
    /// when the provider confirms it served the request fast. Off by default;
    /// validated against the catalog at option extraction time.
    pub fast: bool,

    // --- Reasoning mode ---
    /// Opt into a non-default reasoning execution mode declared in the
    /// catalog (`reasoning_modes`), such as OpenAI's `reasoning.mode = "pro"`.
    /// `None` and `Some("standard")` both mean the provider default. Distinct
    /// from `thinking`/effort, which tunes work WITHIN a mode. Validated
    /// against the catalog at option extraction time.
    pub reasoning_mode: Option<String>,

    // --- Structured output ---
    pub output_format: OutputFormat,
    pub output_schema: Option<serde_json::Value>,
    pub output_validation: Option<String>,
    /// Abort the streaming response when partial JSON can no longer
    /// satisfy `output_schema`. Defaults to `true` when `output_schema`
    /// is present; opt out with `schema_stream_abort: false` to wait
    /// for the full malformed response (and rely on `schema_retries`
    /// to recover post-hoc).
    pub schema_stream_abort: bool,

    // --- Thinking ---
    pub thinking: ThinkingConfig,
    /// Anthropic beta features to request via the `anthropic-beta`
    /// header. Transport applies this only on Anthropic-style routes.
    pub anthropic_beta_features: Vec<String>,
    /// True when the call explicitly asks for vision or contains image blocks.
    pub vision: bool,

    // --- Tools ---
    pub tools: Option<VmValue>,
    pub native_tools: Option<Vec<serde_json::Value>>,
    /// Provider-native Responses tools that Harn does not execute locally,
    /// such as OpenAI hosted web/file/code-interpreter tools or remote MCP.
    pub provider_tools: Vec<serde_json::Value>,
    pub tool_choice: Option<serde_json::Value>,
    /// Progressive-disclosure configuration. When set, the options
    /// extractor resolves this against the active provider's capability
    /// matrix and, for native-supporting providers, prepends a
    /// `tool_search_tool_*_20251119` meta-tool to `native_tools`. For
    /// client-executed mode this carries the config forward into the
    /// agent-loop fallback. See [`ToolSearchConfig`].
    #[allow(dead_code)] // consumed by the options extractor; persisted for transcript /
    // replay fidelity and the client-executed agent loop
    pub tool_search: Option<ToolSearchConfig>,

    // --- Caching ---
    pub cache: bool,
    pub prompt_cache_ttl: Option<PromptCacheTtl>,

    /// How each request setting was decided; see [`ResolvedSetting`].
    pub(crate) resolution: Vec<ResolvedSetting>,

    // --- Transport ---
    pub timeout: Option<u64>,
    /// Per-chunk idle timeout for streaming responses (seconds).
    pub idle_timeout: Option<u64>,
    /// When true, use streaming SSE transport (token-by-token deltas).
    /// When false, use synchronous request/response. Default: true.
    pub stream: bool,

    // --- Provider-specific overrides ---
    pub provider_overrides: Option<serde_json::Value>,
    /// OpenAI Responses conversation state. When present, the provider links
    /// the request to its prior response instead of Harn replaying every turn.
    pub previous_response_id: Option<String>,
    /// OpenAI Responses persistence flag.
    pub store: Option<bool>,
    /// Requested provider retention/training posture, in provider-neutral
    /// terms. `None` resolves to the catalog's `[data_controls_policy]`
    /// default so an embedder chooses the default once, in config, instead of
    /// it being chosen by omission inside the runtime.
    pub data_controls: Option<DataPosture>,
    /// Optional destination and training ceiling supplied by the embedder.
    pub inference_boundary: Option<super::InferenceBoundary>,
    /// OpenAI Responses background execution flag.
    pub background: Option<bool>,
    /// OpenAI Responses truncation/compaction policy.
    pub truncation: Option<String>,
    /// OpenAI Responses standalone compaction endpoint flag.
    pub compact: Option<bool>,
    /// OpenAI Responses include list for provider-side metadata expansion.
    pub include: Option<Vec<String>>,
    /// OpenAI Responses limit for provider-executed tool calls.
    pub max_tool_calls: Option<i64>,

    // --- Budgets ---
    /// Optional first-class budget envelope for pre-flight cost/token checks.
    pub budget: Option<crate::llm::cost::LlmBudgetEnvelope>,

    // --- Assistant prefill ---
    /// Optional prefill string. When set, providers append a final
    /// `role: "assistant"` message with this content so the model
    /// continues from there. Cleared by the agent loop after each turn.
    /// See `llm::providers::anthropic` and `llm::providers::openai_compat`
    /// for provider-specific plumbing.
    pub prefill: Option<String>,
    /// Optional prompt-structure transform applied immediately before
    /// each provider call.
    pub structural_experiment:
        Option<crate::llm::structural_experiments::StructuralExperimentConfig>,
    /// Metadata for the transform actually applied to this call.
    pub applied_structural_experiment:
        Option<crate::llm::structural_experiments::AppliedStructuralExperiment>,
}

impl Default for LlmCallOptions {
    /// Neutral, empty options. Every construction site sets the fields it
    /// cares about and spreads the rest with `..Default::default()`, so a new
    /// field slots in here alone instead of at every hand-built call site.
    ///
    /// The one non-`Default`-derivable value is `stream: true` — the
    /// documented default transport, and what nearly every caller wants.
    /// `max_tokens: 0` is a sentinel: providers clamp it up to their own
    /// per-model floor, and the script-facing extractor overrides it with the
    /// documented `16384` default.
    fn default() -> Self {
        Self {
            provider: String::new(),
            model: String::new(),
            model_resolution: None,
            api_key: String::new(),
            api_mode: LlmApiMode::default(),
            route_policy: LlmRoutePolicy::default(),
            fallback_chain: Vec::new(),
            route_fallbacks: Vec::new(),
            routing_decision: None,
            routing_policy: None,
            region: None,
            session_id: None,
            llm_transcript_dir: None,
            llm_transcript_raw: None,
            call_stage: None,
            rate_limit_consumer_id: None,
            rate_limit_reroute_on_timeout: false,
            mock_scope: None,
            done_sentinel: None,
            done_sentinel_form: None,
            dispatch_provenance: None,
            reminders: None,
            reminder_lifecycle: Vec::new(),
            message_lineage: None,
            messages: Vec::new(),
            system: None,
            system_prompt_root: crate::llm::prompt::PromptRoot::default(),
            context_manifest: crate::llm::prompt::ContextAssemblyManifest::default(),
            transcript_summary: None,
            max_tokens: 0,
            temperature: None,
            top_p: None,
            top_k: None,
            logprobs: None,
            logit_bias: Vec::new(),
            min_p: None,
            repetition_penalty: None,
            prediction: None,
            verbosity: None,
            mirostat: None,
            stop: None,
            seed: None,
            frequency_penalty: None,
            presence_penalty: None,
            parallel_tool_calls: None,
            portable_option_intent: std::collections::BTreeSet::new(),
            provider_contract_probe: None,
            fast: false,
            reasoning_mode: None,
            output_format: OutputFormat::default(),
            output_schema: None,
            output_validation: None,
            schema_stream_abort: false,
            thinking: ThinkingConfig::default(),
            anthropic_beta_features: Vec::new(),
            vision: false,
            tools: None,
            native_tools: None,
            provider_tools: Vec::new(),
            tool_choice: None,
            tool_search: None,
            cache: false,
            resolution: Vec::new(),
            prompt_cache_ttl: None,
            timeout: None,
            idle_timeout: None,
            stream: true,
            provider_overrides: None,
            previous_response_id: None,
            store: None,
            data_controls: None,
            inference_boundary: None,
            background: None,
            truncation: None,
            compact: None,
            include: None,
            max_tool_calls: None,
            budget: None,
            prefill: None,
            structural_experiment: None,
            applied_structural_experiment: None,
        }
    }
}

/// Whole-request limit when nobody names one.
const DEFAULT_TIMEOUT_SECS: u64 = 120;
/// The same for a model server on this computer, which can take minutes to read
/// a prompt and is often slow to write.
const DEFAULT_TIMEOUT_ON_THIS_COMPUTER_SECS: u64 = 1800;

/// Resolve effective request timeout: explicit value > `HARN_LLM_TIMEOUT` env >
/// model-catalog `stream_timeout` > the default for where `provider` runs.
///
/// `stream_timeout` (fractional seconds in the model catalog) feeds the same
/// whole-request deadline every provider applies via
/// `reqwest::RequestBuilder::timeout`, which covers both the non-streaming
/// response read and the streamed body.
fn resolve_timeout(explicit: Option<u64>, provider: &str, model: &str) -> u64 {
    let env = crate::stdlib::process::session_env_var("HARN_LLM_TIMEOUT")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u64>().ok());
    explicit
        .or(env)
        .or_else(|| catalog_stream_timeout_secs(model))
        .unwrap_or_else(|| {
            if super::inference_boundary::runs_on_this_computer(provider) {
                DEFAULT_TIMEOUT_ON_THIS_COMPUTER_SECS
            } else {
                DEFAULT_TIMEOUT_SECS
            }
        })
}

/// Model-catalog `stream_timeout` (fractional seconds) for `model`, rounded
/// up to whole seconds. `None` when the model is unknown or carries no value.
fn catalog_stream_timeout_secs(model: &str) -> Option<u64> {
    crate::llm_config::model_catalog_entry(model)
        .and_then(|entry| entry.stream_timeout)
        .filter(|secs| secs.is_finite() && *secs > 0.0)
        .map(|secs| secs.ceil() as u64)
}

impl LlmCallOptions {
    /// Assign the semantic purpose once for both transcript attribution and
    /// scoped mock selection.
    pub(crate) fn set_call_role(&mut self, call_role: impl Into<String>) {
        let call_role = call_role.into();
        self.context_manifest.set_call_role(call_role.clone());
        self.mock_scope = Some(call_role);
    }

    pub(crate) fn set_call_stage(&mut self, call_stage: impl Into<String>) {
        self.call_stage = Some(call_stage.into());
    }

    pub(crate) fn set_call_attribution(
        &mut self,
        call_role: impl Into<String>,
        call_stage: impl Into<String>,
    ) {
        self.set_call_role(call_role);
        self.set_call_stage(call_stage);
    }

    pub(crate) fn resolve_timeout(&self) -> u64 {
        resolve_timeout(self.timeout, &self.provider, &self.model)
    }

    /// The posture this request will carry: the caller's when they named one,
    /// otherwise the catalog's `[data_controls_policy] default_posture`.
    pub(crate) fn resolved_data_posture(&self) -> DataPosture {
        self.data_controls
            .unwrap_or_else(crate::llm_config::data_controls_default_posture)
    }

    pub(crate) fn anthropic_beta_features_for_request(&self) -> Vec<String> {
        let caps = crate::llm::capabilities::lookup(&self.provider, &self.model);
        let mut features = caps.anthropic_beta_features;
        // Binding controls are a capability, not an unconditional opt-in:
        // final egress requests this beta only when it can apply the body field.
        features.retain(|feature| {
            feature != crate::llm::providers::anthropic::ANTHROPIC_THINKING_BINDING_BETA
        });
        for feature in &self.anthropic_beta_features {
            push_unique_anthropic_beta_feature(&mut features, feature);
        }
        if matches!(
            self.thinking,
            ThinkingConfig::Enabled { .. }
                | ThinkingConfig::Adaptive
                | ThinkingConfig::Effort {
                    level: ReasoningEffort::Minimal
                        | ReasoningEffort::Low
                        | ReasoningEffort::Medium
                        | ReasoningEffort::High
                        | ReasoningEffort::XHigh
                        | ReasoningEffort::Max,
                }
        ) && caps.interleaved_thinking_supported
        {
            push_unique_anthropic_beta_feature(
                &mut features,
                crate::llm::providers::anthropic::ANTHROPIC_INTERLEAVED_THINKING_BETA,
            );
        }
        if let Some(header) = crate::llm::serving_tiers::beta_header(&self.model, self.fast) {
            push_unique_anthropic_beta_feature(&mut features, &header);
        }
        // The `computer-use` beta is required ONLY by the provider-native
        // computer tool (`computer_20251124`, an Anthropic-typed block). The
        // universal path's plain function tool named `computer` is an ordinary
        // function schema that needs no beta — requesting it there would leak an
        // Anthropic-specific opt-in onto the provider-neutral default path and
        // fire on any unrelated host tool that happens to be named `computer`.
        // So gate strictly on the presence of the native TYPED computer tool.
        if self.request_has_native_computer_tool() {
            push_unique_anthropic_beta_feature(
                &mut features,
                crate::llm::providers::anthropic::COMPUTER_USE_BETA,
            );
        }
        features
    }

    /// Only the legacy `computer_20251124` descriptor needs this beta.
    /// The newer toolset and ordinary functions require no computer-use beta.
    /// Checks both `native_tools` and `provider_tools` so detection is
    /// order-independent with respect to the native-tool projection.
    fn request_has_native_computer_tool(&self) -> bool {
        let is_native_computer = |tool: &serde_json::Value| -> bool {
            tool.get("type")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|ty| ty == "computer_20251124")
        };
        self.native_tools
            .as_deref()
            .is_some_and(|tools| tools.iter().any(&is_native_computer))
            || self.provider_tools.iter().any(&is_native_computer)
    }
}

pub fn push_unique_anthropic_beta_feature(features: &mut Vec<String>, feature: &str) {
    if !features.iter().any(|existing| existing == feature) {
        features.push(feature.to_string());
    }
}

pub trait LlmRequestPayloadExt {
    fn aligned_message_lineage<'a>(
        &self,
        opts: &'a LlmCallOptions,
    ) -> Option<&'a crate::llm::message_lineage::MessageLineageManifest>;
    fn resolve_timeout(&self) -> u64;
    fn emit_reminder_lifecycle(&self);
}

impl LlmRequestPayloadExt for LlmRequestPayload {
    /// Return message lineage only when provider egress preserved the exact
    /// ordered message array it describes. Route-specific placement may remove,
    /// merge, rewrite, or reorder messages; byte-for-byte correspondence is the
    /// conservative proof that positional provenance still names the payload.
    fn aligned_message_lineage<'a>(
        &self,
        opts: &'a LlmCallOptions,
    ) -> Option<&'a crate::llm::message_lineage::MessageLineageManifest> {
        (self.messages == opts.messages)
            .then_some(opts.message_lineage.as_ref())
            .flatten()
    }

    fn resolve_timeout(&self) -> u64 {
        resolve_timeout(self.timeout, &self.provider, &self.model)
    }

    fn emit_reminder_lifecycle(&self) {
        for reminder in &self.reminder_lifecycle {
            emit_reminder(reminder);
        }
        crate::llm::reminder_iteration::emit_reminder_iteration_summary(&self.reminder_lifecycle);
    }
}

impl LlmCallOptions {
    /// Return the one caller-selected schema for a structured-output request.
    ///
    /// Script option parsing populates both fields from `output`, but Rust
    /// callers can construct options directly. In that case, the explicit
    /// `output_schema` is the contract; `output_format` supplies only the
    /// transport dialect and strictness. Falling back to its schema keeps
    /// hand-built modern-format requests complete.
    fn structured_output_schema(&self) -> Option<(&serde_json::Value, bool)> {
        let OutputFormat::JsonSchema { schema, strict } = &self.output_format else {
            return None;
        };
        Some((self.output_schema.as_ref().unwrap_or(schema), *strict))
    }

    /// Return the caller-selected contract for completed-response validation.
    ///
    /// [`LlmRequestPayload`] owns the weaker provider projection used on the
    /// wire and by the mid-stream viability check. Once the provider has
    /// completed the response, validation must restore every caller rule so a
    /// compatibility transform cannot silently weaken the local contract.
    pub(crate) fn caller_output_schema(&self) -> Option<&serde_json::Value> {
        self.structured_output_schema()
            .map(|(schema, _strict)| schema)
            .or(self.output_schema.as_ref())
    }

    /// Schema actually sent by the structured transport. Validation-only
    /// prompt contracts are already counted in messages and return None.
    pub(crate) fn wire_output_schema(&self) -> Option<(serde_json::Value, bool)> {
        self.structured_output_schema().map(|(schema, strict)| {
            (
                project_output_schema_for_provider(
                    &self.provider,
                    &self.model,
                    strict,
                    schema,
                    true,
                ),
                strict,
            )
        })
    }
}

impl From<&LlmCallOptions> for LlmRequestPayload {
    fn from(opts: &LlmCallOptions) -> Self {
        let (output_format, output_schema) = match opts.wire_output_schema() {
            Some((schema, strict)) => (
                OutputFormat::JsonSchema {
                    schema: schema.clone(),
                    strict,
                },
                Some(schema),
            ),
            None => (opts.output_format.clone(), opts.output_schema.clone()),
        };
        let mut payload = Self {
            reasoning_effort_source: crate::llm::effective_effort::request_source(opts),
            provider: opts.provider.clone(),
            model: opts.model.clone(),
            region: opts.region.clone(),
            api_key: opts.api_key.clone(),
            api_mode: opts.api_mode,
            messages: opts.messages.clone(),
            system: opts.system.clone(),
            max_tokens: opts.max_tokens,
            temperature: opts.temperature,
            top_p: opts.top_p,
            top_k: opts.top_k,
            logprobs: opts.logprobs,
            logit_bias: opts.logit_bias.clone(),
            min_p: opts.min_p,
            repetition_penalty: opts.repetition_penalty,
            prediction: opts.prediction.clone(),
            verbosity: opts.verbosity,
            mirostat: opts.mirostat,
            stop: opts.stop.clone(),
            seed: opts.seed,
            frequency_penalty: opts.frequency_penalty,
            presence_penalty: opts.presence_penalty,
            parallel_tool_calls: opts.parallel_tool_calls,
            provider_contract_probe: opts.provider_contract_probe,
            portable_option_intent: opts.portable_option_intent.clone(),
            fast: opts.fast,
            reasoning_mode: opts.reasoning_mode.clone(),
            output_format,
            output_schema,
            schema_stream_abort: opts.schema_stream_abort,
            thinking: opts.thinking.clone(),
            anthropic_beta_features: opts.anthropic_beta_features_for_request(),
            vision: opts.vision,
            native_tools: opts.native_tools.clone(),
            provider_tools: opts.provider_tools.clone(),
            tool_choice: opts.tool_choice.clone(),
            cache: opts.cache,
            prompt_cache_ttl: opts.prompt_cache_ttl,
            timeout: opts.timeout,
            idle_timeout: opts.idle_timeout,
            stream: opts.stream,
            provider_overrides: opts.provider_overrides.clone(),
            previous_response_id: opts.previous_response_id.clone(),
            store: opts.store,
            data_controls: opts.resolved_data_posture(),
            inference_boundary: opts.inference_boundary,
            background: opts.background,
            truncation: opts.truncation.clone(),
            compact: opts.compact,
            include: opts.include.clone(),
            max_tool_calls: opts.max_tool_calls,
            prefill: opts.prefill.clone(),
            session_id: opts.session_id.clone(),
            reminder_lifecycle: opts.reminder_lifecycle.clone(),
            cli_llm_mock_scope: crate::llm::mock::current_cli_llm_mock_scope(),
            mock_scope: opts.mock_scope.clone(),
            done_sentinel: opts.done_sentinel.clone(),
            done_sentinel_form: opts.done_sentinel_form.clone(),
        };
        // Defang reads the durable `_harn` facts, so it runs before they are stripped.
        super::tool_result_provenance::defang_tool_result_directives(&mut payload.messages);
        strip_harn_owned_message_metadata(&mut payload.messages);
        if opts.system_prompt_root == crate::llm::prompt::PromptRoot::Replacement {
            // A replacement is the entire system channel. Drop every
            // system/developer conversation contributor before route-specific
            // placement can keep it inline, hoist it, or fold it into a user
            // reminder. Provider thinking directives are likewise additive
            // and therefore intentionally suppressed.
            crate::llm::system_placement::suppress_payload_system_messages(&mut payload);
        } else {
            apply_thinking_disable_directive(&mut payload);
            // Rewrite interleaved system/developer messages to the form this route
            // accepts (native directive, inline, or folded `<system-reminder>`),
            // so a mid-conversation operator instruction is portable instead of a
            // per-provider footgun. Runs at the egress boundary only — the
            // persisted transcript keeps the original roles.
            crate::llm::system_placement::normalize_payload_system_messages(&mut payload);
        }
        // Last, so the pairing it guarantees survives every rewrite above:
        // every provider dialect lowers an already-valid tool-call history.
        payload.messages = crate::llm::tool_call_history::repair_tool_call_history(std::mem::take(
            &mut payload.messages,
        ));
        crate::run_tape::workspace::project_request(&mut payload);
        payload
    }
}

/// `_harn` belongs to the durable execution transcript, not to a provider's
/// message schema. Project it away exactly once at the provider request
/// boundary so admission and transport inspect the same normalized messages
/// while the source transcript remains intact for audit and replay.
fn strip_harn_owned_message_metadata(messages: &mut [serde_json::Value]) {
    for message in messages {
        if let Some(fields) = message.as_object_mut() {
            fields.remove("_harn");
        }
    }
}

/// When the resolved capabilities for `(provider, model)` declare a
/// `thinking_disable_directive` (e.g. `/no_think` for Qwen3 chat
/// templates) and the requested `thinking` mode is `Disabled`, prepend
/// the directive to the system message. This lets script authors write
/// `thinking: false` once and have it work uniformly across providers
/// without learning per-template prompt directives.
///
/// Idempotent: if the directive (as the first non-blank token of the
/// system message) is already present, no change is made.
fn apply_thinking_disable_directive(payload: &mut LlmRequestPayload) {
    if !payload.thinking.is_disabled() {
        return;
    }
    let caps = crate::llm::managed_supply::capabilities_for(&payload.provider, &payload.model);
    let Some(directive) = caps.thinking_disable_directive.as_deref() else {
        return;
    };
    let directive = directive.trim();
    if directive.is_empty() {
        return;
    }

    let already_present = payload
        .system
        .as_deref()
        .map(|sys| sys.trim_start().starts_with(directive))
        .unwrap_or(false);
    if already_present {
        return;
    }

    let new_system = match payload.system.as_deref().filter(|s| !s.is_empty()) {
        Some(existing) => format!("{directive}\n{existing}"),
        None => directive.to_string(),
    };
    payload.system = Some(new_system);
}

#[cfg(test)]
pub(crate) fn base_opts(provider: &str) -> LlmCallOptions {
    // A populated carry-through fixture: every field below is set to a
    // deliberately non-neutral value so payload-round-trip tests can prove it
    // survives `From<&LlmCallOptions>`. Fields that equal `default()` (routing,
    // observability, `thinking: Disabled`, `schema_stream_abort: false`,
    // `stream: true`, the Responses knobs) are spread in — a new field defaults
    // here instead of forcing an edit to this fixture and every sibling.
    LlmCallOptions {
        provider: provider.to_string(),
        model: "test-model".to_string(),
        messages: vec![serde_json::json!({"role": "user", "content": "hello"})],
        transcript_summary: Some("summary".to_string()),
        max_tokens: 64,
        temperature: Some(0.2),
        top_p: Some(0.8),
        top_k: Some(40),
        stop: Some(vec!["STOP".to_string()]),
        seed: Some(7),
        frequency_penalty: Some(0.1),
        presence_penalty: Some(0.2),
        output_format: OutputFormat::JsonSchema {
            schema: serde_json::json!({"type": "object"}),
            strict: true,
        },
        output_schema: Some(serde_json::json!({"type": "object"})),
        output_validation: Some("error".to_string()),
        tools: Some(VmValue::string("vm-local-tools")),
        native_tools: Some(vec![
            serde_json::json!({"type": "function", "function": {"name": "tool"}}),
        ]),
        tool_choice: Some(serde_json::json!({
            "type": "function",
            "function": {"name": "tool"}
        })),
        cache: true,
        timeout: Some(5),
        provider_overrides: Some(serde_json::json!({"custom_flag": true})),
        ..LlmCallOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        base_opts, catalog_stream_timeout_secs, resolve_timeout, LlmRequestPayload, ThinkingConfig,
    };
    use crate::llm::test_env::ScopedEnvVar;

    fn assert_send<T: Send>() {}

    #[test]
    fn computer_use_beta_requested_only_for_native_computer_tool() {
        let beta = crate::llm::providers::anthropic::COMPUTER_USE_BETA;

        // No computer tool in the surface -> beta absent.
        let mut opts = base_opts("anthropic");
        opts.model = "claude-opus-4-8".to_string();
        opts.thinking = ThinkingConfig::Disabled;
        assert!(
            !opts
                .anthropic_beta_features_for_request()
                .contains(&beta.to_string()),
            "beta must be absent without a computer tool"
        );

        // A plain function-schema `computer` tool is the provider-NEUTRAL
        // universal path — it needs no Anthropic beta, and requesting one would
        // leak an Anthropic-specific opt-in onto every route (and fire on any
        // unrelated tool merely named `computer`). The beta must stay absent.
        opts.native_tools = Some(vec![serde_json::json!({
            "type": "function",
            "function": {"name": "computer"}
        })]);
        assert!(
            !opts
                .anthropic_beta_features_for_request()
                .contains(&beta.to_string()),
            "a plain function `computer` tool must NOT request the Anthropic beta"
        );

        // The projected native Anthropic computer tool (a `computer_*` typed
        // block in provider_tools) is what actually needs — and triggers — the
        // beta, order-independently.
        opts.native_tools = Some(vec![serde_json::json!({
            "type": "function",
            "function": {"name": "read_file"}
        })]);
        opts.provider_tools = vec![serde_json::json!({
            "type": "computer_20251124",
            "name": "computer"
        })];
        assert!(
            opts.anthropic_beta_features_for_request()
                .contains(&beta.to_string()),
            "beta must be requested when the native computer tool is projected"
        );
        opts.provider_tools = vec![serde_json::json!({
            "type": "computer_toolset_20260801"
        })];
        assert!(!opts
            .anthropic_beta_features_for_request()
            .contains(&beta.to_string()));
    }

    #[test]
    fn resolve_timeout_takes_the_first_named_limit_then_the_default_for_the_server() {
        let _here = ScopedEnvVar::set("OLLAMA_HOST", "http://127.0.0.1:11434");
        let _env = ScopedEnvVar::remove("HARN_LLM_TIMEOUT");
        let mut overlay = crate::llm_config::ProvidersConfig::default();
        let model: crate::llm_config::ModelDef = toml::from_str(
            "name = \"Slow\"\nprovider = \"ollama\"\ncontext_window = 8192\nstream_timeout = 300\n",
        )
        .expect("model def parses");
        overlay.models.insert("slow-model".to_string(), model);
        crate::llm_config::set_user_overrides(Some(overlay));

        let unknown = "model-that-does-not-exist-xyz";
        assert_eq!(resolve_timeout(None, "ollama", unknown), 1800);
        assert_eq!(resolve_timeout(None, "openai", unknown), 120);
        assert_eq!(resolve_timeout(None, "ollama", "slow-model"), 300);
        {
            let _env = ScopedEnvVar::set("HARN_LLM_TIMEOUT", "60");
            assert_eq!(resolve_timeout(None, "ollama", "slow-model"), 60);
            assert_eq!(resolve_timeout(Some(7), "ollama", "slow-model"), 7);
        }
        let _elsewhere = ScopedEnvVar::set("OLLAMA_HOST", "https://models.example.com");
        assert_eq!(resolve_timeout(None, "ollama", unknown), 120);

        crate::llm_config::clear_user_overrides();
    }

    #[test]
    fn catalog_stream_timeout_resolves_from_model_catalog_overlay() {
        crate::llm_config::set_user_overrides(None);
        let mut overlay = crate::llm_config::ProvidersConfig::default();
        let model: crate::llm_config::ModelDef = toml::from_str(
            "name = \"Acme Slow\"\nprovider = \"acme\"\ncontext_window = 8192\nstream_timeout = 330.5\n",
        )
        .expect("model def parses");
        overlay.models.insert("acme/slow-model".to_string(), model);
        crate::llm_config::set_user_overrides(Some(overlay));

        assert_eq!(catalog_stream_timeout_secs("acme/slow-model"), Some(331));

        crate::llm_config::clear_user_overrides();
    }

    #[test]
    fn catalog_stream_timeout_absent_for_unknown_model() {
        assert_eq!(
            catalog_stream_timeout_secs("model-that-does-not-exist-xyz"),
            None
        );
    }

    /// Regression for the streaming overall-budget bug: when a caller leaves
    /// `opts.timeout` unset and relies on `HARN_LLM_TIMEOUT` (as the Burin eval
    /// runner does), the resolved whole-request deadline the streaming path
    /// bounds itself with must be the env value — NOT the old 30-minute (1800s)
    /// fallback that `opts.timeout.unwrap_or(30 * 60)` silently used.
    #[test]
    fn stream_overall_budget_resolves_env_not_thirty_minute_default() {
        let _env = ScopedEnvVar::set("HARN_LLM_TIMEOUT", "150");
        let mut opts = base_opts("fireworks");
        // Caller relies on the env, not an explicit per-call timeout.
        opts.timeout = None;
        // Unknown model -> no catalog `stream_timeout`, so env alone decides.
        opts.model = "model-that-does-not-exist-xyz".to_string();

        let resolved = opts.resolve_timeout();
        assert_eq!(
            resolved, 150,
            "streaming overall budget must follow HARN_LLM_TIMEOUT, not the 1800s default"
        );
        assert_ne!(
            resolved, 1800,
            "resolved deadline must never fall back to the old 30-minute stream budget"
        );
    }

    #[test]
    fn timeout_env_follows_the_session_environment_policy() {
        use crate::security::{
            EnvironmentPolicyKind, GrantSourceSpec, GrantSpec, SessionEnvironment,
        };

        let _env = ScopedEnvVar::set("HARN_LLM_TIMEOUT", "150");
        crate::stdlib::process::set_session_environment(Some(SessionEnvironment::isolated()));
        assert_eq!(
            resolve_timeout(None, "openai", "model-that-does-not-exist-xyz"),
            120,
            "isolated sessions must not read the launcher's timeout"
        );

        let granted = SessionEnvironment::launch(
            EnvironmentPolicyKind::Granted,
            vec![GrantSpec {
                name: "request_timeout".to_string(),
                source: GrantSourceSpec::Env {
                    var: "HARN_LLM_TIMEOUT".to_string(),
                },
                expose_as_env: Some("HARN_LLM_TIMEOUT".to_string()),
                for_command: None,
                expose_to: Default::default(),
            }],
            &|name| std::env::var(name).ok(),
        )
        .unwrap();
        crate::stdlib::process::set_session_environment(Some(granted));
        assert_eq!(
            resolve_timeout(None, "openai", "model-that-does-not-exist-xyz"),
            150
        );
        crate::stdlib::process::set_session_environment(None);
    }

    #[test]
    fn request_payload_is_send_safe_and_drops_vm_local_fields() {
        let payload = LlmRequestPayload::from(&base_opts("openai"));
        assert_send::<LlmRequestPayload>();
        assert_eq!(payload.provider, "openai");
        assert_eq!(payload.model, "test-model");
        assert!(payload.native_tools.is_some());
        assert!(payload.tool_choice.is_some());
        assert_eq!(
            payload.provider_overrides,
            Some(serde_json::json!({"custom_flag": true}))
        );
    }

    #[test]
    fn thinking_disable_directive_prepended_for_qwen3_when_disabled() {
        let mut opts = base_opts("ollama");
        opts.model = "qwen3.5:30b".to_string();
        opts.system = Some("you are an agent.".to_string());
        opts.thinking = ThinkingConfig::Disabled;
        let payload = LlmRequestPayload::from(&opts);
        assert_eq!(
            payload.system.as_deref(),
            Some("/no_think\nyou are an agent."),
            "Qwen3-on-Ollama with thinking: false should auto-prepend /no_think to system",
        );
    }

    #[test]
    fn thinking_disable_directive_skipped_when_thinking_enabled() {
        let mut opts = base_opts("ollama");
        opts.model = "qwen3.5:30b".to_string();
        opts.system = Some("you are an agent.".to_string());
        opts.thinking = ThinkingConfig::Enabled {
            budget_tokens: None,
        };
        let payload = LlmRequestPayload::from(&opts);
        assert_eq!(payload.system.as_deref(), Some("you are an agent."));
    }

    #[test]
    fn thinking_disable_directive_idempotent_when_already_present() {
        let mut opts = base_opts("ollama");
        opts.model = "qwen3.5:30b".to_string();
        opts.system = Some("/no_think\nyou are an agent.".to_string());
        opts.thinking = ThinkingConfig::Disabled;
        let payload = LlmRequestPayload::from(&opts);
        assert_eq!(
            payload.system.as_deref(),
            Some("/no_think\nyou are an agent."),
            "Should not double-prepend /no_think when already at the head of system",
        );
    }

    #[test]
    fn thinking_disable_directive_creates_system_when_none() {
        let mut opts = base_opts("ollama");
        opts.model = "qwen3.5:30b".to_string();
        opts.system = None;
        opts.thinking = ThinkingConfig::Disabled;
        let payload = LlmRequestPayload::from(&opts);
        assert_eq!(payload.system.as_deref(), Some("/no_think"));
    }

    #[test]
    fn thinking_disable_directive_noop_for_provider_without_capability() {
        let mut opts = base_opts("anthropic");
        opts.model = "claude-haiku-4-7".to_string();
        opts.system = Some("you are an agent.".to_string());
        opts.thinking = ThinkingConfig::Disabled;
        let payload = LlmRequestPayload::from(&opts);
        assert_eq!(
            payload.system.as_deref(),
            Some("you are an agent."),
            "Anthropic has no thinking_disable_directive — system should be untouched",
        );
    }
}
