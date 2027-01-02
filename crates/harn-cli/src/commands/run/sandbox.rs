use std::path::{Path, PathBuf};

use super::EnvironmentPolicyConfig;
use crate::format::plural_suffix;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSandboxOptions {
    /// Install the default `harn run` sandbox for this invocation.
    pub enabled: bool,
    /// Override the workspace root used by the default sandbox. This is
    /// intended for host-generated scripts whose source file lives outside
    /// the workspace they operate on.
    pub workspace_root: Option<PathBuf>,
    /// Extra writable filesystem roots mounted into the direct-run
    /// sandbox. These extend the write jail without disabling path
    /// enforcement or egress policy.
    pub write_roots: Vec<PathBuf>,
    /// Extra filesystem read roots. On Linux, subprocesses may write a root
    /// nested inside a writable root; Landlock grants are additive.
    pub read_only_roots: Vec<PathBuf>,
    /// Extra roots readable only by spawned subprocesses.
    pub process_read_roots: Vec<PathBuf>,
    /// Extra roots writable only by spawned subprocesses.
    pub process_write_roots: Vec<PathBuf>,
    /// Directories under which spawned subprocesses may bind and connect
    /// Unix-domain sockets. Path-scoped; grants no IP networking.
    pub process_unix_socket_roots: Vec<PathBuf>,
    /// Exact host-authorized SSH agent endpoint, with its child environment.
    pub ssh_agent_socket: Option<Box<String>>,
    /// Raise the direct-run side-effect ceiling to permit network-capable
    /// subprocesses without disabling filesystem or process confinement.
    pub allow_process_network: bool,
    /// Permit direct HTTP reads without enabling child network access.
    pub allow_http_read: bool,
    /// Permit child TCP loopback servers without granting remote egress.
    pub allow_process_loopback: bool,
    /// Let subprocesses enumerate their own process-filesystem entries.
    pub allow_process_self_introspection: bool,
    /// Absolute path to the installed helper that builds a private network
    /// namespace for a confined child. Required by `allow_process_loopback`
    /// on backends that render loopback that way; the grant is refused rather
    /// than weakened when it is missing.
    ///
    /// Behind a pointer because of where this struct travels. It is held
    /// across awaits in most of the command futures in this crate, and those
    /// futures each carry it many times over, so the stack-frame gate reads a
    /// plain `Option<String>` here as about 3.5 KB of growth in the widest of
    /// them. A rarely populated host fact does not get to charge that to
    /// every command, and the pointer keeps the field inline at one word.
    pub netns_launcher_path: Option<Box<String>>,
    /// Session environment policy for this run. Always present: the default
    /// captures the launcher environment at launch.
    ///
    /// `pub(crate)`: the config is launcher-internal and parsed from
    /// CLI flags, not part of the in-process `execute_run` API surface.
    /// Keep launcher policy growth out of the nested command futures.
    pub(crate) environment: Box<EnvironmentPolicyConfig>,
}

impl Default for RunSandboxOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            workspace_root: None,
            write_roots: Vec::new(),
            read_only_roots: Vec::new(),
            process_read_roots: Vec::new(),
            process_write_roots: Vec::new(),
            process_unix_socket_roots: Vec::new(),
            ssh_agent_socket: None,
            allow_process_network: false,
            allow_http_read: false,
            allow_process_loopback: false,
            allow_process_self_introspection: false,
            netns_launcher_path: None,
            environment: Box::default(),
        }
    }
}

impl RunSandboxOptions {
    pub fn with_ssh_agent_socket(mut self, socket: Option<String>) -> Self {
        self.ssh_agent_socket = socket.map(Box::new);
        self
    }

    /// Construct the default sandbox with an explicit subprocess-network choice.
    pub fn sandboxed(allow_process_network: bool) -> Self {
        Self::default().with_process_network(allow_process_network)
    }

    /// Permit addressable sockets in commands spawned by this run while the
    /// rest of the direct-run sandbox remains active.
    pub fn with_process_network(mut self, enabled: bool) -> Self {
        self.allow_process_network = enabled;
        self
    }

    /// Permit direct HTTP reads while keeping subprocess sockets denied.
    pub fn with_http_read(mut self, enabled: bool) -> Self {
        self.allow_http_read = enabled;
        self
    }

