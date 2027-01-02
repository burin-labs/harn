//! Production run tape and branch replay.
//!
//! A run tape is the testbench [`EventTape`] format recorded from a real run:
//! every model call (request digest, full request at `recording: full`, and
//! the response), every agent tool dispatch (outcome plus the files it
//! changed), and the host reads the testbench axes already record. One tape
//! per process: the recorder is process-scoped so provider calls that run on
//! a worker thread land on it too.
//!
//! A branch re-runs the program against a tape. The first `live_after_calls`
//! model calls are served from the recording and verified: each request must
//! digest to the recorded one, or the branch fails closed and never goes live.
//! Tool calls named by a served response return their recorded result and
//! re-apply their recorded file effects, so the workspace evolves exactly as
//! it did and nothing in the prefix re-executes. Any other effect in the
//! prefix is served from the tape or refused (see `prefix`). From call
//! `live_after_calls + 1` everything is live.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};

use crate::llm::api::{LlmRequestPayload, LlmResult};
use crate::testbench::tape::{
    CommandEffect, EventTape, TapeHeader, TapePayload, TapeRecordKind, TapeRecorder,
    TranscriptChange,
};

/// File name of the tape inside a run's tape directory; the CAS sidecar is
/// `run.tape.cas/` beside it.
pub const TAPE_FILE_NAME: &str = "run.tape";

#[path = "run_tape_summary.rs"]
mod summary;
pub use summary::{summarize_run_tape, RecordedModelCall, RecordedToolCall, RunTapeSummary};

#[path = "run_tape_preflight.rs"]
mod preflight;
pub use preflight::{
    preflight_prefix_calls, PrefixEffectAction, PrefixEffectCall, PrefixEffectDecision,
    PrefixEffectPreflight,
};

/// How much of a run the tape keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingLevel {
    /// Full requests, responses, tool outcomes and file effects: branchable.
    #[default]
    Full,
    /// Digests, tokens and timing only. Readable, not branchable.
    Metadata,
    /// No tape.
    Off,
}

impl RecordingLevel {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "full" => Ok(Self::Full),
            "metadata" => Ok(Self::Metadata),
            "off" => Ok(Self::Off),
            other => Err(format!(
                "recording must be full, metadata, or off; got `{other}`"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Metadata => "metadata",
            Self::Off => "off",
        }
    }
}

struct ProcessTape {
    recorder: Arc<TapeRecorder>,
    level: RecordingLevel,
    workspace: Option<TapeWorkspace>,
    next_llm_call: AtomicU64,
    store_mutations: AtomicU64,
    reminder_mutations: AtomicU64,
    prompts: Mutex<prompts::PromptLedger>,
    dispatches: overlap::Dispatches,
}

impl ProcessTape {
    fn workspace_root(&self) -> Option<&Path> {
        self.workspace
            .as_ref()
            .map(|workspace| workspace.root.as_path())
    }
}

/// The workspace a run's tool calls change, and the observer that sees each
/// call's file effects. One value, so a tape cannot claim a workspace whose
/// effects nothing recorded.
pub struct TapeWorkspace {
    pub root: PathBuf,
    pub observer: Box<dyn ToolEffectObserver>,
    /// Host-owned durable state outside the workspace, protected during replay.
    pub state_roots: Vec<PathBuf>,
}

/// How a production run tape was recorded, in its header. A branch reads
/// this, not the argv, to decide whether it may replay the tape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTapeHeader {
    pub recording: RecordingLevel,
    /// True when a workspace effect observer recorded each tool call's file
    /// changes. Without it a served tool call cannot restore the workspace.
    pub effects_observed: bool,
    /// Canonical durable state roots the recording ran against. A branch
    /// remaps writes inside them under its own state root.
    #[serde(default)]
    pub state_roots: Vec<PathBuf>,
    /// The recorded run's canonical workspace.
    #[serde(default)]
    pub workspace_root: Option<PathBuf>,
    /// Alternate recorded spellings, resolved only at physical I/O boundaries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_aliases: Vec<PathBuf>,
    /// Earlier workspace roots, oldest first. A recorded branch retains these
    /// names so descendants can relocate unchanged source and served data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspace_ancestors: Vec<PathBuf>,
    /// Physical source locations retained by a recorded branch. Their oldest
    /// roots remain logical names when the package moves again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_workspaces: Vec<RecordedSourceRoot>,
}

static PROCESS_TAPE: RwLock<Option<Arc<ProcessTape>>> = RwLock::new(None);
/// Mirrors "a `recording: full` tape is active", so dispatch hot paths check
/// one atomic instead of taking the tape lock.
static RECORDING_FULL: AtomicBool = AtomicBool::new(false);

fn process_tape() -> Option<Arc<ProcessTape>> {
    PROCESS_TAPE
        .read()
        .expect("run tape lock poisoned")
        .as_ref()
        .cloned()
}

/// The process run tape's recorder, consulted by
/// [`crate::testbench::tape::active_recorder`] when no thread-local testbench
/// recorder is installed.
pub fn process_recorder() -> Option<Arc<TapeRecorder>> {
    process_tape()
        .filter(|tape| tape.level == RecordingLevel::Full)
        .map(|tape| tape.recorder.clone())
}

/// Ends recording when dropped and reports any write failure.
pub struct RunTapeGuard {
    recorder: Arc<TapeRecorder>,
    path: PathBuf,
}

impl RunTapeGuard {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The first write failure, if any. A tape with one is incomplete.
    pub fn error(&self) -> Option<String> {
        self.recorder.sink_error()
    }
}

impl Drop for RunTapeGuard {
    fn drop(&mut self) {
        let mut slot = PROCESS_TAPE.write().expect("run tape lock poisoned");
        if slot
            .as_ref()
            .is_some_and(|tape| Arc::ptr_eq(&tape.recorder, &self.recorder))
        {
            *slot = None;
            RECORDING_FULL.store(false, Ordering::Release);
        }
    }
}

