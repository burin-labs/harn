//! What a branch prefix may do besides model and tool calls.
//!
//! While a branch replays its prefix, every builtin and capability call is
//! checked against its registry effect contract. Clock, random, env,
//! workspace-location and command-output reads are served from the recording.
//! The runtime store opens with what the recorded run opened. Durable state
//! writes land in the branch's own state root (see `scope`). Reads of the
//! restored workspace, state, host facts and secrets run, and so does
//! code-index maintenance of the restored workspace. Anything else would act
//! on the world a second time, so it is refused and the branch diverges.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use harn_builtin_meta::{CapabilityId, EffectAccess, EffectKind, EffectSpec, ResourceSelector};

use super::{
    process_tape, recorded_lookup, BranchState, ProcessTape, RecordingLevel, TapeRecordKind,
    RECORDING_FULL,
};
use crate::value::{VmError, VmValue};

/// Tape namespace for each runtime store's opening contents.
pub(super) const STORE_SEED_NAMESPACE: &str = "harn.runtime.store";
/// Tape namespace for clock, random, env and workspace-location reads.
const READ_NAMESPACE: &str = "harn.read";

/// The capability method a call belongs to, when it has one.
pub(crate) type Owner<'a> = Option<(CapabilityId, &'a str)>;

enum Verdict {
    Run,
    Serve,
    Refuse(EffectSpec),
}

fn verdict(owner: Owner<'_>, effects: &[EffectSpec]) -> Verdict {
    if matches!(owner, Some((CapabilityId::Fs, "cwd" | "source_dir"))) {
        return Verdict::Serve;
    }
    let mut serve = false;
    for effect in effects {
        let reads = matches!(effect.access, EffectAccess::Read | EffectAccess::Observe);
        match effect.kind {
            EffectKind::Stdio if reads => return Verdict::Refuse(*effect),
            EffectKind::Stdio
            | EffectKind::Observability
            | EffectKind::Llm
            | EffectKind::Tool
            | EffectKind::Worker => {}
            EffectKind::Clock | EffectKind::Env if reads => serve = true,
            EffectKind::Random => serve = true,
            // Sleeping and setting this process's env change nothing outside it.
            EffectKind::Clock | EffectKind::Env => {}
            EffectKind::Fs | EffectKind::Host | EffectKind::Secret | EffectKind::State if reads => {
            }
            EffectKind::Network if reads && gates_own_network_reads(owner) => {}
            // The prefix serves commands from the tape, so what a later read of
            // their handles saw is on the tape too.
            EffectKind::Process if reads && observes_recorded_commands(owner) => serve = true,
            EffectKind::State
                if branch_owns_state(owner)
                    || process_local(effect)
                    || session_entry(owner)
                    || workspace_index(owner) => {}
            _ => return Verdict::Refuse(*effect),
        }
    }
    if serve {
        Verdict::Serve
    } else {
        Verdict::Run
    }
}

/// State writes that land in the branch's own state root: the runtime store
/// and the persistent model cache.
pub(super) fn branch_owns_state(owner: Owner<'_>) -> bool {
    match owner {
        Some((CapabilityId::Runtime, method)) => method.starts_with("store_"),
        Some((CapabilityId::Llm, method)) => matches!(method, "cache_put" | "cache_clear"),
        _ => false,
    }
}

/// Methods that keep their network read off a prefix themselves: the capability
/// probe takes a self-hosted provider's answer from the recording.
fn gates_own_network_reads(owner: Owner<'_>) -> bool {
    matches!(
        owner,
        Some((CapabilityId::Llm, "probe_provider_capabilities"))
    )
}

/// Reads of command handles and their output. In a prefix the commands they
/// observe were served from the tape and never ran, so the read is served
/// from the recording too, and a recording made before it was taped diverges.
fn observes_recorded_commands(owner: Owner<'_>) -> bool {
    matches!(
        owner,
        Some((
            CapabilityId::Tools,
            "list_handles" | "read_command_output" | "wait_command" | "wait_command_output"
        ))
    )
}

/// These methods reach the command recorder before policy or execution.
fn runs_a_process(owner: Owner<'_>) -> bool {
    match owner {
        Some((CapabilityId::Tools, "run_command")) => true,
        Some((CapabilityId::Process, method)) => matches!(
            method,
            "run"
                | "exec"
                | "shell"
                | "exec_at"
                | "shell_at"
                | "git_status"
                | "git_diff"
                | "git_conflicts"
                | "git_ls_remote"
                | "git_merge_base"
                | "git_tag_list"
                | "git_describe"
                | "git_repo_discover"
        ),
        _ => false,
    }
}