    /// Permit confined child processes to run TCP loopback servers and clients.
    pub fn with_process_loopback(mut self, enabled: bool) -> Self {
        self.allow_process_loopback = enabled;
        self
    }

    /// Name the installed namespace helper this run may launch children
    /// through. Separate from the loopback grant on purpose: the grant is the
    /// policy question and the path is a property of the host, and a run that
    /// asks for one without the other must be refused rather than silently
    /// downgraded.
    pub fn with_netns_launcher(mut self, path: Option<String>) -> Self {
        self.netns_launcher_path = path.map(Box::new);
        self
    }

    /// Disable the default direct-run sandbox and egress guard.
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            ..Self::default()
        }
    }

    /// Attach the session environment policy to this run.
    pub(crate) fn with_environment_policy(mut self, environment: EnvironmentPolicyConfig) -> Self {
        self.environment = Box::new(environment);
        self
    }

    /// Constrain the default sandbox to an explicit workspace root.
    pub fn with_workspace_root(mut self, workspace_root: impl Into<PathBuf>) -> Self {
        self.workspace_root = Some(workspace_root.into());
        self
    }

    /// Add writable roots to the default sandbox policy.
    pub fn with_write_roots<I>(mut self, write_roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.write_roots = write_roots.into_iter().collect();
        self
    }

    /// Add read-only roots to the default sandbox policy.
    pub fn with_read_only_roots<I>(mut self, read_only_roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.read_only_roots = read_only_roots.into_iter().collect();
        self
    }

    /// Add subprocess-only read roots to the default sandbox policy.
    pub fn with_process_read_roots<I>(mut self, roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.process_read_roots = roots.into_iter().collect();
        self
    }

    /// Add subprocess-only write roots to the default sandbox policy.
    pub fn with_process_write_roots<I>(mut self, roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.process_write_roots = roots.into_iter().collect();
        self
    }

    /// Add subprocess-only Unix-domain socket roots to the default sandbox policy.
    pub fn with_process_unix_socket_roots<I>(mut self, roots: I) -> Self
    where
        I: IntoIterator<Item = PathBuf>,
    {
        self.process_unix_socket_roots = roots.into_iter().collect();
        self
    }

    /// Let subprocesses enumerate their own process-filesystem entries.
    pub fn with_process_self_introspection(mut self, allow: bool) -> Self {
        self.allow_process_self_introspection = allow;
        self
    }
}

/// Build the run's confinement options from the shared sandbox flag block.
///
/// Every command that launches a run goes through here, so `harn run` and
/// `harn time run` cannot end up enforcing different policies for the same
/// flags — the reason [`crate::cli::SandboxArgs`] is one struct rather than a
/// block copied per command.
pub(crate) fn sandbox_options_from_args(args: &crate::cli::SandboxArgs) -> RunSandboxOptions {
    // Parse the environment policy at the same args boundary as the filesystem
    // roots; a malformed `--grant` fails the invocation loudly here.
    let capability = EnvironmentPolicyConfig::from_flags(args.environment_policy, &args.grant)
        .unwrap_or_else(|error| crate::command_error(&error));
    let options = if args.no_sandbox {
        RunSandboxOptions::disabled()
    } else {
        RunSandboxOptions::sandboxed(args.allow_process_network)
    };
    options
        .with_ssh_agent_socket(args.allow_ssh_agent.then(|| {
            std::env::var("SSH_AUTH_SOCK").unwrap_or_else(|_| {
                crate::command_error("--allow-ssh-agent requires SSH_AUTH_SOCK")
            })
        }))
        .with_process_loopback(args.allow_process_loopback)
        .with_http_read(args.allow_http_read)
        .with_write_roots(args.write_root.iter().cloned())
        .with_read_only_roots(args.read_only_root.iter().cloned())
        .with_process_read_roots(args.sandbox_read_root.iter().cloned())
        .with_process_write_roots(args.sandbox_write_root.iter().cloned())
        .with_process_unix_socket_roots(args.sandbox_unix_socket_root.iter().cloned())
        .with_process_self_introspection(args.sandbox_allow_process_self_introspection)
        .with_netns_launcher(args.netns_launcher.clone())
        .with_environment_policy(capability)
}

struct ExecutionPolicyGuard;

impl Drop for ExecutionPolicyGuard {
    fn drop(&mut self) {
        harn_vm::orchestration::pop_execution_policy();
    }
}