/// Start recording this process's run into `dir/run.tape`. Returns `None` for
/// [`RecordingLevel::Off`]. Without a `workspace` tool results are recorded
/// but their file effects are not, so the tape can be read but not branched.
pub fn start_recording(
    dir: &Path,
    level: RecordingLevel,
    workspace: Option<TapeWorkspace>,
) -> Result<Option<RunTapeGuard>, String> {
    if level == RecordingLevel::Off {
        return Ok(None);
    }
    let path = dir.join(TAPE_FILE_NAME);
    let mut header =
        TapeHeader::current(Some(crate::stdlib::clock::now_wall_ms()), None, Vec::new());
    header.version = crate::testbench::tape::TAPE_FORMAT_VERSION;
    let recorded = workspace::recording_workspace(workspace.as_ref())?;
    let workspace::RecordedWorkspace {
        root: workspace_root,
        aliases: workspace_aliases,
        ancestors: workspace_ancestors,
    } = recorded;
    header.run = Some(RunTapeHeader {
        recording: level,
        effects_observed: workspace.is_some(),
        state_roots: workspace_root.as_deref().map_or_else(Vec::new, |root| {
            host_state_roots(root)
                .into_iter()
                .chain(
                    workspace
                        .iter()
                        .flat_map(|workspace| workspace.state_roots.iter().cloned()),
                )
                .map(|path| {
                    crate::workspace_path::canonicalize_existing_ancestor(&path).unwrap_or(path)
                })
                .collect()
        }),
        workspace_root,
        workspace_aliases,
        workspace_ancestors,
        source_workspaces: scope::state_branch()
            .map(|branch| branch.sources().recording().to_vec())
            .unwrap_or_default(),
    });
    let mut slot = PROCESS_TAPE.write().expect("run tape lock poisoned");
    if slot.is_some() {
        return Err("a run tape is already recording in this process".to_string());
    }
    let recorder = Arc::new(TapeRecorder::streaming(&path, header)?);
    RECORDING_FULL.store(level == RecordingLevel::Full, Ordering::Release);
    *slot = Some(Arc::new(ProcessTape {
        recorder: recorder.clone(),
        level,
        workspace,
        next_llm_call: AtomicU64::new(0),
        store_mutations: AtomicU64::new(0),
        reminder_mutations: AtomicU64::new(0),
        prompts: Mutex::default(),
        dispatches: overlap::Dispatches::default(),
    }));
    Ok(Some(RunTapeGuard { recorder, path }))
}

/// Record one prompt asset render and return its content identity. Renders
/// reach the tape only at `recording: full`; the id is computed regardless so
/// the live debugger registry shares it.
pub(crate) fn record_prompt_render(
    template_uri: &str,
    rendered: &str,
    spans: &[crate::stdlib::template::PromptSourceSpan],
) -> String {
    let render_id = prompts::render_id(template_uri, rendered, spans);
    if let Some(tape) = process_tape().filter(|tape| tape.level == RecordingLevel::Full) {
        tape.prompts.lock().expect("prompt ledger poisoned").record(
            &tape.recorder,
            &render_id,
            template_uri,
            rendered,
            spans,
        );
    }
    render_id
}

/// The model calls (1-based) whose request contained this render.
pub(crate) fn render_consumers(render_id: &str) -> Vec<u64> {
    process_tape().map_or_else(Vec::new, |tape| {
        tape.prompts
            .lock()
            .expect("prompt ledger poisoned")
            .consumers(render_id)
    })
}

// ---------------------------------------------------------------------------
// Request surface
// ---------------------------------------------------------------------------

/// Request fields the digest leaves out, each because it legitimately
/// differs between two runs that ask the model the same thing:
/// - `api_key`: a credential, which must never reach a tape;
/// - `session_id`: minted per run by the host.
const REQUEST_DIGEST_DENYLIST: &[&str] = &["api_key", "session_id"];

/// Payload fields serde skips that the digest still covers, because each
/// shapes what the provider is sent or what the simulator answers.
pub(crate) const REQUEST_DIGEST_UNSERIALIZED: &[&str] = &[
    "reasoning_effort_source",
    "provider_contract_probe",
    "portable_option_intent",
    "inference_boundary",
    "mock_scope",
    "done_sentinel",
    "done_sentinel_form",
];

/// Payload fields serde skips that the digest leaves out, each never sent:
/// - `reminder_lifecycle`: telemetry emitted after the call;
/// - `cli_llm_mock_scope`: a process-local mock scope id.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the digest's exclusion record, checked by a test")
)]
pub(crate) const REQUEST_DIGEST_UNSERIALIZED_EXCLUDED: &[&str] =
    &["reminder_lifecycle", "cli_llm_mock_scope"];

/// The request a model call's digest covers: every field the payload
/// serializes minus [`REQUEST_DIGEST_DENYLIST`], plus
/// [`REQUEST_DIGEST_UNSERIALIZED`]. The one definition of "the same request"
/// that recording writes, the fidelity oracle compares and branch
/// verification checks. A test fails when a skipped field is in neither list.
fn request_surface(request: &LlmRequestPayload) -> serde_json::Map<String, serde_json::Value> {
    let mut whole = match serde_json::to_value(request) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    };
    for key in REQUEST_DIGEST_DENYLIST {
        whole.remove(*key);
    }
    let unserialized = [
        serde_json::json!(request.reasoning_effort_source),
        serde_json::json!(request.provider_contract_probe),
        serde_json::json!(request.portable_option_intent),
        serde_json::json!(request.inference_boundary),
        serde_json::json!(request.mock_scope),
        serde_json::json!(request.done_sentinel),
        serde_json::json!(request.done_sentinel_form),
    ];
    for (key, value) in REQUEST_DIGEST_UNSERIALIZED.iter().zip(unserialized) {
        whole.insert((*key).to_string(), value);
    }
    whole
}

fn surface_digest(surface: &serde_json::Map<String, serde_json::Value>) -> String {
    crate::testbench::tape::replay_digest(&serde_json::Value::Object(surface.clone()))
}

fn redact_tape_json(value: &mut serde_json::Value) -> bool {
    let original = value.clone();
    crate::redact::current_policy().redact_json_in_place(value);
    let changed = *value != original;
    if changed {
        record_payload_redaction();
    }
    changed
}

fn record_payload_redaction() {
    if let Some(tape) = process_tape() {
        tape.recorder
            .note_redaction(crate::testbench::tape::RedactionReplay::StablePlaceholder);
    }
}

