//! Platform backend contract and active-backend introspection.

use std::process::{Command, Output};

use crate::orchestration::{CapabilityPolicy, SandboxProfile};
use crate::value::VmError;

use super::{
    apply_process_config, build_std_command, process_spawn_error, spawn_error,
    ProcessCommandConfig, SandboxMechanism, SandboxMechanismAvailability,
};

/// What every backend must render, and how a live observation is judged.
#[path = "conformance.rs"]
pub mod conformance;

/// Confining the calling process itself, rather than a child.
#[path = "self_confinement.rs"]
pub mod self_confinement;

/// One platform implementation attaches the active capability ceiling to each
/// child process. Callers use the module-level spawn functions, not this trait.
pub(crate) trait SandboxBackend {
    fn name() -> &'static str;
    fn filesystem_mechanism() -> SandboxMechanism;

    /// Filesystem availability is narrower than composite backend availability.
    fn filesystem_available() -> bool {
        Self::available()
    }

    fn available() -> bool;

    /// The refusal a spawn meets when `filesystem_available` is false.
    fn filesystem_unavailable(profile: SandboxProfile) -> super::SandboxMechanismUnavailable {
        super::SandboxMechanismUnavailable::new(
            Self::filesystem_mechanism(),
            SandboxMechanismAvailability::AbsentOnHost,
            profile,
        )
    }

    /// Whether native parent confinement makes the child's network grants inherited.
    fn inherits_network_grants() -> bool {
        false
    }

    /// Whether a loopback grant behind the managed proxy reaches the run's own
    /// servers here. Where it does not, the command connects only to the proxy.
    fn admits_own_servers_behind_proxy() -> bool {
        true
    }

    /// How the filesystem mechanism on this host falls short of the backend's
    /// enforcement row. Empty when it holds everything the row states.
    fn mechanism_limits() -> Vec<super::enforcement::MechanismLimit> {
        Vec::new()
    }

    /// Confine the calling process under `policy`, returning the mechanism
    /// that now enforces it. Reached only through
    /// [`self_confinement::confine_current_process`], which owns the
    /// once-per-process record. A backend that cannot confine a running
    /// process refuses, so the caller never serves believing it is confined.
    fn confine_current_process(policy: &CapabilityPolicy) -> Result<SandboxMechanism, VmError> {
        Err(super::sandbox_rejection(format!(
            "the {} sandbox backend cannot confine a running process; requested under the `{}` \
             profile",
            Self::name(),
            policy.sandbox_profile.as_str()
        )))
    }