pub(super) struct RunSandboxScope {
    _execution_policy: Option<ExecutionPolicyGuard>,
    _egress_policy: Option<harn_vm::egress::ExplicitEgressPolicyGuard>,
    _ssrf_guard: Option<harn_vm::egress::SsrfGuardScope>,
    _process_proxy: Option<harn_vm::egress::ProcessEgressProxy>,
}

impl RunSandboxScope {
    fn disabled() -> Self {
        Self {
            _execution_policy: None,
            _egress_policy: None,
            _ssrf_guard: None,
            _process_proxy: None,
        }
    }
}

pub(crate) const NO_SANDBOX_WARNING: &str =
    "[harn] warning: harn run --no-sandbox disables filesystem, process, and egress sandbox defaults\n";

pub(super) fn install_run_sandbox_scope(
    options: &RunSandboxOptions,
    workspace_root: &Path,
    stderr: &mut String,
) -> RunSandboxScope {
    if !options.enabled {
        stderr.push_str(NO_SANDBOX_WARNING);
        return RunSandboxScope::disabled();
    }

    let egress_policy = Some(harn_vm::egress::require_explicit_egress_policy_for_host());
    let ssrf_guard = Some(harn_vm::egress::require_ssrf_guard_for_host());
    let active_execution_policy = harn_vm::orchestration::current_execution_policy();
    let active_allows_process_network = active_execution_policy.as_ref().is_none_or(|policy| {
        let level = policy.side_effect_level.as_deref().unwrap_or("none");
        harn_vm::tool_annotations::SideEffectLevel::rank_str(level)
            >= harn_vm::tool_annotations::SideEffectLevel::Network.rank()
    });
    // Starting a proxy where it cannot be enforced attaches
    // `process_network_proxy` and fail-closes every `process.exec`, including
    // local `git_push` to a file remote. Skip the proxy there;
    // `--allow-process-network` still raises the capability ceiling, and
    // attestation reports `unrestricted` rather than `unsupported_fail_closed`.
    let process_proxy = if can_enforce_process_proxy(options)
        && options.allow_process_network
        && !options.allow_http_read
        && active_allows_process_network
        && active_execution_policy
            .as_ref()
            .is_none_or(|policy| policy.process_network_proxy.is_none())
    {
        harn_vm::egress::ProcessEgressProxy::start_from_current_policy(true)
            .unwrap_or_else(|error| crate::command_error(&error.to_string()))
    } else {
        None
    };
    let execution_policy = if let Some(mut policy) = active_execution_policy {
        if options.allow_http_read {
            policy = policy
                .intersect(&harn_vm::orchestration::CapabilityPolicy {
                    side_effect_level: Some("network_read".into()),
                    ..harn_vm::orchestration::CapabilityPolicy::neutral()
                })
                .expect("a side-effect-only restriction cannot widen the outer policy");
        }
        if let Some(proxy) = process_proxy.as_ref() {
            // The existing outer policy remains the capability ceiling. The
            // CLI only attaches transport state after binding that endpoint;
            // it never raises the outer side-effect level.
            policy.process_network_proxy = Some(proxy.endpoints());
            harn_vm::orchestration::push_execution_policy(policy);
            Some(ExecutionPolicyGuard)
        } else if options.allow_http_read {
            harn_vm::orchestration::push_execution_policy(policy);
            Some(ExecutionPolicyGuard)
        } else {
            None
        }
    } else {
        let mut policy = default_run_capability_policy(
            workspace_root,
            &options.write_roots,
            &options.read_only_roots,
            &options.process_read_roots,
            &options.process_write_roots,
            &options.process_unix_socket_roots,
            RunProcessGrants {
                network: options.allow_process_network,
                http_read: options.allow_http_read,
                loopback: options.allow_process_loopback,
                self_introspection: options.allow_process_self_introspection,
                ssh_agent_socket: options.ssh_agent_socket.as_deref().cloned(),
                netns_launcher: options.netns_launcher_path.as_deref().cloned(),
            },
        );
        policy.process_network_proxy = process_proxy.as_ref().map(|proxy| proxy.endpoints());
        harn_vm::orchestration::push_execution_policy(policy);
        Some(ExecutionPolicyGuard)
    };

    // Disclose caller-declared grants that widened the default sandbox. This is
    // the narrow-scope counterpart to the `--no-sandbox` banner: a routine run
    // with no grants stays silent (no alarm fatigue), while a run that opened an
    // out-of-jail write/read root or subprocess network gets exactly one line
    // naming the delta. The filesystem, process, and egress defaults stay armed.
    if let Some(disclosure) = sandbox_grant_disclosure(options) {
        stderr.push_str(&disclosure);
    }

    RunSandboxScope {
        _execution_policy: execution_policy,
        _egress_policy: egress_policy,
        _ssrf_guard: ssrf_guard,
        _process_proxy: process_proxy,
    }
}