pub(super) fn redacted_tape_text(value: &str) -> String {
    let redacted = crate::redact::current_policy().redact_string(value);
    if redacted != value {
        record_payload_redaction();
    }
    redacted.into_owned()
}

/// Record one completed model call on the active tape, if any.
pub(crate) fn record_llm_call(request: &LlmRequestPayload, result: &LlmResult) {
    // A metadata tape is not an axis recorder, so look it up directly.
    let Some(recorder) = crate::testbench::tape::active_recorder()
        .or_else(|| process_tape().map(|tape| tape.recorder.clone()))
    else {
        return;
    };
    let tape = process_tape().filter(|tape| Arc::ptr_eq(&tape.recorder, &recorder));
    let level = tape
        .as_ref()
        .map_or(RecordingLevel::Full, |tape| tape.level);
    let call_index = tape
        .as_ref()
        .map(|tape| tape.next_llm_call.fetch_add(1, Ordering::SeqCst) + 1);
    let surface = request_surface(request);
    let request_digest = surface_digest(&surface);
    // A testbench tape is always full, so a digest mismatch can name its field.
    let full = level == RecordingLevel::Full;
    let recording_surface = if full {
        let mut value = serde_json::Value::Object(surface);
        redact_tape_json(&mut value);
        match value {
            serde_json::Value::Object(surface) => surface,
            _ => unreachable!("redacting an object preserves its outer shape"),
        }
    } else {
        surface
    };
    let attribution = match (&tape, call_index) {
        (Some(tape), Some(index)) if full => Some(
            tape.prompts
                .lock()
                .expect("prompt ledger poisoned")
                .attribute(&recording_surface, index),
        ),
        _ => None,
    };
    let (request_payload, messages) = if full {
        let mut whole = recording_surface;
        let messages = match whole.remove("messages") {
            Some(serde_json::Value::Array(messages)) => messages
                .iter()
                .map(|message| {
                    // A run tape shares repeated prefixes through its store; a
                    // testbench tape keeps small messages inline.
                    let bytes = serde_json::to_vec(message).unwrap_or_default();
                    if tape.is_some() {
                        recorder.payload_cas(bytes)
                    } else {
                        recorder.payload_from_bytes(bytes)
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        let request = recorder.payload_from_bytes(
            serde_json::to_vec(&serde_json::Value::Object(whole)).unwrap_or_default(),
        );
        (Some(request), messages)
    } else {
        (None, Vec::new())
    };
    let response_bytes = if level == RecordingLevel::Metadata {
        serde_json::to_vec(&serde_json::json!({
            "model": result.model,
            "input_tokens": result.input_tokens,
            "output_tokens": result.output_tokens,
            "stop_reason": result.stop_reason,
        }))
        .unwrap_or_default()
    } else {
        serde_json::to_vec(result).unwrap_or_default()
    };
    let response = recorder.payload_from_bytes(response_bytes);
    recorder.record(TapeRecordKind::LlmCall {
        request_digest,
        response,
        call_index,
        request: request_payload,
        messages,
        attribution,
    });
}

// ---------------------------------------------------------------------------
// Tool calls and file effects
// ---------------------------------------------------------------------------

/// What a tool call changed on disk, as an attribution scan sees it.
#[derive(Debug, Default)]
pub struct EffectScan {
    /// Root-relative path to post-call bytes; `None` is a deletion.
    pub changes: Vec<(String, Option<Vec<u8>>)>,
    /// True when the scan could not see some path, so the effect set may be
    /// missing changes.
    pub incomplete: bool,
}

/// Observes the files one tool call changes. Implemented by `harn-hostlib`'s
/// workspace checkpoint scanner, the one owner of attribution scans.
pub trait ToolEffectObserver: Send + Sync {
    fn begin(&self, root: &Path, call_id: &str);
    fn end(&self, root: &Path, call_id: &str) -> EffectScan;
}

/// What one agent tool dispatch returned to the agent loop, after policy,
/// approval, hooks and execution: the value a branch hands back in their
/// place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordedToolResult {
    Ok { value: serde_json::Value },
    Categorized { message: String, category: String },
    Thrown { message: String },
    ThrownValue { value: serde_json::Value },
    Runtime { message: String },
}

#[path = "run_tape_recording.rs"]
mod recording;
pub(crate) use recording::{
    args_digest, begin_tool_call, capture_transcript_changes, finish_tool_call,
    note_store_mutation, ToolCallRecording,
};

// ---------------------------------------------------------------------------
// Branch replay
// ---------------------------------------------------------------------------

pub use harn_vm_core::replay_workspace::ReplayWorkspaceLocation;

/// Where a branch replays from and where its workspace lives.
#[derive(Clone, Debug)]
pub struct BranchPlan {
    /// The recorded run, loaded from wherever it is stored. Verification
    /// needs only these bytes, never the place that recorded them.
    pub tape: EventTape,
    /// Model calls served from the recording before the branch goes live.
    /// Zero verifies the pre-inference operations, then runs the first call live.
    pub live_after_calls: u64,
    /// The branch's workspace, a copy of the recorded run's starting tree.
    /// Served tool calls re-apply their file effects here.
    pub workspace: ReplayWorkspaceLocation,
    /// Where the branch keeps its durable state: runtime store, session store
    /// and event log. It must be absent or empty, so a branch never writes
    /// into the recording's state; the prefix rebuilds it by replaying.
    pub state_root: PathBuf,
    /// The host's durable roots for this execution, remapped into `state_root`.
    pub host_state_roots: Vec<PathBuf>,
    /// Literal source edits, each with explicit origin or mid-run activation.
    pub prompt_edits: Vec<PromptSourceEdit>,
}

/// The first point where a branch's prefix stopped matching its recording.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct BranchDivergence {
    /// 1-based model call: the one the prefix was about to serve, or for a
    /// tool call the one that requested it.
    pub call: u64,
    pub what: String,
    pub detail: String,
}

impl BranchDivergence {
    fn new(call: u64, what: &str, detail: String) -> Self {
        let policy = crate::redact::current_policy();
        Self {
            call,
            what: policy.redact_string(what).into_owned(),
            detail: policy.redact_string(&detail).into_owned(),
        }
    }
}

/// Progress of the active branch, for hosts and receipts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct BranchReport {
    /// Source edits prepared for rendering; this is not model-request attribution.
    pub prompt_edits: Vec<PromptEditReport>,
    pub live_after_calls: u64,
    pub served_calls: u64,
    pub served_tool_calls: u64,
    pub applied_file_effects: u64,
    /// Clock, random, env and workspace-location reads answered from the recording.
    pub served_reads: u64,
    pub live_calls: u64,
    /// Prefix cache reads of keys the recording never read, answered live.
    pub live_cache_reads: u64,
    /// Durable writes the live tail made outside the branch's state, by writer
    /// and path. The prefix refuses them.
    pub external_state_writes: Vec<String>,
    pub divergence: Option<BranchDivergence>,
}

struct RecordedCall {
    digest: String,
    surface: Option<serde_json::Map<String, serde_json::Value>>,
    result: LlmResult,
}

struct RecordedTool {
    tool: String,
    args_digest: String,
    outcome: Option<RecordedToolResult>,
    effects: Vec<(String, Option<Vec<u8>>)>,
    unservable: Option<String>,
    transcript_changes: Vec<TranscriptChange>,
    store_changes: Vec<crate::store::StoreChange>,
    command_effect: CommandEffect,
}

struct PrefixTool {
    call_id: String,
    recorded: RecordedTool,
    used: bool,
}

type RecordedLookups =
    BTreeMap<(u64, String, String), std::collections::VecDeque<Option<serde_json::Value>>>;

struct BranchState {
    prompt_edits: prompt_edits::PromptEdits,
    calls: Vec<RecordedCall>,
    /// Prefix tool calls by how many model calls preceded them.
    tools: BTreeMap<u64, Vec<PrefixTool>>,
    /// Prefix cache lookups and recorded reads per (model calls before,
    /// namespace, key), in recorded order.
    cache_lookups: RecordedLookups,
    /// Every (namespace, key) the recording read anywhere in the run.
    recorded_keys: BTreeSet<(String, String)>,
    /// Each runtime store's contents when the recorded run opened it.
    store_seeds: BTreeMap<String, Option<serde_json::Value>>,
    runtime_stores: crate::store::BranchStores,
    /// Set by the first live model call; nothing is served after it.
    live: bool,
    workspace_root: PathBuf,
    report: BranchReport,
}

/// Ends the branch's replay when dropped. The branch applies only inside
/// [`BranchGuard::scope`], which the host enters around the execution.
pub struct BranchGuard {
    handle: Arc<BranchHandle>,
}

impl BranchGuard {
    pub fn scope(&self) -> BranchScope {
        BranchScope {
            handle: self.handle.clone(),
        }
    }

    pub fn report(&self) -> BranchReport {
        self.handle.state().report.clone()
    }

    /// The final report. A run that ended before consuming its whole prefix
    /// (model calls, tool calls or recorded reads) diverged: it did not
    /// replay the recording, however far it got.
    pub fn finish(&self) -> BranchReport {
        let mut state = self.handle.state();
        if state.report.divergence.is_none() {
            state.report.divergence = under_run(&state);
        }
        if state.report.divergence.is_none() {
            let missing: Vec<_> = state
                .report
                .prompt_edits
                .iter()
                .filter(|edit| edit.prepared_renders == 0)
                .map(|edit| format!("{}:{}:{}", edit.template_uri, edit.line, edit.column))
                .collect();
            if !missing.is_empty() {
                state.report.divergence = Some(BranchDivergence::new(
                    state.report.served_calls + state.report.live_calls + 1,
                    "unapplied prompt edits",
                    format!(
                        "{} prompt edits were never prepared for rendering: {}",
                        missing.len(),
                        missing.join(", ")
                    ),
                ));
            }
        }
        if state.report.divergence.is_none()
            && state.report.live_after_calls == 0
            && state.report.live_calls == 0
        {
            state.report.divergence = Some(BranchDivergence::new(
                1,
                "under-run branch",
                "the run ended before its first live model call".to_string(),
            ));
        }
        state.report.clone()
    }
}

fn under_run(state: &BranchState) -> Option<BranchDivergence> {
    let served = state.report.served_calls;
    let k = state.report.live_after_calls;
    if served < k {
        return Some(BranchDivergence::new(
            served + 1,
            "under-run prefix",
            format!("the run ended after {served} of {k} recorded model calls"),
        ));
    }
    if let Some((after, tool)) = state.tools.iter().find_map(|(after, tools)| {
        tools
            .iter()
            .find(|tool| !tool.used)
            .map(|tool| (*after, tool))
    }) {
        return Some(BranchDivergence::new(
            after,
            "under-run prefix",
            format!(
                "recorded `{}` call {} was never made",
                tool.recorded.tool, tool.call_id
            ),
        ));
    }
    state
        .cache_lookups
        .iter()
        .find(|(_, queue)| !queue.is_empty())
        .map(|((after, namespace, key), _)| {
            BranchDivergence::new(
                *after + 1,
                "under-run prefix",
                format!("recorded read of `{key}` in `{namespace}` was never made"),
            )
        })
}

impl Drop for BranchGuard {
    fn drop(&mut self) {
        self.handle.end();
    }
}

/// The current execution's branch progress, if it branches.
pub fn branch_report() -> Option<BranchReport> {
    current_branch().map(|branch| branch.state().report.clone())
}

fn require_replayable_payloads(tape: &EventTape) -> Result<(), String> {
    if let Some(replay) = tape.records.iter().find_map(|record| match record.kind {
        TapeRecordKind::PayloadRedaction { replay }
            if replay != crate::testbench::tape::RedactionReplay::StablePlaceholder =>
        {
            Some(replay)
        }
        _ => None,
    }) {
        return Err(
            format!("this tape contains unreplayable redacted payloads ({replay:?}); re-record it with replayable payloads"),
        );
    }
    Ok(())
}

/// Load a tape and arm branch replay for this process.
pub fn start_branch(plan: BranchPlan) -> Result<BranchGuard, String> {
    start_branch_with_sources(plan, Vec::new())
}

/// A retained source package restored outside the branch's editable workspace.
#[derive(Clone, Debug)]
pub struct ReplaySourceRoot {
    pub recorded: PathBuf,
    pub restored: PathBuf,
}

/// Replay with retained source packages. The host grants these roots read-only;
/// Harn preserves their recorded prompt identities and redirects file reads.
pub fn start_branch_with_sources(
    plan: BranchPlan,
    source_roots: Vec<ReplaySourceRoot>,
) -> Result<BranchGuard, String> {
    let tape = plan.tape;
    let k = plan.live_after_calls;
    if tape.header.run.is_some()
        && tape.header.version < crate::testbench::tape::TAPE_FORMAT_VERSION
    {
        return Err(format!(
            "this tape is format {}; branch replay requires format {} with session lifecycle, \
             reminder state, state-location, runtime store evidence, session permission checks and command effects; re-record it to branch",
            tape.header.version,
            crate::testbench::tape::TAPE_FORMAT_VERSION,
        ));
    }
    require_replayable_payloads(&tape)?;
    match &tape.header.run {
        Some(RunTapeHeader {
            recording: RecordingLevel::Full,
            effects_observed: true,
            ..
        }) => {}
        Some(RunTapeHeader {
            recording: RecordingLevel::Full,
            effects_observed: false,
            ..
        }) => {
            return Err(
                "this tape was recorded without a workspace effect observer, so its tool calls \
                 cannot restore the workspace"
                    .to_string(),
            )
        }
        _ => {
            return Err(
                "this tape was not recorded with `recording: full`, so it can be read but not \
                 branched"
                    .to_string(),
            )
        }
    }
    let mut calls = Vec::new();
    let mut tools: BTreeMap<u64, Vec<PrefixTool>> = BTreeMap::new();
    let mut cache_lookups: RecordedLookups = BTreeMap::new();
    let mut recorded_keys = BTreeSet::new();
    let mut store_seeds = BTreeMap::new();
    let mut live_command = false;
    let decode = |payload: &Option<TapePayload>| -> Result<Option<serde_json::Value>, String> {
        payload
            .as_ref()
            .map(|payload| {
                serde_json::from_slice(&tape.resolve_payload(payload)?)
                    .map_err(|err| format!("tape recorded value: {err}"))
            })
            .transpose()
    };
    for record in &tape.records {
        match &record.kind {
            TapeRecordKind::CacheLookup {
                namespace,
                key,
                value,
                ..
            } if namespace == prefix::STORE_SEED_NAMESPACE => {
                let seed = decode(value)?;
                store_seeds.entry(key.clone()).or_insert(seed);
            }
            TapeRecordKind::CacheLookup {
                namespace,
                key,
                after_calls,
                value,
            } => {
                recorded_keys.insert((namespace.clone(), key.clone()));
                if *after_calls <= k {
                    cache_lookups
                        .entry((*after_calls, namespace.clone(), key.clone()))
                        .or_default()
                        .push_back(decode(value)?);
                }
            }
            TapeRecordKind::LlmCall {
                request_digest,
                response,
                call_index: Some(_),
                request,
                messages,
                ..
            } => {
                let digest = request_digest.clone();
                let result: LlmResult = serde_json::from_slice(&tape.resolve_payload(response)?)
                    .map_err(|err| format!("tape model response: {err}"))?;
                let surface = recorded_surface(&tape, request.as_ref(), messages);
                if surface
                    .as_ref()
                    .is_some_and(|surface| surface_digest(surface) != digest)
                {
                    return Err("recorded model request does not match its recorded digest".into());
                }
                calls.push(RecordedCall {
                    digest,
                    surface,
                    result,
                });
            }
            TapeRecordKind::ToolCall {
                call_id,
                tool,
                args_digest,
                after_calls,
                outcome,
                effects,
                unservable,
                transcript_changes,
                store_changes,
                command_effect,
                request: _,
            } => {
                let command_effect = command_effect.ok_or_else(|| {
                    "this tape did not measure command effects; re-record it to branch".to_string()
                })?;
                if *after_calls > k {
                    live_command |= command_effect == CommandEffect::Requested;
                    continue;
                }
                let bytes = tape.resolve_payload(outcome)?;
                let outcome = if bytes.is_empty() {
                    None
                } else {
                    Some(
                        serde_json::from_slice(&bytes)
                            .map_err(|err| format!("tape tool outcome: {err}"))?,
                    )
                };
                let mut resolved = Vec::new();
                let mut unservable = unservable.clone();
                let store_changes = match store_changes {
                    Some(payload) => {
                        crate::store::decode_dispatch(&tape.resolve_payload(payload)?)?
                    }
                    None => {
                        unservable.get_or_insert_with(|| {
                            "the recording did not measure runtime store changes".to_string()
                        });
                        Vec::new()
                    }
                };
                for effect in effects {
                    let content = match &effect.content {
                        Some(payload) => Some(tape.resolve_payload(payload)?),
                        None => None,
                    };
                    resolved.push((effect.path.clone(), content));
                }
                tools.entry(*after_calls).or_default().push(PrefixTool {
                    call_id: call_id.clone(),
                    recorded: RecordedTool {
                        tool: tool.clone(),
                        args_digest: args_digest.clone(),
                        outcome,
                        effects: resolved,
                        unservable,
                        transcript_changes: transcript_changes.clone(),
                        store_changes,
                        command_effect,
                    },
                    used: false,
                });
            }
            _ => {}
        }
    }
    if calls.is_empty() {
        return Err("a branch needs a recorded model call as its baseline".to_string());
    }
    if usize::try_from(plan.live_after_calls).map_or(true, |k| k > calls.len()) {
        return Err(format!(
            "the tape has {} model calls; it cannot serve {}",
            calls.len(),
            plan.live_after_calls
        ));
    }
    let declared_workspace = plan.workspace.workspace_root().to_path_buf();
    let workspace_root = declared_workspace
        .canonicalize()
        .map_err(|error| format!("branch workspace must exist: {error}"))?;
    if !workspace_root.is_dir() {
        return Err("branch workspace must be a directory".to_string());
    }
    if workspace_root != declared_workspace {
        return Err("branch workspace must remain inside its owned storage directory".into());
    }
    let workspace_container_root = plan.workspace.storage_pool().to_path_buf();
    let sources = sources::ReplaySources::from_tape(&tape, source_roots, &plan.workspace)?;
    let recorded_workspace = workspace::RecordedWorkspace::from_tape(&tape)?;
    if live_command && scope::relocated(&workspace_root, &recorded_workspace, &sources) {
        crate::stdlib::sandbox::replay::check_platform_supported()
            .map_err(|error| error.to_string())?;
    }
    let protected = recording_trees(&tape, &workspace_root, &plan.host_state_roots);
    let (prompt_edits, edit_reports) =
        prompt_edits::PromptEdits::from_tape(&tape, plan.prompt_edits, sources.roots())?;
    let trees: Vec<PathBuf> = protected
        .iter()
        .map(|(tree, _)| tree.clone())
        .chain(sources.boundary_roots().iter().cloned())
        .collect();
    let state_root = scope::fresh_state_root(&plan.state_root, &trees)?;
    let state = BranchState {
        prompt_edits,
        calls,
        tools,
        cache_lookups,
        recorded_keys,
        store_seeds,
        runtime_stores: crate::store::BranchStores::default(),
        live: false,
        workspace_root,
        report: BranchReport {
            prompt_edits: edit_reports,
            live_after_calls: plan.live_after_calls,
            ..BranchReport::default()
        },
    };
    Ok(BranchGuard {
        handle: BranchHandle::arm(
            state,
            state_root,
            workspace_container_root,
            protected,
            recorded_workspace,
            sources,
        ),
    })
}

/// The trees a recording's durable state may live in, canonical, with where
/// each remaps under a branch's state root: the state roots it recorded and
/// the ones the host names now, then the recorded and branch workspaces.
fn recording_trees(
    tape: &EventTape,
    workspace: &Path,
    host_roots: &[PathBuf],
) -> Vec<(PathBuf, PathBuf)> {
    let run = tape.header.run.as_ref();
    let mut state_roots: Vec<PathBuf> = run.map(|run| run.state_roots.clone()).unwrap_or_default();
    state_roots.extend(host_state_roots(workspace));
    state_roots.extend(host_roots.iter().cloned());
    let workspaces = run
        .and_then(|run| run.workspace_root.clone())
        .into_iter()
        .chain(run.into_iter().flat_map(|run| {
            run.workspace_ancestors
                .iter()
                .chain(&run.workspace_aliases)
                .cloned()
        }))
        .chain(std::iter::once(workspace.to_path_buf()));
    let mut trees: Vec<(PathBuf, PathBuf)> = Vec::new();
    let roots = state_roots
        .into_iter()
        .map(|root| (root, PathBuf::new()))
        .chain(workspaces.map(|root| (root, PathBuf::from("workspace"))));
    for (root, mount) in roots {
        let root = crate::workspace_path::canonicalize_existing_ancestor(&root).unwrap_or(root);
        if !trees.iter().any(|(tree, _)| *tree == root) {
            trees.push((root, mount));
        }
    }
    trees
}

/// Where the host keeps durable state for `workspace` right now: its
/// default state root and a session store it names.
fn host_state_roots(workspace: &Path) -> Vec<PathBuf> {
    let mut roots = vec![crate::runtime_paths::state_root(workspace)];
    if let Some(root) = crate::stdlib::process::read_env_value("HARN_SESSION_STORE_ROOT")
        .filter(|root| !root.trim().is_empty())
    {
        roots.push(PathBuf::from(root));
    }
    roots
}

fn recorded_surface(
    tape: &EventTape,
    request: Option<&TapePayload>,
    messages: &[TapePayload],
) -> Option<serde_json::Map<String, serde_json::Value>> {
    let bytes = tape.resolve_payload(request?).ok()?;
    let mut surface: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&bytes).ok()?;
    let messages = messages
        .iter()
        .map(|payload| {
            tape.resolve_payload(payload)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        })
        .collect::<Option<Vec<serde_json::Value>>>()?;
    surface.insert("messages".to_string(), serde_json::Value::Array(messages));
    Some(surface)
}

