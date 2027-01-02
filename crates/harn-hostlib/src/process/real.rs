//! Production [`ProcessSpawner`] implementation backed by
//! `std::process::Command` + `harn_vm::process_sandbox`.

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, LazyLock};
use std::thread;
use std::time::{Duration, Instant};

use harn_vm::process_sandbox;

use super::handle::{
    EnvMode, ExitStatus, OutputCapture, ProcessCleanupReport, ProcessError, ProcessHandle,
    ProcessKiller, ProcessSpawner, SpawnSpec, WaitOutcome,
};

/// Spawner that produces real OS processes via `std::process::Command`.
pub struct RealSpawner;

static REAL_SPAWNER: LazyLock<Arc<dyn ProcessSpawner>> =
    LazyLock::new(|| Arc::new(RealSpawner) as Arc<dyn ProcessSpawner>);

/// Returns the singleton real spawner used as the default.
pub fn default_spawner() -> Arc<dyn ProcessSpawner> {
    Arc::clone(&REAL_SPAWNER)
}

impl ProcessSpawner for RealSpawner {
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ProcessHandle>, ProcessError> {
        #[cfg(unix)]
        if spec.owner_death == super::OwnerDeathPolicy::KillContainment {
            if !spec.configure_process_group {
                return Err(ProcessError::InvalidArgv(
                    "owner-death containment requires an independent process group".to_string(),
                ));
            }
            let cleanup_token = harn_vm::op_interrupt::new_process_cleanup_token();
            let super::owner_death::PreparedGuardian {
                test_reexec,
                mut command,
                request,
                missing_program,
                verifier_witness,
                cleanup_receipt,
                #[cfg(target_os = "linux")]
                cancel_request,
            } = super::owner_death::prepare_guardian(&spec, cleanup_token.clone())?;
            let mut child = match spawn_retrying_executable_busy(|| command.spawn(), thread::sleep)
            {
                Ok(child) => child,
                Err(error) => {
                    harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                    return Err(match map_spawn_error(error) {
                        ProcessError::SpawnIo { kind, message } => ProcessError::SpawnIo {
                            kind,
                            message: format!(
                                "starting command supervisor {}: {message}",
                                command.get_program().to_string_lossy()
                            ),
                        },
                        error => error,
                    });
                }
            };
            drop(command);
            if let Err(error) =
                harn_vm::op_interrupt::record_current_process_owner_group(child.id())
            {
                let _ = harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(child.id(), 9);
                let _ = child.wait();
                harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                return Err(ProcessError::Spawn(format!(
                    "record guardian owner group: {error}"
                )));
            }
            let mut liveness = match child.stdin.take() {
                Some(liveness) => liveness,
                None => {
                    let _ =
                        harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(child.id(), 9);
                    let _ = child.wait();
                    harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                    return Err(ProcessError::Spawn(
                        "guardian liveness pipe was not created".to_string(),
                    ));
                }
            };
            if let Err(error) = super::owner_death::write_request(&mut liveness, &request) {
                let _ = harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(child.id(), 9);
                let _ = child.wait();
                harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                return Err(error);
            }
            let (stderr, guardian_pid, payload_pid) = match super::owner_death::await_startup(
                &mut child,
                test_reexec.then_some(cleanup_token.as_str()),
            ) {
                Ok(startup) => startup,
                Err(error) => {
                    let _ =
                        harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(child.id(), 9);
                    let _ = child.wait();
                    harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                    if matches!(
                        error,
                        ProcessError::SpawnIo {
                            kind: "not_found",
                            ..
                        }
                    ) {
                        if let Some(program) = missing_program {
                            return Err(ProcessError::ProgramNotFound { program });
                        }
                    }
                    return Err(error);
                }
            };
            let payload_stdin = if spec.use_stdin {
                match super::owner_death::payload_stdin(&liveness) {
                    Ok(stdin) => Some(stdin),
                    Err(error) => {
                        let _ = harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(
                            child.id(),
                            9,
                        );
                        let _ = child.wait();
                        harn_vm::op_interrupt::remove_process_owner_group_journal(&cleanup_token);
                        return Err(ProcessError::Spawn(format!(
                            "create guardian payload input: {error}"
                        )));
                    }
                }
            } else {
                None
            };
            #[cfg(target_os = "linux")]
            let reaper_identity =
                super::owner_death::cancel_request::ChildIdentity::open(child.id()).ok();
            let mut process = real_process(
                child,
                cleanup_token,
                Some(liveness),
                Some(stderr),
                ProcessIdentity {
                    pid: guardian_pid,
                    pgid: Some(guardian_pid),
                    signal_pid: payload_pid,
                },
                None,
            );
            process.missing_program = missing_program;
            process.payload_stdin = payload_stdin;
            process.verifier_witness = verifier_witness;
            #[cfg(target_os = "linux")]
            {
                if let Some(reaper) = reaper_identity {
                    process.killer = Arc::new(RealKiller {
                        pid: payload_pid,
                        cleanup_token: process.cleanup_token.clone(),
                        guardian_cancel: Some((cancel_request, cleanup_receipt.clone(), reaper)),
                    });
                }
            }
            process.cleanup_receipt = Some(cleanup_receipt);
            return Ok(Box::new(process));
        }

        let PreparedSpawn {
            mut command,
            cleanup_token,
            env_cleared,
            source_verifier_bound,
            verifier_witness,
        } = prepare_command(&spec, None)?;
        let missing_program = if source_verifier_bound {
            None
        } else {
            super::program_lookup::missing_program(&spec, &command, env_cleared)
        };
        #[cfg(target_os = "windows")]
        let owner_job = if spec.owner_death == super::OwnerDeathPolicy::KillContainment
            || spec.configure_process_group
        {
            let job = super::windows::KillOnCloseJob::new().map_err(|error| {
                ProcessError::Spawn(format!("create process-tree Job Object: {error}"))
            })?;
            super::windows::configure_suspended(&mut command);
            Some(Arc::new(job))
        } else {
            None
        };
        #[cfg(not(target_os = "windows"))]
        let owner_job = None;
        let mut child =
            spawn_retrying_executable_busy(|| command.spawn(), thread::sleep).map_err(|error| {
                if error.kind() == io::ErrorKind::NotFound {
                    if let Some(program) = missing_program.as_ref() {
                        return ProcessError::ProgramNotFound {
                            program: program.clone(),
                        };
                    }
                }
                map_spawn_error(error)
            })?;
        if let Err(error) = harn_vm::op_interrupt::record_current_process_owner_group(child.id()) {
            let _ = harn_vm::op_interrupt::signal_pid_tree_and_group_with_report(child.id(), 9);
            let _ = child.wait();
            return Err(ProcessError::Spawn(format!(
                "record process owner group: {error}"
            )));
        }

        #[cfg(target_os = "windows")]
        if let Some(job) = &owner_job {
            if let Err(error) = job
                .assign_process(child.id())
                .and_then(|()| super::windows::resume_process(child.id()))
            {
                let mut child = child;
                let _ = job.terminate();
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProcessError::Spawn(format!(
                    "contain suspended worker in owner Job Object: {error}"
                )));
            }
        }