/// `harness.agent` methods whose state target, the session id argument, is one
/// entry of the in-process session table that `agent-sessions` names. Durable
/// agent state (`state_write`, `state_delete`, `state_handoff`) and live-client
/// routing stay off this list and are refused.
pub(super) const SESSION_ENTRY_METHODS: &[&str] = &[
    "add_root",
    "begin_goal_turn",
    "claim_tool_format",
    "clear_goal",
    "close",
    "compact",
    "compact_transcript",
    "drain_inbox",
    "end_goal_turn",
    "fork",
    "fork_at",
    "inject_feedback",
    "inject_host_event",
    "inject",
    "post_event",
    "reanchor",
    "redo",
    "remove_root",
    "reset",
    "rollback",
    "set_goal",
    "set_workspace_anchor",
    "set_workspace_policy",
    "transcript_clear_reminders",
    "transcript_inject_reminder",
    "trim",
];

fn session_entry(owner: Owner<'_>) -> bool {
    matches!(owner, Some((CapabilityId::Agent, method)) if SESSION_ENTRY_METHODS.contains(&method))
}

// CodeIndex owns process-local index state; source rewrites declare Fs effects.
fn workspace_index(owner: Owner<'_>) -> bool {
    matches!(owner, Some((CapabilityId::CodeIndex, _)))
}

/// The root a prefix `code_index.rebuild` would index, when it lies outside
/// the restored workspace. Its snapshot lands under that root, which the
/// branch did not restore, so the rebuild is refused.
fn index_root_outside_workspace(
    owner: Owner<'_>,
    args: &[VmValue],
    workspace: &Path,
) -> Option<PathBuf> {
    if owner != Some((CapabilityId::CodeIndex, "rebuild")) {
        return None;
    }
    let root = args
        .first()
        .map(crate::llm::helpers::vm_value_to_json)
        .and_then(|args| args.get("root")?.as_str().map(PathBuf::from))
        .or_else(|| std::env::current_dir().ok())?;
    let root = match super::workspace_path(root.clone()) {
        Ok(root) => root,
        Err(_) => return Some(root),
    };
    let canonical =
        |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    (!canonical(&root).starts_with(canonical(workspace))).then_some(root)
}

pub(super) enum PrefixPlan {
    Run,
    Read,
    Command,
    Refuse(String),
}

pub(super) fn plan_call(
    owner: Owner<'_>,
    effects: Option<&[EffectSpec]>,
    args: &[VmValue],
    workspace: &Path,
) -> PrefixPlan {
    if runs_a_process(owner) {
        return PrefixPlan::Command;
    }
    if let Some(root) = index_root_outside_workspace(owner, args, workspace) {
        return PrefixPlan::Refuse(format!(
            "it indexes `{}`, outside the restored workspace",
            root.display()
        ));
    }
    if matches!(
        owner,
        Some((CapabilityId::HostLease, "acquire" | "release"))
    ) {
        return PrefixPlan::Refuse(
            "host leases are machine-global; acquire and release them outside the replayed prefix"
                .into(),
        );
    }
    let Some(effects) = effects else {
        return PrefixPlan::Refuse("it declares no effect contract".into());
    };
    match verdict(owner, effects) {
        Verdict::Run => PrefixPlan::Run,
        Verdict::Serve => PrefixPlan::Read,
        Verdict::Refuse(effect) => PrefixPlan::Refuse(format!(
            "its {:?} {:?} effect is not on the tape",
            effect.kind, effect.access
        )),
    }
}

/// State that lives only in this process's VM, so rebuilding it during the
/// prefix touches nothing outside. Fails closed: a target not named here is
/// refused until someone confirms it does not persist.
pub(super) const PROCESS_LOCAL_STATE: &[&str] = &[
    "agent-sessions",
    "atomics",
    "capability-fixtures",
    "checkpoint-hooks",
    "circuits",
    "channel-guardrails",
    "channels",
    "command-policy",
    "egress-policy",
    "http-fixtures",
    "llm-cost-budget",
    "llm-fixture",
    "llm-config",
    "path-scope-guard",
    "pipeline-hooks",
    "provider-capabilities",
    "persona-hooks",
    "reminder-providers",
    "runtime-policy",
    "security-policy",
    "session-hooks",
    "shared-state",
    "sse-mocks",
    "step-hooks",
    "streaming-transport-fixtures",
    "tool-hooks",
    "tool-synthesis-cache",
    "websocket-mocks",
    "workflow-tool-hooks",
];

pub(super) fn process_local(effect: &EffectSpec) -> bool {
    !effect.resources.is_empty()
        && effect.resources.iter().all(|resource| {
            matches!(resource, ResourceSelector::Constant(name) if PROCESS_LOCAL_STATE.contains(name))
        })
}