/// Name the first request field where two tapes' model calls differ.
pub(crate) fn request_difference(
    recorded_tape: &EventTape,
    recorded: &TapeRecordKind,
    replay_tape: &EventTape,
    replayed: &TapeRecordKind,
) -> String {
    let surface = |tape: &EventTape, kind: &TapeRecordKind| match kind {
        TapeRecordKind::LlmCall {
            request, messages, ..
        } => recorded_surface(tape, request.as_ref(), messages),
        _ => None,
    };
    match (
        surface(recorded_tape, recorded),
        surface(replay_tape, replayed),
    ) {
        (Some(recorded), Some(replayed)) => first_difference(&recorded, &replayed),
        (None, _) => "the recorded tape kept no request body to compare".to_string(),
        (_, None) => "the replay kept no request body to compare".to_string(),
    }
}

/// Name the first field where two request surfaces differ.
fn first_difference(
    recorded: &serde_json::Map<String, serde_json::Value>,
    replayed: &serde_json::Map<String, serde_json::Value>,
) -> String {
    let policy = crate::redact::current_policy();
    let recorded = policy.redact_json(&serde_json::Value::Object(recorded.clone()));
    let replayed = policy.redact_json(&serde_json::Value::Object(replayed.clone()));
    let recorded = recorded.as_object().expect("redaction preserves objects");
    let replayed = replayed.as_object().expect("redaction preserves objects");
    let excerpt = |value: Option<&serde_json::Value>| {
        value.map_or_else(
            || "<absent>".to_string(),
            |value| crate::text::truncate_end(&value.to_string(), 400),
        )
    };
    let keys: BTreeSet<&String> = recorded.keys().chain(replayed.keys()).collect();
    for key in keys {
        let (a, b) = (recorded.get(key), replayed.get(key));
        if a == b {
            continue;
        }
        if let (Some(serde_json::Value::Array(a)), Some(serde_json::Value::Array(b))) = (a, b) {
            for index in 0..a.len().max(b.len()) {
                if a.get(index) != b.get(index) {
                    return format!(
                        "{key}[{index}] differs: recorded {} vs replayed {}",
                        excerpt(a.get(index)),
                        excerpt(b.get(index))
                    );
                }
            }
        }
        return format!(
            "`{key}` differs: recorded {} vs replayed {}",
            excerpt(a),
            excerpt(b)
        );
    }
    "the digests differ but the surfaces match".to_string()
}