        let identity = ProcessIdentity::for_spawn(child.id(), spec.configure_process_group);
        let mut process = real_process(child, cleanup_token, None, None, identity, owner_job);
        process.missing_program = missing_program;
        process.verifier_witness = verifier_witness;
        Ok(Box::new(process))
    }
}

/// A command ready to spawn, with the one fact about it that `Command` cannot
/// report back: whether its environment was cleared, so that `get_envs()` is
/// the child's WHOLE environment rather than a patch over an inherited one.
pub(crate) struct PreparedSpawn {
    pub(crate) verifier_witness: Option<harn_vm::verifier_provenance::VerifierExecutionWitness>,
    pub(crate) source_verifier_bound: bool,
    pub(crate) command: Command,
    pub(crate) cleanup_token: String,
    /// Read only by the Unix process-owner guardian; Windows contains a
    /// process tree with a Job Object and never re-creates the command.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) env_cleared: bool,
}

pub(crate) fn prepare_command(
    spec: &SpawnSpec,
    cleanup_token: Option<String>,
) -> Result<PreparedSpawn, ProcessError> {
    validate_program(spec)?;
    #[cfg(target_os = "linux")]
    let pinned = super::program_lookup::pinned_verifier(spec, &[])?;
    #[cfg(target_os = "linux")]
    let (program, args) = pinned
        .as_ref()
        .map_or((&spec.program, spec.args.as_slice()), |value| {
            (&value.program, value.args.as_slice())
        });
    #[cfg(not(target_os = "linux"))]
    let (program, args) = (&spec.program, spec.args.as_slice());
    let developer_dir = spec.env.get("DEVELOPER_DIR").map(String::as_str);
    let command = process_sandbox::std_command_for_with_env_state(program, args, developer_dir)
        .map_err(ProcessError::sandbox_setup)?;
    let prepared = prepare_command_from(spec, cleanup_token, command)?;
    #[cfg(target_os = "linux")]
    let mut prepared = prepared;
    #[cfg(target_os = "linux")]
    if let Some(pinned) = pinned {
        if prepared.command.get_program() != std::ffi::OsStr::new(&pinned.program) {
            return Err(ProcessError::Spawn(
                "isolated source verifier launcher wrapping is unmeasured".to_string(),
            ));
        }
        harn_vm::verifier_provenance::validate_pinned_environment(
            &prepared.command,
            prepared.env_cleared,
        )
        .map_err(ProcessError::Spawn)?;
        pinned.descriptors.attach(&mut prepared.command);
        prepared.source_verifier_bound = true;
        prepared.verifier_witness = Some(pinned.witness);
    }
    Ok(prepared)
}