/// Render the one-line disclosure naming exactly how caller-declared grants
/// widened the active sandbox profile, or `None` for an unmodified default run.
/// Kept separate from the `--no-sandbox` warning so the full escape hatch and a
/// narrow grant read differently in the terminal.
pub(super) fn sandbox_grant_disclosure(options: &RunSandboxOptions) -> Option<String> {
    if !options.enabled {
        return None;
    }
    let mut deltas: Vec<String> = Vec::new();
    if !options.write_roots.is_empty() {
        deltas.push(format!(
            "extra write root{}: {}",
            plural_suffix(options.write_roots.len()),
            display_grant_roots(&options.write_roots),
        ));
    }
    if !options.read_only_roots.is_empty() {
        deltas.push(format!(
            "extra read-only root{}: {}",
            plural_suffix(options.read_only_roots.len()),
            display_grant_roots(&options.read_only_roots),
        ));
    }
    if !options.process_write_roots.is_empty() {
        deltas.push(format!(
            "extra subprocess write root{}: {}",
            plural_suffix(options.process_write_roots.len()),
            display_grant_roots(&options.process_write_roots),
        ));
    }
    if !options.process_read_roots.is_empty() {
        deltas.push(format!(
            "extra subprocess read root{}: {}",
            plural_suffix(options.process_read_roots.len()),
            display_grant_roots(&options.process_read_roots),
        ));
    }
    if options.allow_process_network {
        if can_enforce_process_proxy(options) {
            deltas.push("subprocess network allowed".to_string());
        } else {
            // The CLI does not attach a proxy it cannot enforce, so the grant
            // is fail-open for child sockets. Name that so a restrictive
            // `HARN_EGRESS_*` policy is not mistaken for child confinement.
            deltas.push(
                "subprocess network allowed (unrestricted sockets; managed proxy needs macOS or a Linux namespace launcher)"
                    .to_string(),
            );
        }
    }
    if options.allow_http_read {
        deltas.push("direct HTTP reads requested; no subprocess network grant".to_string());
    }
    if options.allow_process_loopback {
        deltas.push("subprocess TCP loopback allowed".to_string());
    }
    if !options.process_unix_socket_roots.is_empty() {
        deltas.push(format!(
            "subprocess Unix-domain sockets allowed under root{}: {}",
            plural_suffix(options.process_unix_socket_roots.len()),
            display_grant_roots(&options.process_unix_socket_roots),
        ));
    }
    if deltas.is_empty() {
        return None;
    }
    Some(format!("sandbox active; {}\n", deltas.join("; ")))
}

/// Managed child egress holds on macOS, and on Linux through the namespace helper.
fn can_enforce_process_proxy(options: &RunSandboxOptions) -> bool {
    cfg!(target_os = "macos")
        || (cfg!(target_os = "linux") && options.netns_launcher_path.is_some())
}