const DIVERGED_FIX: &str = "the replayed prefix did something the recording did not, so the \
branch cannot prove it; record a fresh tape with this build, or branch from an earlier call";

fn divergence_error(divergence: &BranchDivergence) -> crate::value::VmError {
    crate::value::VmError::Runtime(format!(
        "branch prefix diverged at model call {}: {}: {}. {DIVERGED_FIX}",
        divergence.call, divergence.what, divergence.detail
    ))
}

/// Serve a model call from the branch prefix. `None` means the call is live.
/// After a divergence every later call fails closed, so a branch with an
/// unproven prefix never reaches a provider.
pub(crate) fn serve_llm_call(
    request: &LlmRequestPayload,
) -> Option<Result<LlmResult, crate::value::VmError>> {
    let branch = current_branch();
    let mut guard = branch.as_ref().map(|branch| branch.state());
    let state = guard.as_mut()?;
    if let Some(divergence) = &state.report.divergence {
        return Some(Err(divergence_error(divergence)));
    }
    if state.report.served_calls >= state.report.live_after_calls {
        if let Some(divergence) = under_run(state) {
            let error = divergence_error(&divergence);
            state.report.divergence = Some(divergence);
            return Some(Err(error));
        }
        state.live = true;
        if let Some(branch) = &branch {
            branch.go_live();
        }
        state.report.live_calls += 1;
        return None;
    }
    let index = usize::try_from(state.report.served_calls).expect("bounded by calls");
    let call_number = state.report.served_calls + 1;
    let recorded = &state.calls[index];
    let surface = request_surface(request);
    if surface_digest(&surface) != recorded.digest {
        let detail = recorded.surface.as_ref().map_or_else(
            || "the recorded request body was not kept".to_string(),
            |recorded| first_difference(recorded, &surface),
        );
        let divergence = BranchDivergence::new(call_number, "request", detail);
        let error = divergence_error(&divergence);
        state.report.divergence = Some(divergence);
        return Some(Err(error));
    }
    // Keep the recorded cost and usage, flagged as served, so a branch's
    // accounting says what its prefix cost without counting it as new spend.
    let mut result = recorded.result.clone();
    if let Some(projection) = workspace::current_projection() {
        let text = projection.text(&result.text);
        if text != result.text {
            result.text = text;
            result.text_projection = None;
        }
        for call in &mut result.tool_calls {
            projection.json(call);
        }
    }
    result.telemetry.source = crate::llm::api::telemetry_source::BRANCH_SERVED.to_string();
    state.report.served_calls += 1;
    Some(Ok(result))
}