pub(crate) fn validate_program(spec: &SpawnSpec) -> Result<(), ProcessError> {
    if spec.program.is_empty() {
        return Err(ProcessError::InvalidArgv(
            "first element of argv must be a non-empty program name".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn prepare_command_from(
    spec: &SpawnSpec,
    cleanup_token: Option<String>,
    (mut command, session_closed): (Command, bool),
) -> Result<PreparedSpawn, ProcessError> {
    let env_cleared = session_closed || spec.env_mode == EnvMode::Replace;

    let env: Vec<_> = spec
        .env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let env_remove = spec.env_remove.clone();

    if let Some(cwd) = spec.cwd.as_ref() {
        process_sandbox::enforce_process_cwd(cwd)
            .map_err(|e| ProcessError::SandboxCwd(format!("{e:?}")))?;
        command.current_dir(cwd);
    }

    match spec.env_mode {
        // `Replace` starts from an empty environment, so nothing to strip.
        EnvMode::Replace => {
            command.env_clear();
        }
        // The inheriting modes. `std_command_for` above has already closed the
        // environment against the session policy when one is installed: it
        // cleared the child's environment and repopulated it from the policy's
        // allowlist plus the session's declared grants. What is left to do here
        // is decide what happens when no policy is installed, and to keep the
        // name denylist as a second layer over the set the policy admitted.
        EnvMode::InheritClean | EnvMode::Patch => {
            let mode = match spec.env_mode {
                EnvMode::InheritClean => "inherit_clean",
                EnvMode::Patch => "patch",
                EnvMode::Replace => unreachable!("handled by the arm above"),
            };
            // Absence is refused, not honored. Without a policy the closing
            // step above is a no-op, so the child would receive the calling
            // process's whole environment with only the name denylist between
            // it and a credential. A denylist cannot be that boundary: it
            // matches an explicit list, a set of prefixes, and seven suffixes,
            // and every credential named outside those walks through. Refusing
            // is what stops a missing policy from reading as a permissive one
            // (harn#8477).
            let Some(session) = harn_vm::stdlib::process::current_session_environment() else {
                return Err(ProcessError::SessionEnvironmentMissing {
                    builtin: spec.builtin,
                    mode,
                });
            };
            // Defence in depth over what the policy admitted, never over what
            // the session deliberately granted. A run that grants a provider
            // credential has stated that this child needs it, and a name-shaped
            // guess must not overrule a declaration: doing so would strip the
            // credential back out and leave the run failing to authenticate
            // with nothing naming the cause.
            let granted: std::collections::BTreeSet<String> = session
                .receipts()
                .into_iter()
                .filter_map(|receipt| receipt.child_visible_env().map(str::to_string))
                .collect();
            for (key, _) in std::env::vars_os() {
                if let Some(name) = key.to_str() {
                    if granted.contains(name) {
                        continue;
                    }
                    if super::handle::is_sensitive_env_name(name) {
                        command.env_remove(&key);
                    }
                }
            }
        }
    }
    // Caller-requested inherited-env strips (e.g. a harness spawning a
    // child harn/burin process that must not write into the parent's
    // event-log or transcript dirs). Applied before `spec.env`, so an
    // explicitly supplied override still wins.
    for key in &env_remove {
        command.env_remove(key);
    }
    for (key, value) in &env {
        command.env(key, value);
    }

    // Give the child workspace-local temp, home, and toolchain-cache paths.
    // Applied after `spec.env`; caller-set keys win. The values are workspace
    // paths, not secrets, so this does not widen the scrub surface above.
    for (key, value) in process_sandbox::active_workspace_process_env_for(&spec.program) {
        if process_sandbox::caller_decides(&key, |name| spec.env.contains_key(name)) {
            continue;
        }
        command.env(key, value);
    }

    // Pin tool *message* output to a deterministic English/UTF-8 locale so
    // downstream English-diagnostic matchers (deterministic syntax repair,
    // error-signature grounding, completion/pass-fail classification) do not
    // misfire for a non-Anglosphere user whose shell localizes compiler/test
    // output. A user-inherited `LC_ALL` overrides `LC_MESSAGES`, so strip it
    // first — unless the caller pinned it. Then apply the overlay with the
    // same caller-wins rule as the TMPDIR overlay above.
    if !spec
        .env
        .contains_key(process_sandbox::MESSAGE_LOCALE_OVERRIDE_ENV)
    {
        command.env_remove(process_sandbox::MESSAGE_LOCALE_OVERRIDE_ENV);
    }
    for (key, value) in process_sandbox::deterministic_message_locale_env() {
        if spec.env.contains_key(&key) {
            continue;
        }
        command.env(key, value);
    }

    // Fresh cleanup tokens must not turn each spawn into a new wrapper measurement.
    process_sandbox::apply_active_rustc_wrapper_policy_for_command(
        &spec.program,
        &spec.args,
        &mut command,
        env_cleared,
    );
    log_spawn_context(&command, spec.env_mode);

    if spec.configure_process_group {
        configure_background_process_group(&mut command);
    }
    let cleanup_token =
        cleanup_token.unwrap_or_else(harn_vm::op_interrupt::new_process_cleanup_token);
    command.env(
        harn_vm::op_interrupt::PROCESS_CLEANUP_TOKEN_ENV,
        &cleanup_token,
    );
    harn_vm::op_interrupt::preserve_process_owner_token(&mut command);

    configure_output_capture(&mut command, &spec.output_capture)?;
    command.stdin(match (&spec.output_capture, spec.use_stdin) {
        (OutputCapture::Inherit, true) => Stdio::inherit(),
        (_, true) => Stdio::piped(),
        (_, false) => Stdio::null(),
    });

    process_sandbox::validate_command_environment(&mut command, env_cleared)
        .map_err(ProcessError::sandbox_setup)?;

    Ok(PreparedSpawn {
        verifier_witness: None,
        source_verifier_bound: false,
        command,
        cleanup_token,
        env_cleared,
    })
}

pub(super) fn configure_output_capture(
    command: &mut Command,
    capture: &OutputCapture,
) -> Result<(), ProcessError> {
    match capture {
        OutputCapture::Inherit => {
            command.stdout(Stdio::inherit());
            command.stderr(Stdio::inherit());
        }
        OutputCapture::Pipe => {
            command.stdout(Stdio::piped());
            command.stderr(Stdio::piped());
        }
        #[cfg(unix)]
        OutputCapture::PipeWithStage { .. } => {
            command.stdout(Stdio::piped());
            command.stderr(Stdio::piped());
        }
        OutputCapture::File {
            stdout_path,
            stderr_path,
        } => {
            let stdout = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(stdout_path)
                .map_err(|error| ProcessError::Spawn(format!("open stdout capture: {error}")))?;
            let stderr = OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(stderr_path)
                .map_err(|error| ProcessError::Spawn(format!("open stderr capture: {error}")))?;
            command.stdout(Stdio::from(stdout));
            command.stderr(Stdio::from(stderr));
        }
    }
    Ok(())
}

/// Record only the non-secret facts needed to diagnose command-resolution
/// failures. Arguments and the rest of the environment may contain credentials
/// or user data, so this boundary intentionally logs neither.
fn log_spawn_context(command: &Command, env_mode: EnvMode) {
    let program = command.get_program().to_string_lossy();
    let cwd = command
        .get_current_dir()
        .map(std::path::Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());
    let path = resolved_env_value(command, "PATH", env_mode)
        .map(|value| value.to_string_lossy().into_owned());
    tracing::debug!(
        target: "harn_hostlib::process",
        shell_or_program = %program,
        cwd = %cwd.as_deref().map_or_else(|| "<unresolved>".into(), std::path::Path::to_string_lossy),
        path = %path.as_deref().unwrap_or("<unset>"),
        env_mode = ?env_mode,
        "resolved command spawn context"
    );
}

fn resolved_env_value(
    command: &Command,
    name: &str,
    env_mode: EnvMode,
) -> Option<std::ffi::OsString> {
    for (key, value) in command.get_envs() {
        if env_key_eq(key, name) {
            return value.map(std::ffi::OsStr::to_os_string);
        }
    }
    if env_mode == EnvMode::Replace {
        None
    } else {
        std::env::var_os(name)
    }
}

fn env_key_eq(key: &std::ffi::OsStr, expected: &str) -> bool {
    #[cfg(windows)]
    {
        key.to_string_lossy().eq_ignore_ascii_case(expected)
    }
    #[cfg(not(windows))]
    {
        key == expected
    }
}

/// How many times a spawn is re-attempted when the kernel reports the exec
/// target as busy, and how long the backoff may grow. Ten attempts capped at
/// 200ms is under a second in the worst case, which is short enough that a
/// genuinely busy binary still surfaces its error promptly.
const EXECUTABLE_BUSY_ATTEMPTS: u32 = 10;
const EXECUTABLE_BUSY_FIRST_BACKOFF: Duration = Duration::from_millis(5);
const EXECUTABLE_BUSY_MAX_BACKOFF: Duration = Duration::from_millis(200);

/// Retry a spawn while the kernel says the executable is busy.
///
/// `ETXTBSY` is a race, not a state of the program being run: exec refuses a
/// file while ANY process holds a writable descriptor for that inode, and a
/// process that writes an executable and then runs it can lose to a sibling
/// spawn. The sibling's child inherits a copy of the writer's descriptor
/// between its own fork and its exec, and that copy keeps the inode open for
/// writing for as long as the window lasts. `O_CLOEXEC` closes the copy at the
/// child's exec but cannot close the window itself, and an atomic
/// write-then-rename does not help either, because the inherited descriptor
/// follows the inode through the rename.
///
/// This is the same race Go documents and handles in `os/exec`
/// (golang/go#22315), and the remedy is the same: the window is bounded by one
/// fork-to-exec, so a bounded retry crosses it while a file that is genuinely
/// held open still fails with its own error.
///
/// Only `ExecutableFileBusy` is retried. Every other error, including a
/// sandbox denial, is returned on its first occurrence, and the error surfaced
/// after the last attempt is the one the kernel gave, not a synthesized one.
fn spawn_retrying_executable_busy<T>(
    mut attempt: impl FnMut() -> io::Result<T>,
    mut sleep: impl FnMut(Duration),
) -> io::Result<T> {
    let mut backoff = EXECUTABLE_BUSY_FIRST_BACKOFF;
    for remaining in (0..EXECUTABLE_BUSY_ATTEMPTS).rev() {
        match attempt() {
            Ok(value) => return Ok(value),
            Err(error) if remaining > 0 && error.kind() == io::ErrorKind::ExecutableFileBusy => {
                sleep(backoff);
                backoff = (backoff * 2).min(EXECUTABLE_BUSY_MAX_BACKOFF);
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("the last attempt returns its own result")
}

fn map_spawn_error(error: io::Error) -> ProcessError {
    if let Some(violation) = process_sandbox::process_spawn_error(&error) {
        return ProcessError::SandboxSpawn(format!("{violation:?}"));
    }
    ProcessError::SpawnIo {
        kind: harn_vm::value::io_error_kind_str(&error),
        message: error.to_string(),
    }
}

/// Replace the current Unix process through the same prepared-command path as
/// normal hostlib spawns. A successful call never returns.
#[cfg(unix)]
pub fn replace_current_process(spec: SpawnSpec) -> Result<std::convert::Infallible, ProcessError> {
    use std::os::unix::process::CommandExt;

    super::handle::validate_process_spec(&spec)?;
    let inherited_cleanup_token = std::env::var(harn_vm::op_interrupt::PROCESS_CLEANUP_TOKEN_ENV)
        .ok()
        .filter(|token| !token.is_empty());
    let prepared = prepare_command(&spec, inherited_cleanup_token)?;
    if prepared.verifier_witness.is_some() {
        return Err(ProcessError::InvalidArgv(
            "prepared verifier completion cannot be observed after replacing its owner process"
                .into(),
        ));
    }
    let mut command = prepared.command;
    // `exec` replaces this process on success, so the only value it can return
    // is an error. It loses the same race for the same reason, so it crosses
    // the window the same way.
    Err(map_spawn_error(
        spawn_retrying_executable_busy(
            || Err::<std::convert::Infallible, _>(command.exec()),
            thread::sleep,
        )
        .expect_err("a successful exec never returns"),
    ))
}

struct RealProcess {
    cleanup_report: Option<ProcessCleanupReport>,
    stage_output_complete: bool,
    #[cfg(unix)]
    cleanup_receipt: Option<super::owner_death::ReceiptReader>,
    verifier_receipt: Option<harn_vm::verifier_provenance::VerifierExecutionReceipt>,
    verifier_witness: Option<harn_vm::verifier_provenance::VerifierExecutionWitness>,
    missing_program: Option<String>,
    pid: u32,
    pgid: Option<u32>,
    #[cfg(unix)]
    signal_pid: u32,
    #[cfg(not(target_os = "windows"))]
    cleanup_token: String,
    killer: Arc<dyn ProcessKiller>,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    #[cfg(unix)]
    payload_stdin: Option<super::owner_death::PayloadStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    owner_liveness: Option<ChildStdin>,
    stdin_taken: bool,
    stdout_taken: bool,
    stderr_taken: bool,
}

struct ProcessIdentity {
    pid: u32,
    pgid: Option<u32>,
    signal_pid: u32,
}

impl ProcessIdentity {
    fn for_spawn(pid: u32, independent_group: bool) -> Self {
        Self {
            pid,
            // Successful exec proves the pre-exec setsid succeeded, even if
            // the child exits before the parent can query its process group.
            pgid: if independent_group {
                Some(pid)
            } else {
                child_process_group_id(pid)
            },
            signal_pid: pid,
        }
    }
}

fn real_process(
    child: Child,
    cleanup_token: String,
    owner_liveness: Option<ChildStdin>,
    stderr: Option<ChildStderr>,
    identity: ProcessIdentity,
    #[cfg(target_os = "windows")] owner_job: Option<Arc<super::windows::KillOnCloseJob>>,
    #[cfg(not(target_os = "windows"))] _owner_job: Option<()>,
) -> RealProcess {
    let ProcessIdentity {
        pid,
        pgid,
        signal_pid,
    } = identity;
    let killer: Arc<dyn ProcessKiller> = Arc::new(RealKiller {
        pid: signal_pid,
        cleanup_token: cleanup_token.clone(),
        #[cfg(target_os = "linux")]
        guardian_cancel: None,
        #[cfg(target_os = "windows")]
        owner_job,
    });
    RealProcess {
        cleanup_report: None,
        stage_output_complete: false,
        #[cfg(unix)]
        cleanup_receipt: None,
        verifier_witness: None,
        verifier_receipt: None,
        missing_program: None,
        pid,
        pgid,
        #[cfg(unix)]
        signal_pid,
        #[cfg(not(target_os = "windows"))]
        cleanup_token,
        killer,
        child: Some(child),
        stdin: None,
        #[cfg(unix)]
        payload_stdin: None,
        stdout: None,
        stderr,
        owner_liveness,
        stdin_taken: false,
        stdout_taken: false,
        stderr_taken: false,
    }
}

impl RealProcess {
    fn witnessed_exit(&mut self, status: std::process::ExitStatus) -> io::Result<ExitStatus> {
        #[cfg(unix)]
        if let Some(receipt) = self.cleanup_receipt.take() {
            self.cleanup_report = receipt.finish();
            self.stage_output_complete = receipt.stage_output_complete();
        }
        if let Some(witness) = self.verifier_witness.as_ref() {
            self.verifier_receipt = Some(witness.receipt()?);
        }
        Ok(decode_status(status))
    }

    fn ensure_pipes_taken(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if self.owner_liveness.is_none() && self.stdin.is_none() && !self.stdin_taken {
                self.stdin = child.stdin.take();
            }
            if self.stdout.is_none() && !self.stdout_taken {
                self.stdout = child.stdout.take();
            }
            if self.stderr.is_none() && !self.stderr_taken {
                self.stderr = child.stderr.take();
            }
        }
    }
}

impl ProcessHandle for RealProcess {
    fn register_scope_cleanup(
        &self,
        cancel: Arc<std::sync::atomic::AtomicBool>,
    ) -> Option<harn_vm::op_interrupt::ActiveProcessCleanupGuard> {
        #[cfg(unix)]
        {
            // Keep the guardian alive to observe payload exit and retire
            // escaped children; scope signals target the payload too.
            Some(harn_vm::op_interrupt::register_active_process_cleanup(
                Some(self.signal_pid),
                &self.cleanup_token,
                Some(cancel),
            ))
        }
        #[cfg(not(unix))]
        {
            let _ = cancel;
            None
        }
    }

    fn cleanup_report(&self) -> Option<ProcessCleanupReport> {
        self.cleanup_report.clone()
    }

    fn stage_output_complete(&self) -> bool {
        self.stage_output_complete
    }

    fn verifier_execution_receipt(
        &self,
    ) -> Option<harn_vm::verifier_provenance::VerifierExecutionReceipt> {
        self.verifier_receipt.clone()
    }

    fn missing_program(&self) -> Option<&str> {
        self.missing_program.as_deref()
    }

    fn pid(&self) -> Option<u32> {
        Some(self.pid)
    }

    fn process_group_id(&self) -> Option<u32> {
        self.pgid
    }

    fn killer(&self) -> Arc<dyn ProcessKiller> {
        Arc::clone(&self.killer)
    }

    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        self.ensure_pipes_taken();
        self.stdin_taken = true;
        #[cfg(unix)]
        if let Some(stdin) = self.payload_stdin.take() {
            return Some(Box::new(stdin));
        }
        self.stdin
            .take()
            .map(|s| Box::new(s) as Box<dyn Write + Send>)
    }

    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        self.ensure_pipes_taken();
        self.stdout_taken = true;
        self.stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>)
    }

    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        self.ensure_pipes_taken();
        self.stderr_taken = true;
        self.stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>)
    }

    fn wait_with_timeout(
        &mut self,
        timeout: Option<Duration>,
        interrupt: &dyn Fn() -> bool,
    ) -> io::Result<WaitOutcome> {
        let killer = Arc::clone(&self.killer);
        let owner_death_contained = self.owner_liveness.is_some();
        let Some(child) = self.child.as_mut() else {
            return Err(io::Error::other("child already reaped"));
        };
        let deadline = timeout.map(|timeout| Instant::now() + timeout);
        loop {
            match child.try_wait()? {
                Some(status) => {
                    return self.witnessed_exit(status).map(WaitOutcome::Exited);
                }
                None => {
                    if interrupt() {
                        if owner_death_contained {
                            let report = killer.kill();
                            #[cfg(target_os = "linux")]
                            if !report.guardian_custody_complete && child.try_wait()?.is_none() {
                                let _ = child.kill();
                            }
                            let _ = child.wait();
                            return Ok(WaitOutcome::Interrupted(report));
                        }
                        #[cfg(target_os = "windows")]
                        {
                            // Ordinary Windows command trees are enrolled in
                            // a Job Object before their first instruction. A
                            // cooperative interrupt must terminate that job;
                            // `Child::kill` reaches only the direct process.
                            let mut report = killer.kill();
                            let _ = child.kill();
                            let _ = child.wait();
                            report.refresh_survivor_status();
                            return Ok(WaitOutcome::Interrupted(report));
                        }
                        // Scope cancellation / deadline expiry: graceful
                        // group termination (SIGTERM, grace, SIGKILL) shared
                        // with the VM-side `process.*` builtins.
                        #[cfg(not(target_os = "windows"))]
                        let (_, report) =
                            harn_vm::op_interrupt::terminate_child_group_with_cleanup_token_report(
                                child,
                                Some(&self.cleanup_token),
                            );
                        #[cfg(not(target_os = "windows"))]
                        return Ok(WaitOutcome::Interrupted(report));
                    }
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        // `killer.kill()` kills the process tree/group on
                        // Unix. That path is a no-op on non-Unix targets, so
                        // also kill the child handle directly
                        // (TerminateProcess on Windows) to guarantee the
                        // subsequent `child.wait()` cannot block forever on a
                        // timed-out process.
                        let mut report = killer.kill();
                        if !owner_death_contained
                            || (cfg!(target_os = "linux")
                                && !report.guardian_custody_complete
                                && child.try_wait()?.is_none())
                        {
                            let _ = child.kill();
                        }
                        let _ = child.wait();
                        report.refresh_survivor_status();
                        return Ok(WaitOutcome::TimedOut(report));
                    }
                    let sleep = deadline
                        .map(|deadline| deadline.saturating_duration_since(Instant::now()))
                        .unwrap_or(Duration::MAX)
                        .min(Duration::from_millis(20));
                    thread::sleep(sleep);
                }
            }
        }
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        let child = self
            .child
            .as_mut()
            .ok_or_else(|| io::Error::other("child already reaped"))?;
        let status = child.wait()?;
        self.witnessed_exit(status)
    }
}

