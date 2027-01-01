//! The funnel every child-process command is built through: sandbox
//! confinement, the session environment closing, and the managed egress proxy.

use std::process::Command;

use crate::VmError;

use super::backend::ActiveBackend;
use super::{active_sandbox_policy, build_std_command, build_tokio_command, process_output};

/// Close a freshly built command's environment under an active session policy:
/// the choke point that makes the environment contract structural, since every
/// spawn seam in the VM and `harn-hostlib` reaches a child through this module's
/// constructors. Callers still layer `env`/`env_remove` on top afterward;
/// sandbox confinement sets no env vars, so clearing cannot weaken it.
///
/// Evaluates to whether it closed the environment, because a command's cleared
/// state is not readable back off it: a seam that re-creates the command
/// elsewhere (the process-owner guardian) has to be told.
macro_rules! close_env_for_session {
    ($command:expr, $program:expr) => {
        if let Some(env) =
            crate::stdlib::process::session_closed_env_for_command($program, std::iter::empty())?
        {
            $command.env_clear();
            for (key, value) in env {
                $command.env(key, value);
            }
            true
        } else {
            $command.envs(crate::stdlib::process::granted_ssh_agent_env());
            false
        }
    };
}

/// A `std` command for `program` whose environment is the session policy's
/// child environment for that program, without sandbox confinement.
///
/// This is the constructor for every child the runtime starts on a session's
/// behalf that is not itself a confined tool call: MCP stdio servers, ACP
/// provider transports, git and other plumbing the runtime runs, pagers,
/// verifier commands. Confined tool calls use [`std_command_for`], which
/// closes the environment the same way. Callers layer their own `env` /
/// `env_remove` afterward; an explicit entry wins over the policy's base.
///
/// With no session policy installed the command inherits the parent
/// environment, exactly as `Command::new` does. With one installed, the
/// child sees the policy's allowlist, the grants that reach this program,
/// and nothing else: never an `in_process` grant, and never an engine
/// variable the policy did not admit.
pub fn session_std_command(program: impl AsRef<std::ffi::OsStr>) -> Result<Command, VmError> {
    refuse_unconfined_replay()?;
    let program = program.as_ref();
    // A raw constructor is allowed here and only here: this is the funnel.
    let mut command = Command::new(session_program(program)?);
    close_env_for_session!(command, &program.to_string_lossy());
    Ok(command)
}

/// The executable a session command for `program` runs. On macOS a bare `git`
/// that would reach Apple's `xcrun` shim runs the selected developer Git
/// instead; see [`super::developer_git`]. The session environment for the
/// command is still chosen by the name the caller asked for.
fn session_program(
    program: &std::ffi::OsStr,
) -> Result<std::borrow::Cow<'_, std::ffi::OsStr>, VmError> {
    #[cfg(target_os = "macos")]
    if program == "git" {
        let env =
            crate::stdlib::process::session_closed_env_for_command("git", std::iter::empty())?;
        let read = |key: &str| match &env {
            Some(env) => env
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| std::ffi::OsString::from(value)),
            None => std::env::var_os(key),
        };
        if let Some(git) = super::developer_git::redirect(
            program,
            read("PATH").as_deref(),
            read("DEVELOPER_DIR").as_deref(),
            super::developer_git::INSTALLED,
        ) {
            return Ok(std::borrow::Cow::Owned(git.into_os_string()));
        }
    }
    Ok(std::borrow::Cow::Borrowed(program))
}