/// True while a branch replays its prefix.
pub(crate) fn prefix_active() -> bool {
    super::current_branch().is_some_and(|branch| branch.in_prefix())
}

/// True while a full tape may need [`record_read`].
pub(crate) fn records_reads() -> bool {
    RECORDING_FULL.load(Ordering::Acquire) && !prefix_active()
}

/// True while a call may be served from or recorded on a tape.
pub(crate) fn taping() -> bool {
    RECORDING_FULL.load(Ordering::Acquire) || prefix_active()
}

/// Gate one builtin or capability call. `Some` is the call's answer in place
/// of running it: a recorded read, or the divergence that refuses it.
/// `effects: None` means the call declares no contract.
#[inline]
pub(crate) fn serve_read(
    owner: Owner<'_>,
    name: &str,
    effects: Option<&[EffectSpec]>,
    args: &[VmValue],
) -> Option<Result<VmValue, VmError>> {
    if !prefix_active() {
        return None;
    }
    serve_read_in_prefix(owner, name, effects, args)
}

// Out of line so the dispatch frames that call `serve_read` stay small.
#[cold]
#[inline(never)]
fn serve_read_in_prefix(
    owner: Owner<'_>,
    name: &str,
    effects: Option<&[EffectSpec]>,
    args: &[VmValue],
) -> Option<Result<VmValue, VmError>> {
    let workspace = super::current_branch()?.state().workspace_root.clone();
    match plan_call(owner, effects, args, &workspace) {
        PrefixPlan::Run | PrefixPlan::Command => None,
        PrefixPlan::Refuse(reason) => refuse_in_prefix(name, &reason).err().map(Err),
        PrefixPlan::Read => {
            // The branch went live between the flag and the lookup: run it.
            let mut went_live = false;
            let served =
                recorded_lookup(READ_NAMESPACE, &read_key(owner, name, args), false, || {
                    went_live = true;
                    Ok(None)
                });
            if went_live {
                return None;
            }
            Some(served.map(|value| {
                value.map_or(VmValue::Nil, |value| {
                    crate::schema::json_to_vm_value(&value)
                })
            }))
        }
    }
}

/// The full tape that keeps reads made here. Inside a tool dispatch or host
/// command there is none: those are served whole, so a branch could never
/// consume a read recorded from within.
pub(super) fn read_tape() -> Option<Arc<ProcessTape>> {
    process_tape()
        .filter(|tape| tape.level == RecordingLevel::Full)
        .filter(|_| !crate::llm::agent_host_primitives::tool_tape::in_recorded_dispatch())
}

/// Record a clock, random, env or workspace-location read, if a full tape
/// is recording. A failed read is not recorded, so a branch reaching it
/// diverges instead of inventing an answer.
#[inline]
pub(crate) fn record_read(
    owner: Owner<'_>,
    name: &str,
    effects: Option<&[EffectSpec]>,
    args: &[VmValue],
    result: &Result<VmValue, VmError>,
) {
    if records_reads() {
        record_read_on_tape(owner, name, effects, args, result);
    }
}

#[cold]
#[inline(never)]
fn record_read_on_tape(
    owner: Owner<'_>,
    name: &str,
    effects: Option<&[EffectSpec]>,
    args: &[VmValue],
    result: &Result<VmValue, VmError>,
) {
    let (Some(effects), Ok(value)) = (effects, result) else {
        return;
    };
    if !matches!(verdict(owner, effects), Verdict::Serve) {
        return;
    }
    let Some(tape) = read_tape() else {
        return;
    };
    let mut json = crate::llm::helpers::vm_value_to_json(value);
    super::workspace::project_json(&mut json);
    tape.recorder.record(TapeRecordKind::CacheLookup {
        namespace: READ_NAMESPACE.to_string(),
        key: read_key(owner, name, args),
        after_calls: tape.next_llm_call.load(Ordering::SeqCst),
        value: Some(
            tape.recorder
                .payload_from_bytes(serde_json::to_vec(&json).unwrap_or_default()),
        ),
    });
}

/// A random value the runtime draws for itself, outside any builtin, that
/// reaches a model request. A full tape records it and a branch prefix
/// replays it. If the prefix diverges here, the next model call fails
/// closed, so the fresh draw returned never reaches a provider.
pub(crate) fn taped_random(name: &str, draw: impl Fn() -> String) -> String {
    let key = format!("runtime.{name}");
    match recorded_lookup(READ_NAMESPACE, &key, false, || {
        Ok(Some(serde_json::Value::String(draw())))
    }) {
        Ok(Some(serde_json::Value::String(value))) => value,
        _ => draw(),
    }
}