struct RealKiller {
    pid: u32,
    cleanup_token: String,
    #[cfg(target_os = "linux")]
    guardian_cancel: Option<(
        super::owner_death::cancel_request::CancelRequest,
        super::owner_death::ReceiptReader,
        super::owner_death::cancel_request::ChildIdentity,
    )>,
    #[cfg(target_os = "windows")]
    owner_job: Option<Arc<super::windows::KillOnCloseJob>>,
}

impl ProcessKiller for RealKiller {
    fn kill(&self) -> ProcessCleanupReport {
        #[cfg(target_os = "linux")]
        if let Some((request, receipt, reaper)) = &self.guardian_cancel {
            let _ = request.request();
            if let Some(report) = receipt.finish() {
                return report;
            }
            // Break the reaper's relay if the guardian did not settle. The
            // guardian then sees owner-pipe closure and cleans up, but this
            // fallback has no receipt and cannot authorize continuation.
            let _ = reaper.signal(libc::SIGKILL);
            return ProcessCleanupReport::default();
        }
        // Escalating, not immediate: SIGTERM, grace, then SIGKILL. A cancelled
        // background command is the well-behaved case far more often than not,
        // and it deserves the chance to flush and unlink before it is shot.
        // The escalation policy itself belongs to `op_interrupt`, so nothing
        // here decides how long grace is.
        let report = harn_vm::op_interrupt::terminate_pid_tree_group_and_token_with_report(
            self.pid,
            Some(&self.cleanup_token),
        );
        #[cfg(target_os = "windows")]
        if let Some(job) = &self.owner_job {
            let _ = job.terminate();
        } else {
            terminate_process(self.pid);
        }
        report
    }
}