/// One persistent cache lookup. In a branch prefix the recorded answer at
/// the same point in the run is returned without reading the cache. A key
/// the recording read only elsewhere diverges. A key it never read is
/// run-scoped state, such as a key built from this run's session id, so it
/// is read live. Either way a recording tape keeps the answer.
pub(crate) fn cache_lookup(
    namespace: &str,
    key: &str,
    live: impl FnOnce() -> Result<Option<serde_json::Value>, crate::value::VmError>,
) -> Result<Option<serde_json::Value>, crate::value::VmError> {
    recorded_lookup(namespace, key, true, live)
}

/// Serve `key` from the recording at this point of a branch prefix, or read
/// it live and record it. `unknown_is_live` reads a key the recording never
/// read live instead of diverging.
fn recorded_lookup(
    namespace: &str,
    key: &str,
    unknown_is_live: bool,
    live: impl FnOnce() -> Result<Option<serde_json::Value>, crate::value::VmError>,
) -> Result<Option<serde_json::Value>, crate::value::VmError> {
    let recorded_key = workspace::current_projection()
        .map_or_else(|| key.to_string(), |projection| projection.text(key));
    let recorded_key = redacted_tape_text(&recorded_key);
    let recorded_namespace = redacted_tape_text(namespace);
    let served = {
        let branch = current_branch();
        let mut guard = branch.as_ref().map(|branch| branch.state());
        match guard.as_mut() {
            Some(state) if state.report.divergence.is_some() => {
                return Err(divergence_error(
                    state.report.divergence.as_ref().expect("checked"),
                ));
            }
            Some(state) if !state.live => {
                let slot = (state.report.served_calls, recorded_namespace, recorded_key);
                let recorded = state
                    .cache_lookups
                    .get_mut(&slot)
                    .and_then(|q| q.pop_front());
                let known = state.recorded_keys.contains(&(slot.1, slot.2));
                match recorded {
                    Some(value) => {
                        if !unknown_is_live {
                            state.report.served_reads += 1;
                        }
                        Some(value)
                    }
                    None if !known && unknown_is_live => {
                        state.report.live_cache_reads += 1;
                        None
                    }
                    None => {
                        let divergence = BranchDivergence::new(
                            state.report.served_calls + 1,
                            "cache_lookup",
                            format!(
                            "the program read `{key}` in `{namespace}` where the recording did not"
                        ),
                        );
                        let error = divergence_error(&divergence);
                        state.report.divergence = Some(divergence);
                        return Err(error);
                    }
                }
            }
            _ => None,
        }
    };
    let mut value = match served {
        Some(value) => value,
        None => live()?,
    };
    if let Some(value) = &mut value {
        workspace::project_json(value);
    }
    if let Some(tape) = process_tape().filter(|tape| tape.level == RecordingLevel::Full) {
        let payload = value.as_ref().map(|value| {
            tape.recorder
                .payload_from_bytes(serde_json::to_vec(value).unwrap_or_default())
        });
        tape.recorder.record(TapeRecordKind::CacheLookup {
            namespace: namespace.to_string(),
            key: key.to_string(),
            after_calls: tape.next_llm_call.load(Ordering::SeqCst),
            value: payload,
        });
    }
    Ok(value)
}