/// An answer the runtime fetches for itself, outside any builtin, and that
/// shapes model requests. A full tape records what `live` returns and a branch
/// prefix takes it from there without calling `live`.
pub(crate) fn taped_answer(
    name: &str,
    live: impl FnOnce() -> Option<serde_json::Value>,
) -> Result<Option<serde_json::Value>, VmError> {
    recorded_lookup(READ_NAMESPACE, &format!("runtime.{name}"), false, || {
        Ok(live())
    })
}

fn read_key(owner: Owner<'_>, name: &str, args: &[VmValue]) -> String {
    let mut args = serde_json::Value::Array(
        args.iter()
            .map(crate::llm::helpers::vm_value_to_json)
            .collect(),
    );
    super::workspace::project_json(&mut args);
    let name = owner.map_or_else(
        || name.to_string(),
        |(capability, method)| format!("{capability:?}.{method}"),
    );
    format!("{name}:{}", super::args_digest(&args))
}

/// Refuse `name` if a branch is replaying its prefix: it would act on the
/// world a second time. Used directly where a call has no builtin contract
/// (host permission prompts, native decisions, MCP calls, bridge builtins).
pub(crate) fn refuse_in_prefix(name: &str, reason: &str) -> Result<(), VmError> {
    if !prefix_active() {
        return Ok(());
    }
    let branch = super::current_branch();
    let mut guard = branch.as_ref().map(|branch| branch.state());
    let Some(state) = guard.as_mut() else {
        return Ok(());
    };
    if state.live {
        return Ok(());
    }
    let call = state.report.served_calls + 1;
    Err(state.diverge(
        call,
        "refused effect",
        format!("`{name}` would run in the replayed prefix: {reason}"),
    ))
}

/// Open the runtime store at `path`. A branch starts it from the recorded
/// run's opening contents, so a prefix read never sees what the store gained
/// after the recording; `read` loads the file otherwise. A full tape records
/// what the store opened with.
pub(crate) fn store_seed(
    path: &Path,
    read: impl FnOnce() -> Option<serde_json::Value>,
) -> Result<Option<serde_json::Value>, VmError> {
    let seeded = {
        let branch = super::current_branch();
        let mut guard = branch.as_ref().map(|branch| branch.state());
        match (branch.as_ref(), guard.as_mut()) {
            (Some(branch), Some(state)) => {
                // `path` has already been remapped under the branch's root.
                let id = store_identity(path, &[(branch.state_root().to_path_buf(), "")]);
                match state.store_seeds.get(&id) {
                    Some(seed) => Some(Some(seed.clone())),
                    None if state.live => Some(None),
                    None => {
                        let call = state.report.served_calls + 1;
                        return Err(state.diverge(
                            call,
                            "runtime store",
                            format!(
                                "the program opened store `{id}`, which the recording never opened"
                            ),
                        ));
                    }
                }
            }
            _ => None,
        }
    };
    let contents = match seeded {
        Some(Some(seed)) => seed,
        _ => read(),
    };
    if let Some(tape) = process_tape().filter(|tape| tape.level == RecordingLevel::Full) {
        tape.recorder.record(TapeRecordKind::CacheLookup {
            namespace: STORE_SEED_NAMESPACE.to_string(),
            key: recording_store_identity(path),
            after_calls: tape.next_llm_call.load(Ordering::SeqCst),
            value: contents.as_ref().map(|value| {
                tape.recorder
                    .payload_from_bytes(serde_json::to_vec(value).unwrap_or_default())
            }),
        });
    }
    Ok(contents)
}

pub(crate) fn recording_store_identity(path: &Path) -> String {
    let tape = process_tape();
    let roots = tape
        .as_ref()
        .and_then(|tape| tape.workspace_root())
        .map(|root| {
            vec![
                (crate::runtime_paths::state_root(root), ""),
                (root.to_path_buf(), "workspace"),
            ]
        })
        .unwrap_or_default();
    store_identity(path, &roots)
}

/// A store's identity across the recorded run and a branch: where it lands
/// under a branch's state root. `roots` pairs each root with its mount there,
/// the state root before the workspace that may hold it.
fn store_identity(path: &Path, roots: &[(PathBuf, &str)]) -> String {
    roots
        .iter()
        .find_map(|(root, mount)| {
            path.strip_prefix(root)
                .ok()
                .map(|rest| Path::new(mount).join(rest))
        })
        .unwrap_or_else(|| path.to_path_buf())
        .display()
        .to_string()
}

impl BranchState {
    /// Record the branch's first divergence and return the error that
    /// refuses the call that caused it.
    pub(super) fn diverge(&mut self, call: u64, what: &str, detail: String) -> VmError {
        let divergence = self
            .report
            .divergence
            .get_or_insert_with(|| super::BranchDivergence::new(call, what, detail));
        super::divergence_error(divergence)
    }
}