    fn prepare_std_command(
        program: &str,
        args: &[String],
        command: &mut Command,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError>;

    fn prepare_tokio_command(
        program: &str,
        args: &[String],
        command: &mut tokio::process::Command,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError>;

    fn run_to_output(
        program: &str,
        args: &[String],
        config: &ProcessCommandConfig,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<Output, VmError> {
        let mut command = build_std_command::<Self>(program, args, policy, profile)?;
        apply_process_config(&mut command, config, Some(policy));
        super::launch_environment::validate_for_policy(
            &mut command,
            config.closed_env,
            Some(policy),
        )?;
        crate::op_interrupt::capture_output_interruptible(&mut command)
            .map_err(|error| process_spawn_error(&error).unwrap_or_else(|| spawn_error(error)))
    }

    /// [`Self::run_to_output`], also returning the session the child led:
    /// every descendant that does not call `setsid` itself stays in it.
    #[cfg(unix)]
    fn run_to_output_in_session(
        program: &str,
        args: &[String],
        config: &ProcessCommandConfig,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<(Output, u32), VmError> {
        let mut command = build_std_command::<Self>(program, args, policy, profile)?;
        apply_process_config(&mut command, config, Some(policy));
        super::launch_environment::validate_for_policy(
            &mut command,
            config.closed_env,
            Some(policy),
        )?;
        crate::op_interrupt::capture_output_interruptible_in_session(&mut command)
            .map_err(|error| process_spawn_error(&error).unwrap_or_else(|| spawn_error(error)))
    }
}

/// Whether a backend prepared the original command or a wrapper invocation.
pub(crate) enum PrepareOutcome {
    Direct,
    #[cfg(target_os = "linux")]
    BubblewrapExec {
        wrapper: String,
        args: Vec<String>,
        descriptors: super::linux::DescriptorTransfer,
    },
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    WrappedExec {
        wrapper: String,
        args: Vec<String>,
    },
    /// A wrapper that must build a namespace before confinement, so the
    /// confinement travels to it as data instead of as a `pre_exec` callback.
    ///
    /// The distinction from [`Self::WrappedExec`] is not cosmetic. That
    /// variant's wrapper is itself confined by the parent, which is correct
    /// when the wrapper only re-execs. A wrapper that has to call `unshare`
    /// cannot be: the filter is a default-deny allowlist carrying no namespace
    /// syscalls, so confining it first kills it before it does its job. The
    /// ruleset descriptor is therefore kept open across the exec and the
    /// compiled filter is handed over as bytes, leaving the wrapper to enter
    /// both once the namespace exists.
    #[cfg(target_os = "linux")]
    NamespacedExec {
        wrapper: String,
        args: Vec<String>,
        confinement: super::linux::TransferableConfinement,
    },
}

#[cfg(target_os = "linux")]
pub(super) type ActiveBackend = super::linux::Backend;
#[cfg(target_os = "macos")]
pub(super) type ActiveBackend = super::macos::Backend;
#[cfg(target_os = "openbsd")]
pub(super) type ActiveBackend = super::openbsd::Backend;
/// Windows and every other platform without a backend run children with no
/// OS sandbox confinement.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "openbsd")))]
pub(super) type ActiveBackend = UnconfinedBackend;

/// The backend for a platform with no OS sandbox. It confines nothing and
/// says so: an `os_hardened` spawn is refused before it gets here (see
/// [`super::enforcement`]), and every other confining profile runs the child
/// directly after a `handler_sandbox` warning, or refuses under an `enforce`
/// fallback. It is never a silent pass.
///
/// Compiled everywhere so its refusal and warning are tested on every host,
/// not only on the platforms that select it.
#[cfg_attr(
    any(target_os = "linux", target_os = "macos", target_os = "openbsd"),
    allow(dead_code)
)]
pub(crate) struct UnconfinedBackend;

#[cfg_attr(
    any(target_os = "linux", target_os = "macos", target_os = "openbsd"),
    allow(dead_code)
)]
impl UnconfinedBackend {
    fn prepare(profile: SandboxProfile) -> Result<PrepareOutcome, VmError> {
        super::unavailable(
            SandboxMechanism::Unconfined,
            SandboxMechanismAvailability::DoesNotConfine,
            profile,
        )
    }
}

impl SandboxBackend for UnconfinedBackend {
    fn name() -> &'static str {
        "unconfined"
    }
    fn filesystem_mechanism() -> SandboxMechanism {
        SandboxMechanism::Unconfined
    }
    fn available() -> bool {
        false
    }
    fn prepare_std_command(
        _program: &str,
        _args: &[String],
        _command: &mut Command,
        _policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError> {
        Self::prepare(profile)
    }
    fn prepare_tokio_command(
        _program: &str,
        _args: &[String],
        _command: &mut tokio::process::Command,
        _policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError> {
        Self::prepare(profile)
    }
}

pub fn active_backend_name() -> &'static str {
    ActiveBackend::name()
}

pub fn active_backend_filesystem_mechanism() -> &'static str {
    active_backend_mechanism().as_str()
}

pub fn active_backend_mechanism() -> SandboxMechanism {
    ActiveBackend::filesystem_mechanism()
}

pub fn active_backend_mechanism_limits() -> Vec<super::enforcement::MechanismLimit> {
    ActiveBackend::mechanism_limits()
}

pub fn active_backend_filesystem_available() -> bool {
    ActiveBackend::filesystem_available()
}

pub fn active_backend_available() -> bool {
    ActiveBackend::available()
}

/// Whether the kernel keeps a confined task from reading its neighbours'
/// procfs entries. Only then does the host backend grant `/proc` file reads,
/// so callers that need them must measure this rather than assume it.
pub fn host_contains_process_reads() -> bool {
    #[cfg(target_os = "linux")]
    {
        super::linux::proc_runtime_reads_are_contained()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}