/// The executable a confined command for `program` runs: `resolved`, its first
/// PATH match, with Apple's Git shim replaced as in [`session_program`]. A
/// confined child cannot reach the shim's lookup cache. `developer_dir` is the
/// value this one call sets, which wins over the session's.
fn confined_program(program: &str, resolved: String, developer_dir: Option<&str>) -> String {
    #[cfg(target_os = "macos")]
    if program == "git" && resolved == super::developer_git::SHIM {
        let developer_dir = developer_dir.map(str::to_string).or_else(|| {
            match crate::stdlib::process::current_session_environment() {
                Some(environment) => environment
                    .launcher_value("DEVELOPER_DIR")
                    .map(str::to_string),
                None => crate::test_env::env_var_seamed("DEVELOPER_DIR"),
            }
        });
        if let Some(git) = super::developer_git::installed_git(
            developer_dir.as_deref().map(std::ffi::OsStr::new),
            super::developer_git::INSTALLED,
        ) {
            return git.to_string_lossy().into_owned();
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (program, developer_dir);
    resolved
}

/// Resolve native compiler metadata while composing workspace launch defaults.
/// The ordinary session constructor would recursively compose those defaults.
/// This fixed native query receives only toolchain-selection facts, never
/// credentials, grants, or a workspace-controlled executable search path.
#[cfg(target_os = "macos")]
pub(in crate::stdlib::sandbox) fn xcode_compiler_query() -> Command {
    let mut command = Command::new("/usr/bin/xcrun");
    command.env_clear().env("PATH", "/usr/bin:/bin");
    let environment = crate::stdlib::process::current_session_environment();
    for key in ["DEVELOPER_DIR", "TOOLCHAINS"] {
        let value = match &environment {
            Some(environment) => environment.launcher_value(key).map(str::to_string),
            None => crate::test_env::env_var_seamed(key),
        };
        if let Some(value) = value {
            command.env(key, value);
        }
    }
    command.args(["--find", "swiftc"]);
    command
}

/// The Tokio counterpart of [`session_std_command`].
pub fn session_tokio_command(
    program: impl AsRef<std::ffi::OsStr>,
) -> Result<tokio::process::Command, VmError> {
    refuse_unconfined_replay()?;
    let program = program.as_ref();
    let mut command = tokio::process::Command::new(session_program(program)?);
    close_env_for_session!(command, &program.to_string_lossy());
    Ok(command)
}

pub fn std_command_for(program: &str, args: &[String]) -> Result<Command, VmError> {
    let (mut command, closed) = std_command_for_with_env_state(program, args, None)?;
    super::validate_command_environment(&mut command, closed)?;
    Ok(command)
}

/// [`std_command_for`], also reporting whether the session policy CLEARED the
/// command's environment and rebuilt it from the session's resolved set.
///
/// When it did, `get_envs()` holds that whole set and nothing else may be
/// inherited. A seam that serializes the command to spawn it in another
/// process must carry this flag with it, or the receiving side inherits its
/// own environment behind the explicit entries.
/// Callers that apply overlays must validate the final command environment
/// with that receipt before spawning; the bare constructor validates its
/// already-composed environment before returning.
/// `developer_dir` is the `DEVELOPER_DIR` the caller will overlay, if any.
pub fn std_command_for_with_env_state(
    program: &str,
    args: &[String],
    developer_dir: Option<&str>,
) -> Result<(Command, bool), VmError> {
    super::replay::check_supported()?;
    let resolved_program = crate::stdlib::process::resolve_program_path_for_spawn(program);
    let resolved_program = confined_program(program, resolved_program, developer_dir);
    let active = active_sandbox_policy();
    let command = match active.as_ref() {
        Some((policy, profile)) => {
            build_std_command::<ActiveBackend>(&resolved_program, args, policy, *profile)?
        }
        None => {
            let mut command = Command::new(&resolved_program);
            command.args(args);
            command
        }
    };
    let (mut command, env_closed) = close_std_command_environment(command, program)?;
    if let Some((policy, _)) = active.as_ref() {
        process_output::apply_managed_proxy_env(&mut command, policy);
    }
    Ok((command, env_closed))
}

fn close_std_command_environment(
    mut command: Command,
    program: &str,
) -> Result<(Command, bool), VmError> {
    let env_closed = close_env_for_session!(command, program);
    Ok((command, env_closed))
}

/// Prepare a command for an exec-based supervisor. The caller carries the
/// returned ruleset on `ruleset_fd`; a namespace helper enters it only after
/// constructing the network boundary. No callback is lost in the projection.
///
/// The boolean reports whether the session policy cleared the environment.
/// `None` means no confinement is active; an unavailable requested mechanism
/// returns an error. The returned command has no confinement callbacks, so
/// the caller must transfer and apply the returned confinement as directed.
#[cfg(target_os = "linux")]
pub fn command_for_reexec(
    program: &str,
    args: &[String],
    ruleset_fd: i32,
) -> Result<(Command, bool, Option<super::linux::ReexecConfinement>), VmError> {
    super::replay::check_supported()?;
    use super::linux::{launcher_argv_with_ruleset, resolve_netns_launcher, ReexecConfinement};

    let resolved = crate::stdlib::process::resolve_program_path_for_spawn(program);
    if let Some((policy, profile)) = active_sandbox_policy() {
        if !super::linux::landlock_available() {
            super::ensure_spawn_enforceable::<ActiveBackend>(&policy)?;
            let prepared = super::linux::bwrap::prepare(&resolved, args, &policy, profile)?;
            let super::PrepareOutcome::BubblewrapExec {
                wrapper,
                args,
                descriptors,
            } = prepared
            else {
                unreachable!("bubblewrap preparation always supplies a pinned launch")
            };
            let mut command = Command::new(wrapper);
            command.args(args);
            let (command, env_closed) = close_std_command_environment(command, program)?;
            return Ok((
                command,
                env_closed,
                Some(ReexecConfinement::Bubblewrap(descriptors)),
            ));
        }
    }
    let mut command = Command::new(&resolved);
    command.args(args);
    let confinement = match super::linux::transferable_confinement(program)? {
        None => None,
        Some(confinement) => {
            let (policy, _) = active_sandbox_policy().expect("confinement requires policy");
            if let Some(launcher) = resolve_netns_launcher(&policy)? {
                command = Command::new(launcher);
                command.args(launcher_argv_with_ruleset(
                    &resolved,
                    args,
                    &confinement,
                    confinement.ruleset_fd().map(|_| ruleset_fd),
                ));
                Some(ReexecConfinement::AfterNamespace(confinement))
            } else {
                Some(ReexecConfinement::BeforeExec(confinement))
            }
        }
    };
    let (mut command, env_closed) = close_std_command_environment(command, program)?;
    if let Some((policy, _)) = active_sandbox_policy() {
        process_output::apply_managed_proxy_env(&mut command, &policy);
    }
    Ok((command, env_closed, confinement))
}

pub fn tokio_command_for(
    program: &str,
    args: &[String],
) -> Result<tokio::process::Command, VmError> {
    let (mut command, closed) = tokio_command_for_with_env_state(program, args, None)?;
    super::validate_command_environment(command.as_std_mut(), closed)?;
    Ok(command)
}

/// The Tokio constructor with the same environment-closing receipt as the
/// standard constructor. Validate after applying caller overlays/removals.
pub fn tokio_command_for_with_env_state(
    program: &str,
    args: &[String],
    developer_dir: Option<&str>,
) -> Result<(tokio::process::Command, bool), VmError> {
    super::replay::check_supported()?;
    let resolved_program = crate::stdlib::process::resolve_program_path_for_spawn(program);
    let resolved_program = confined_program(program, resolved_program, developer_dir);
    let active = active_sandbox_policy();
    let mut command = match active.as_ref() {
        Some((policy, profile)) => {
            build_tokio_command::<ActiveBackend>(&resolved_program, args, policy, *profile)?
        }
        None => {
            let mut command = tokio::process::Command::new(&resolved_program);
            command.args(args);
            command
        }
    };
    let closed = close_env_for_session!(command, program);
    if let Some((policy, _)) = active.as_ref() {
        process_output::apply_managed_proxy_env_tokio(&mut command, policy);
    }
    Ok((command, closed))
}

fn refuse_unconfined_replay() -> Result<(), VmError> {
    if crate::run_tape::state_branch().is_some_and(|branch| branch.relocated()) {
        return Err(super::replay::relocation_unconfined(
            "unconfined runtime command cannot enter a relocated replay filesystem namespace",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::{confined_program, std_command_for_with_env_state};
    use crate::stdlib::sandbox::developer_git::{installed_git, INSTALLED, SHIM};

    #[test]
    fn confined_git_replaces_only_the_shim_a_path_search_found() {
        let installed = installed_git(None, INSTALLED).expect("tests need developer tools");
        let run = |program: &str, resolved: &str| confined_program(program, resolved.into(), None);
        assert_eq!(std::path::Path::new(&run("git", SHIM)), installed);
        // A Git ahead of the shim on PATH, and any Git named by its path, is
        // the user's choice.
        for (program, resolved) in [
            ("git", "/opt/homebrew/bin/git"),
            ("/opt/homebrew/bin/git", "/opt/homebrew/bin/git"),
            (SHIM, SHIM),
        ] {
            assert_eq!(run(program, resolved), resolved);
        }
    }

    /// The limits for a folder nobody trusts travel as arguments.
    #[test]
    fn confined_git_keeps_the_calls_arguments() {
        let args = [
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "status",
        ]
        .map(str::to_string);
        let (command, _) = std_command_for_with_env_state("git", &args, None).unwrap();
        assert_ne!(command.get_program(), SHIM);
        assert!(command.get_args().eq(args.iter().map(String::as_str)));
    }

    #[test]
    fn a_calls_own_developer_dir_selects_its_git() {
        let temp = tempfile::tempdir().unwrap();
        let git = temp.path().join("usr/bin/git");
        std::fs::create_dir_all(git.parent().unwrap()).unwrap();
        std::fs::copy("/usr/bin/true", &git).unwrap();
        let chosen = confined_program("git", SHIM.into(), temp.path().to_str());
        assert_eq!(std::path::Path::new(&chosen), git.canonicalize().unwrap());
    }

    /// Bypassing the shim must not change a setting, such as the credential
    /// helper or line endings, or the file it comes from.
    #[test]
    fn confined_git_reads_the_same_settings_as_the_shim() {
        let temp = tempfile::tempdir().unwrap();
        let (home, cwd) = (temp.path().join("home"), temp.path().join("empty"));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&cwd).unwrap();
        let settings = |git: &str| {
            let output = std::process::Command::new(git)
                .args(["config", "--list", "--show-origin", "--show-scope"])
                .current_dir(&cwd)
                .env_clear()
                .env("HOME", &home)
                .env("PATH", "/usr/bin:/bin")
                .output()
                .unwrap();
            assert!(output.status.success(), "{git}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        let chosen = confined_program("git", SHIM.into(), None);
        assert_ne!(chosen, SHIM);
        let expected = settings(SHIM);
        assert!(!expected.is_empty(), "the shim's Git ships settings");
        assert_eq!(settings(&chosen), expected);
    }
}