/// What a branch does with one tool dispatch.
pub(crate) enum ToolServe {
    /// Not part of a served prefix: run it.
    Live,
    /// Served from the recording, its effects and transcript changes applied.
    /// Carries the changes, for the branch's own tape.
    Served(
        RecordedToolResult,
        Vec<TranscriptChange>,
        Vec<crate::store::StoreChange>,
        CommandEffect,
    ),
    /// The prefix diverged; refuse the call.
    Diverged(crate::value::VmError),
}

pub(crate) fn serve_tool_call(call_id: &str, tool: &str, args: &serde_json::Value) -> ToolServe {
    let branch = current_branch();
    let mut guard = branch.as_ref().map(|branch| branch.state());
    let Some(state) = guard.as_mut() else {
        return ToolServe::Live;
    };
    if let Some(divergence) = &state.report.divergence {
        return ToolServe::Diverged(divergence_error(divergence));
    }
    if state.live {
        return ToolServe::Live;
    }
    let call = state.report.served_calls;
    let diverge = |state: &mut BranchState, what: &str, detail: String| {
        let divergence = BranchDivergence::new(call, what, detail);
        let error = divergence_error(&divergence);
        state.report.divergence = Some(divergence);
        ToolServe::Diverged(error)
    };
    // The same tool and arguments at the same point in the run, preferring
    // the same provider id: text-format calls get fresh ids on every parse.
    let mut original_args = args.clone();
    if let Some(projection) = workspace::current_projection() {
        projection.json(&mut original_args);
    }
    let digest = args_digest(&original_args);
    let recorded_tool = redacted_tape_text(tool);
    let candidates = state.tools.get(&call).map_or(&[][..], Vec::as_slice);
    let same_call = |entry: &PrefixTool| {
        !entry.used && entry.recorded.tool == recorded_tool && entry.recorded.args_digest == digest
    };
    let index = candidates
        .iter()
        .position(|entry| same_call(entry) && entry.call_id == call_id)
        .or_else(|| candidates.iter().position(same_call));
    let Some(index) = index else {
        return diverge(
            state,
            "tool call",
            format!(
                "the recording made no `{tool}` call with these arguments after model call {call}"
            ),
        );
    };
    let entry = &mut state.tools.get_mut(&call).expect("matched above")[index];
    entry.used = true;
    let recorded = &entry.recorded;
    // Running it instead would repeat its effects; nothing in a prefix runs.
    let outcome = match (&recorded.outcome, &recorded.unservable) {
        (Some(outcome), None) => workspace::project_tool_result(outcome.clone()),
        (_, reason) => {
            let reason = reason
                .clone()
                .unwrap_or_else(|| "no recorded result".to_string());
            return diverge(
                state,
                "unservable tool call",
                format!("the recording cannot serve `{tool}` call {call_id}: {reason}"),
            );
        }
    };
    let effects = recorded.effects.clone();
    let changes = recorded.transcript_changes.clone();
    let store_changes = recorded.store_changes.clone();
    let command_effect = recorded.command_effect;
    if let Err(error) = transcript::preflight(&changes) {
        return diverge(state, "transcript change", error);
    }
    let root = state.workspace_root.clone();
    for (path, content) in &effects {
        if let Err(error) = apply_effect(&root, path, content.as_deref()) {
            return diverge(state, "file effect", error);
        }
        state.report.applied_file_effects += 1;
    }
    // Injecting reaches the session table, which may read the branch.
    drop(guard);
    if let Err(error) = crate::store::replay_dispatch(&store_changes) {
        let branch = branch.expect("a served call has a branch");
        return diverge(&mut branch.state(), "runtime store change", error);
    }
    match transcript::replay(changes) {
        Ok(changes) => {
            branch
                .expect("a served call has a branch")
                .state()
                .report
                .served_tool_calls += 1;
            ToolServe::Served(outcome, changes, store_changes, command_effect)
        }
        Err(error) => {
            let branch = branch.expect("a served call has a branch");
            let mut state = branch.state();
            diverge(&mut state, "transcript change", error)
        }
    }
}