/// Render each grant to the exact path the sandbox jails it to, so the disclosed
/// string always equals the enforced write/read root.
fn display_grant_roots(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|path| rendered_jail_root(path).display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The absolute, symlink-canonicalized path the sandbox actually jails a grant
/// to. `default_run_capability_policy` seeds the policy's workspace roots by
/// running each grant through `normalize_run_workspace_root`; the runtime then
/// renders every root to its jail path via `render_policy_root` (lexical
/// normalize + best-effort canonicalize). Disclosure and attestation reproduce
/// that full pipeline through the runtime's single owner so a reported path —
/// symlinks and `..` segments resolved — equals the enforced root and never
/// diverges from the jail. Canonicalization is best-effort and never panics.
fn rendered_jail_root(path: &Path) -> PathBuf {
    harn_vm::process_sandbox::render_policy_root(
        &normalize_run_workspace_root(path).display().to_string(),
    )
}

/// Render a policy's already-configured root strings to their enforced jail
/// paths through the same single owner the OS backends use.
fn render_policy_roots(roots: &[String]) -> Vec<String> {
    roots
        .iter()
        .map(|root| {
            harn_vm::process_sandbox::render_policy_root(root)
                .display()
                .to_string()
        })
        .collect()
}

/// The non-path grants a run may add to the default process sandbox. These
/// travel together because they are decided together by one caller and read
/// together by the policy; passing them as a run of bare booleans invites a
/// silent transposition at a call site the type checker cannot catch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct RunProcessGrants {
    pub ssh_agent_socket: Option<String>,
    /// General outbound networking for child processes.
    pub network: bool,
    /// Direct HTTP reads without child-process network access.
    pub http_read: bool,
    /// TCP to loopback only, for child processes that talk to a local daemon.
    pub loopback: bool,
    /// Reading `/proc` entries belonging to the sandboxed task itself.
    pub self_introspection: bool,
    /// The installed helper that renders `loopback` where the backend has no
    /// other way to express it. It travels with the grant rather than beside
    /// it because the two are read together and are meaningless apart: a
    /// helper without the grant launches nothing, and the grant without a
    /// helper is refused.
    pub netns_launcher: Option<String>,
}

pub(super) fn default_run_capability_policy(
    workspace_root: &Path,
    write_roots: &[PathBuf],
    read_only_roots: &[PathBuf],
    process_read_roots: &[PathBuf],
    process_write_roots: &[PathBuf],
    process_unix_socket_roots: &[PathBuf],
    grants: RunProcessGrants,
) -> harn_vm::orchestration::CapabilityPolicy {
    let mut workspace_roots = Vec::with_capacity(1 + write_roots.len());
    workspace_roots.push(
        normalize_run_workspace_root(workspace_root)
            .display()
            .to_string(),
    );
    workspace_roots.extend(
        write_roots
            .iter()
            .map(|path| normalize_run_workspace_root(path.as_path()))
            .map(|path| path.display().to_string()),
    );

    let mut process_read_roots = process_read_roots
        .iter()
        .map(|path| normalize_run_workspace_root(path.as_path()))
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>();
    // A sandboxed Harn script may delegate back to the exact runtime that is
    // executing it (for example through `sh` or `/usr/bin/time`). OS sandbox
    // policies are inherited across that wrapper process, so the runtime must
    // be in the process-only policy rather than granted only when it is the
    // immediate `process.run` program.
    //
    // Grant the file itself, never its containing directory. This preserves
    // attenuation while making self-hosted checks independent of whether the
    // verified binary lives in the workspace, `/usr/bin`, or a CI artifact
    // directory such as GitHub's `$RUNNER_TEMP`.
    if let Ok(runtime_executable) = std::env::current_exe() {
        let runtime_executable = normalize_run_workspace_root(&runtime_executable)
            .display()
            .to_string();
        if !process_read_roots.contains(&runtime_executable) {
            process_read_roots.push(runtime_executable);
        }
    }

    let netns_launcher_path = grants.netns_launcher;
    #[cfg(target_os = "linux")]
    let netns_launcher_path = netns_launcher_path.or_else(|| {
        // Bubblewrap reuses the exact runtime grant above for its exec finalizer.
        if harn_vm::process_sandbox::active_backend_mechanism()
            == harn_vm::process_sandbox::SandboxMechanism::LinuxBubblewrap
        {
            return std::env::current_exe()
                .ok()
                .map(|path| normalize_run_workspace_root(&path).display().to_string());
        }
        None
    });

    harn_vm::orchestration::CapabilityPolicy {
        workspace_roots,
        read_only_roots: read_only_roots
            .iter()
            .map(|path| normalize_run_workspace_root(path.as_path()))
            .map(|path| path.display().to_string())
            .collect(),
        process_sandbox: Box::new(harn_vm::orchestration::ProcessSandboxPolicy {
            presets: None,
            read_roots: process_read_roots,
            write_roots: process_write_roots
                .iter()
                .map(|path| normalize_run_workspace_root(path.as_path()))
                .map(|path| path.display().to_string())
                .collect(),
            read_deny_roots: Vec::new(),
            read_deny_patterns: Vec::new(),
            closed_folders: Vec::new(),
            allow_tcp_loopback: grants.loopback,
            deny_network: false,
            unix_socket_roots: process_unix_socket_roots
                .iter()
                .map(|path| normalize_run_workspace_root(path.as_path()))
                .map(|path| path.display().to_string())
                .collect(),
            ssh_agent_socket: grants.ssh_agent_socket,
            allow_process_self_introspection: grants.self_introspection,
            // Not needed and not offered as a flag: this policy restricts no
            // capability, so its children already write their workspace, and
            // a read-only role nested under it may keep the grant for its own.
            allow_child_workspace_write: false,
            netns_launcher_path,
        }),
        side_effect_level: Some(
            if grants.http_read {
                harn_vm::tool_annotations::SideEffectLevel::NetworkRead
            } else if grants.network {
                harn_vm::tool_annotations::SideEffectLevel::Network
            } else {
                harn_vm::tool_annotations::SideEffectLevel::ProcessExec
            }
            .as_str()
            .to_string(),
        ),
        sandbox_profile: harn_vm::orchestration::SandboxProfile::Worktree,
        ..harn_vm::orchestration::CapabilityPolicy::default()
    }
}