#[cfg(target_os = "windows")]
fn terminate_process(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
    if handle.is_null() {
        return;
    }
    unsafe {
        TerminateProcess(handle, 1);
        CloseHandle(handle);
    }
}

#[cfg(unix)]
fn decode_status(status: std::process::ExitStatus) -> ExitStatus {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = status.code() {
        ExitStatus::from_code(code)
    } else if let Some(sig) = status.signal() {
        ExitStatus::from_signal(sig)
    } else {
        ExitStatus {
            code: None,
            signal: None,
        }
    }
}

#[cfg(not(unix))]
fn decode_status(status: std::process::ExitStatus) -> ExitStatus {
    ExitStatus::from_code(status.code().unwrap_or(-1))
}

pub(crate) fn child_process_group_id(pid: u32) -> Option<u32> {
    #[cfg(unix)]
    {
        extern "C" {
            fn getpgid(pid: i32) -> i32;
        }
        let pgid = unsafe { getpgid(pid as i32) };
        if pgid > 0 {
            Some(pgid as u32)
        } else {
            None
        }
    }
    #[cfg(not(unix))]
    {
        Some(pid)
    }
}

pub(crate) fn configure_background_process_group(command: &mut std::process::Command) {
    harn_vm::op_interrupt::configure_kill_group(command);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn scope_signals_target_payload_and_preserve_public_guardian_identity() {
        use std::os::unix::process::CommandExt;

        struct Fixture {
            guardian: Child,
            process: RealProcess,
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = self.guardian.kill();
                let _ = self.guardian.wait();
                if let Some(child) = self.process.child.as_mut() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        let token = harn_vm::op_interrupt::new_process_cleanup_token();
        let guardian = Command::new("cat")
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let payload = Command::new("cat")
            .env(harn_vm::op_interrupt::PROCESS_CLEANUP_TOKEN_ENV, &token)
            .stdin(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let payload_pid = payload.id();
        let identity = ProcessIdentity {
            pid: guardian.id(),
            pgid: Some(guardian.id()),
            signal_pid: payload_pid,
        };
        let process = real_process(payload, token, None, None, identity, None);
        let mut fixture = Fixture { guardian, process };
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let _registration = fixture
            .process
            .register_scope_cleanup(Arc::clone(&cancel))
            .unwrap();
        assert!(fixture.guardian.try_wait().unwrap().is_none());
        assert!(fixture
            .process
            .child
            .as_mut()
            .unwrap()
            .try_wait()
            .unwrap()
            .is_none());
        let report = harn_vm::op_interrupt::signal_active_process_cleanups_for_cancel_token(
            libc::SIGKILL,
            &cancel,
        );
        assert_eq!(report.root_pid, Some(payload_pid));
        assert_eq!(fixture.process.wait().unwrap().signal, Some(libc::SIGKILL));
        assert!(fixture.guardian.try_wait().unwrap().is_none());
        assert_eq!(fixture.process.pid(), Some(fixture.guardian.id()));
    }

    #[cfg(unix)]
    #[test]
    fn a_reaped_session_leader_keeps_its_known_process_group() {
        let mut command = Command::new("true");
        configure_background_process_group(&mut command);
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        assert!(child.wait().unwrap().success());
        assert_eq!(
            child_process_group_id(pid),
            None,
            "the OS no longer has the child"
        );
        let identity = ProcessIdentity::for_spawn(pid, true);
        assert_eq!(identity.pid, pid);
        assert_eq!(identity.pgid, Some(pid));
        assert_eq!(identity.signal_pid, pid);
    }

    /// The race this exists for: two refusals, then the sibling's window closes
    /// and the same file runs. Without the retry the first refusal is final.
    #[test]
    fn a_busy_executable_is_retried_until_the_window_closes() {
        let mut attempts = 0;
        let mut slept = Vec::new();
        let outcome = spawn_retrying_executable_busy(
            || {
                attempts += 1;
                if attempts <= 2 {
                    return Err(io::Error::from(io::ErrorKind::ExecutableFileBusy));
                }
                Ok(attempts)
            },
            |delay| slept.push(delay),
        );

        assert_eq!(outcome.expect("the third attempt runs the file"), 3);
        assert_eq!(attempts, 3);
        // Backed off between attempts rather than spinning, and growing.
        assert_eq!(slept.len(), 2);
        assert!(slept[1] > slept[0], "{slept:?}");
    }

    /// THE FALSIFIER for retrying too much: only this one kind is a race. A
    /// missing file is an answer, and answering it ten times over a second
    /// would turn every typo into a delay.
    #[test]
    fn any_other_spawn_error_is_returned_on_its_first_occurrence() {
        let mut attempts = 0;
        let outcome = spawn_retrying_executable_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
            |_| panic!("a non-race error must not back off"),
        );

        assert_eq!(attempts, 1);
        assert_eq!(
            outcome.expect_err("a missing program is not a race").kind(),
            io::ErrorKind::NotFound
        );
    }

    /// A file something really is holding open still fails, with the kernel's
    /// own error rather than a synthesized "gave up" one, and within a bounded
    /// number of attempts.
    #[test]
    fn a_permanently_busy_executable_still_fails_with_the_kernel_error() {
        let mut attempts = 0;
        let mut total = Duration::ZERO;
        let outcome = spawn_retrying_executable_busy(
            || -> io::Result<()> {
                attempts += 1;
                Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
            },
            |delay| total += delay,
        );

        assert_eq!(attempts, EXECUTABLE_BUSY_ATTEMPTS);
        assert_eq!(
            outcome
                .expect_err("a held-open file is not runnable")
                .kind(),
            io::ErrorKind::ExecutableFileBusy
        );
        assert!(total < Duration::from_secs(1), "{total:?}");
    }

    /// The normal path is unchanged: a spawn that succeeds first time neither
    /// retries nor sleeps.
    #[test]
    fn an_ordinary_spawn_neither_retries_nor_sleeps() {
        let mut attempts = 0;
        let outcome = spawn_retrying_executable_busy(
            || {
                attempts += 1;
                Ok(attempts)
            },
            |_| panic!("a successful spawn must not back off"),
        );

        assert_eq!(outcome.expect("the first attempt succeeds"), 1);
        assert_eq!(attempts, 1);
    }

    #[test]
    fn resolved_path_prefers_the_child_override() {
        let mut command = Command::new("shell");
        command.env("PATH", "/resolved/toolchain/bin");

        assert_eq!(
            resolved_env_value(&command, "PATH", EnvMode::Patch),
            Some(std::ffi::OsString::from("/resolved/toolchain/bin"))
        );
    }

    #[test]
    fn resolved_path_honors_an_explicit_removal() {
        let mut command = Command::new("shell");
        command.env_remove("PATH");

        assert_eq!(resolved_env_value(&command, "PATH", EnvMode::Patch), None);
    }

    #[test]
    fn replace_mode_does_not_report_an_inherited_path() {
        let command = Command::new("shell");

        assert_eq!(resolved_env_value(&command, "PATH", EnvMode::Replace), None);
    }
}