fn apply_effect(root: &Path, path: &str, content: Option<&[u8]>) -> Result<(), String> {
    let relative = Path::new(path);
    if !relative
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(format!("refusing effect outside the workspace: {path}"));
    }
    let target = root.join(relative);
    crate::stdlib::sandbox::apply_effect(root, relative, content)
        .map_err(|err| format!("apply {}: {err}", target.display()))
}

#[path = "run_tape_prompts.rs"]
mod prompts;

#[path = "run_tape_transcript.rs"]
mod transcript;
pub(crate) use transcript::refuse_dispatch_replay;

pub(crate) use transcript::{
    apply as apply_transcript_change, note_reminder_retirement, note_session_closed,
    note_session_opened, note_session_store_reset, note_transcript_change, ReminderRetirement,
};

#[path = "run_tape_scope.rs"]
mod scope;
pub use scope::BranchScope;
#[path = "run_tape_sources.rs"]
mod sources;
pub use sources::RecordedSourceRoot;
#[path = "run_tape_workspace.rs"]
pub(crate) mod workspace;
pub use scope::workspace_path;
pub(crate) use scope::{
    branch_event_log, branch_path, check_live_command_workspace, current_branch, durable_path,
    scoped_state_root, state_branch, BranchHandle,
};
pub use workspace::ReplayWorkspaceIdentity;

#[path = "run_tape_prefix.rs"]
mod prefix;

pub use crate::llm::agent_host_primitives::tool_tape::{
    note_command_outlived_dispatch, taped_command_run,
};

#[path = "run_tape_prompt_edits.rs"]
mod prompt_edits;
pub(crate) use prompt_edits::prepare as prepare_prompt_source;
pub use prompt_edits::{PromptEditActivation, PromptEditReport, PromptSourceEdit};

#[path = "run_tape_prompt_plan.rs"]
mod prompt_plan;
pub use prompt_plan::{plan_prompt_branch, PromptBranchPoint};

#[path = "run_tape_overlap.rs"]
mod overlap;
pub(crate) use prefix::{
    prefix_active, record_read, recording_store_identity, records_reads, refuse_in_prefix,
    serve_read, store_seed, taped_answer, taped_random, taping, Owner,
};

#[cfg(test)]
pub(crate) static TEST_PROCESS_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
#[path = "run_tape_tests.rs"]
mod tests;