fn normalize_run_workspace_root(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

pub(super) fn default_run_workspace_root(
    project_root: Option<&Path>,
    source_parent: &Path,
) -> PathBuf {
    project_root
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| source_parent.to_path_buf())
}

pub(super) fn run_sandbox_attestation(sandbox: &RunSandboxOptions) -> serde_json::Value {
    let active_policy = harn_vm::orchestration::current_execution_policy();
    let active = active_policy.is_some();
    let workspace_roots = active_policy
        .as_ref()
        .map(|policy| render_policy_roots(&policy.workspace_roots))
        .unwrap_or_default();
    let read_only_roots = active_policy
        .as_ref()
        .map(|policy| render_policy_roots(&policy.read_only_roots))
        .unwrap_or_default();
    let profile = active_policy
        .as_ref()
        .map(|policy| policy.sandbox_profile.as_str())
        .unwrap_or("unrestricted");
    let side_effect_level = active_policy
        .as_ref()
        .and_then(|policy| policy.side_effect_level.as_deref())
        .unwrap_or(harn_vm::tool_annotations::SideEffectLevel::MAX.as_str());
    let process_network_enabled =
        harn_vm::tool_annotations::SideEffectLevel::rank_str(side_effect_level)
            >= harn_vm::tool_annotations::SideEffectLevel::Network.rank();
    let process_network_mode = if process_network_enabled {
        active_policy
            .as_ref()
            .and_then(|policy| policy.process_network_proxy)
            .map(|_| {
                if cfg!(any(target_os = "macos", target_os = "linux")) {
                    "managed"
                } else {
                    "unsupported_fail_closed"
                }
            })
            .unwrap_or("unrestricted")
    } else {
        "denied"
    };
    let egress = if sandbox.enabled {
        "explicit_policy_required"
    } else if active {
        "host_policy"
    } else {
        "unrestricted"
    };
    let write_roots = sandbox
        .write_roots
        .iter()
        .map(|path| rendered_jail_root(path).display().to_string())
        .collect::<Vec<_>>();
    let process_read_roots = active_policy
        .as_ref()
        .map(|policy| render_policy_roots(&policy.process_sandbox.read_roots))
        .unwrap_or_default();
    let process_write_roots = active_policy
        .as_ref()
        .map(|policy| render_policy_roots(&policy.process_sandbox.write_roots))
        .unwrap_or_default();

    serde_json::json!({
        "run_default_enabled": sandbox.enabled,
        "active": active,
        "workspace_roots": workspace_roots,
        "write_roots": write_roots,
        "read_only_roots": read_only_roots,
        "process_read_roots": process_read_roots,
        "process_write_roots": process_write_roots,
        "profile": profile,
        "process_network_requested": sandbox.allow_process_network,
        "process_network_enabled": process_network_enabled,
        "process_network_mode": process_network_mode,
        "process_loopback_requested": sandbox.allow_process_loopback,
        "process_loopback_enabled": active_policy
            .as_ref()
            .is_some_and(|policy| policy.process_sandbox.allow_tcp_loopback),
        "process_unix_socket_roots": active_policy
            .as_ref()
            .map(|policy| policy.process_sandbox.unix_socket_roots.clone())
            .unwrap_or_default(),
        "process_ssh_agent_socket": active_policy
            .as_ref()
            .and_then(|policy| policy.process_sandbox.ssh_agent_socket.clone()),
        // The roots alone do not say what was enforced over them: the same
        // grant is path-scoped on one backend and serve-only on another, and
        // on a backend that refuses it the roots are still listed above.
        // Naming the disposition keeps a reader from inferring a scope from a
        // platform.
        "process_unix_socket_enforcement": active_policy
            .as_ref()
            .map(harn_vm::unix_socket_enforcement),
        // Whether this run's children may write their writable roots, and
        // whether that came from the explicit grant rather than from the
        // policy's own workspace write. A read-only role without the grant
        // reads `false` here, which is why its builds fail on the first write.
        "process_child_writes": active_policy
            .as_ref()
            .is_none_or(|policy| policy.children_may_write()),
        "process_child_workspace_write_granted": active_policy
            .as_ref()
            .is_some_and(|policy| policy.process_sandbox.allow_child_workspace_write),
        "side_effect_level": side_effect_level,
        "egress": egress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_run_discloses_nothing() {
        assert_eq!(
            sandbox_grant_disclosure(&RunSandboxOptions::default()),
            None
        );
    }

    #[test]
    fn process_network_grant_does_not_attach_an_unenforced_proxy() {
        if cfg!(target_os = "macos") {
            return;
        }
        harn_vm::reset_thread_local_state();
        let temp = tempfile::tempdir().expect("workspace");
        let mut stderr = String::new();
        let options = RunSandboxOptions::sandboxed(true);
        let _scope = install_run_sandbox_scope(&options, temp.path(), &mut stderr);
        let policy = harn_vm::orchestration::current_execution_policy().expect("policy");
        assert!(
            policy.process_network_proxy.is_none(),
            "Linux/Windows must not fail-close child exec behind a proxy they cannot enforce"
        );
        assert!(
            stderr.contains("unrestricted sockets; managed proxy needs macOS or a Linux"),
            "fail-open child sockets must be disclosed: {stderr}"
        );
        drop(_scope);
        harn_vm::reset_thread_local_state();
    }

    #[test]
    fn disabled_sandbox_discloses_nothing() {
        // `--no-sandbox` carries its own blanket warning; the grant disclosure
        // never fires for a disabled sandbox even if fields were populated.
        let mut options = RunSandboxOptions::disabled();
        options.write_roots = vec![PathBuf::from("/out/coordination")];
        assert_eq!(sandbox_grant_disclosure(&options), None);
    }

    #[test]
    fn single_write_root_names_the_delta() {
        let root = PathBuf::from("/out/coordination");
        let options = RunSandboxOptions::default().with_write_roots(vec![root.clone()]);
        // The disclosed path is the enforced jail root, which is platform
        // specific (a verbatim `\\?\` path on Windows). Derive the expectation
        // from the same renderer the production path uses so the assertion pins
        // the singular wording and composition without hard-coding a Unix-only
        // rendering.
        let expected = format!(
            "sandbox active; extra write root: {}\n",
            rendered_jail_root(&root).display()
        );
        assert_eq!(
            sandbox_grant_disclosure(&options).as_deref(),
            Some(expected.as_str()),
        );
    }

    #[test]
    fn multiple_grants_join_on_one_line() {
        let write_a = PathBuf::from("/out/a");
        let write_b = PathBuf::from("/out/b");
        let read_shared = PathBuf::from("/ref/shared");
        let options = RunSandboxOptions::sandboxed(true)
            .with_write_roots(vec![write_a.clone(), write_b.clone()])
            .with_read_only_roots(vec![read_shared.clone()]);
        // Pin the plural wording, the delta ordering (write roots, then
        // read-only, then network), and the `, ` / `; ` joins while deriving
        // each enforced jail path from the shared renderer so the test holds on
        // Windows, where jail roots render as verbatim paths.
        let network = if cfg!(target_os = "macos") {
            "subprocess network allowed"
        } else {
            "subprocess network allowed (unrestricted sockets; managed proxy needs macOS or a Linux namespace launcher)"
        };
        let expected = format!(
            "sandbox active; extra write roots: {}, {}; \
             extra read-only root: {}; {network}\n",
            rendered_jail_root(&write_a).display(),
            rendered_jail_root(&write_b).display(),
            rendered_jail_root(&read_shared).display(),
        );
        assert_eq!(
            sandbox_grant_disclosure(&options).as_deref(),
            Some(expected.as_str()),
        );
    }

    #[test]
    fn process_network_alone_is_disclosed() {
        let options = RunSandboxOptions::sandboxed(true);
        let expected = if cfg!(target_os = "macos") {
            "sandbox active; subprocess network allowed\n"
        } else {
            "sandbox active; subprocess network allowed (unrestricted sockets; managed proxy needs macOS or a Linux namespace launcher)\n"
        };
        assert_eq!(
            sandbox_grant_disclosure(&options).as_deref(),
            Some(expected),
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            sandbox_grant_disclosure(&options.with_netns_launcher(Some("/launcher".to_string())))
                .as_deref(),
            Some("sandbox active; subprocess network allowed\n"),
            "a launcher holds the child to the proxy, so the grant is not unrestricted"
        );
    }

    #[test]
    fn subprocess_roots_stay_process_only_and_are_disclosed() {
        let workspace = tempfile::tempdir().unwrap();
        let process_read = workspace.path().join("sdk");
        let process_write = workspace.path().join("cache");
        let options = RunSandboxOptions::default()
            .with_process_read_roots(vec![process_read.clone()])
            .with_process_write_roots(vec![process_write.clone()]);
        let policy = default_run_capability_policy(
            workspace.path(),
            &[],
            &[],
            &options.process_read_roots,
            &options.process_write_roots,
            &[],
            RunProcessGrants::default(),
        );

        assert_eq!(
            policy.process_sandbox.read_roots,
            vec![
                process_read.display().to_string(),
                normalize_run_workspace_root(&std::env::current_exe().unwrap())
                    .display()
                    .to_string(),
            ]
        );
        assert_eq!(
            policy.process_sandbox.write_roots,
            vec![process_write.display().to_string()]
        );
        assert_eq!(
            policy.workspace_roots,
            vec![workspace.path().display().to_string()]
        );
        assert!(policy.read_only_roots.is_empty());

        let disclosure = sandbox_grant_disclosure(&options).unwrap();
        assert!(disclosure.contains("extra subprocess write root"));
        assert!(disclosure.contains("extra subprocess read root"));
    }

    #[test]
    fn disclosure_names_the_canonical_jail_path_not_the_raw_grant() {
        // The whole point of the disclosure is precision, so a grant given
        // through a symlink or with `..` segments must be disclosed as the path
        // the sandbox actually jails to — the runtime canonicalizes at policy
        // render time — not the pre-canonical string the caller typed.
        let temp = tempfile::tempdir().expect("temp dir");
        let real = temp.path().join("real-state");
        std::fs::create_dir(&real).expect("create real dir");

        // Symlinked grant resolves to the real target it jails to.
        #[cfg(unix)]
        {
            let link = temp.path().join("link-state");
            std::os::unix::fs::symlink(&real, &link).expect("symlink");
            let jailed = rendered_jail_root(&link);
            assert_eq!(
                jailed,
                real.canonicalize().expect("canonical real"),
                "symlinked grant should jail to the real target"
            );
            let line = sandbox_grant_disclosure(
                &RunSandboxOptions::default().with_write_roots(vec![link.clone()]),
            )
            .expect("disclosure");
            assert!(
                line.contains(&jailed.display().to_string())
                    && !line.contains(&link.display().to_string()),
                "symlinked grant must disclose the canonical jail path: {line}"
            );
        }

        // A `..`-containing grant collapses to the same canonical jail path.
        let dotted = real.join("..").join("real-state");
        let jailed_dots = rendered_jail_root(&dotted);
        assert_eq!(
            jailed_dots,
            real.canonicalize().expect("canonical real"),
            "`..` grant should collapse to the real dir"
        );
        let dots_line =
            sandbox_grant_disclosure(&RunSandboxOptions::default().with_write_roots(vec![dotted]))
                .expect("disclosure");
        assert!(
            dots_line.contains(&jailed_dots.display().to_string()) && !dots_line.contains(".."),
            "`..` grant must disclose the collapsed jail path with no `..`: {dots_line}"
        );
    }
}
