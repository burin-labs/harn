//! macOS sandbox backend — `/usr/bin/sandbox-exec` wrapper rendered
//! from the active capability set.
//!
//! `sandbox-exec` is technically deprecated but remains the platform
//! mechanism most production macOS sandboxes still rely on; Apple has
//! not shipped a supported successor for non-App-Store binaries. The
//! generated profile is a tight default-deny policy with explicit
//! allow rules for the workspace roots and a small list of
//! system-read directories required to exec common binaries.
//!
//! See `docs/src/sandboxing.md` for the capability → kernel-knob
//! mapping table.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(test)]
use self::swiftpm::compatible_args as macos_sandbox_compatible_args;
use super::{
    policy_allows_child_writes, policy_allows_network,
    process_sandbox_developer_toolchain_read_roots,
    process_sandbox_package_manager_config_read_roots, process_sandbox_policy_read_roots,
    process_sandbox_policy_write_roots, process_sandbox_presets, process_sandbox_readonly_roots,
    process_sandbox_roots, process_spawn_error, spawn_error, unavailable, PrepareOutcome,
    ProcessCommandConfig, SandboxBackend,
};
use crate::orchestration::{CapabilityPolicy, ProcessSandboxPreset, SandboxProfile};
use crate::value::VmError;

mod denials;
mod nested;
mod own_listeners;
mod parent_environment;
pub(super) mod private_temp;
mod replay;
mod self_confinement;
pub(super) mod swiftpm;
mod swiftpm_toolset;
mod toolchain_roots;

const SANDBOX_EXEC_PATH: &str = "/usr/bin/sandbox-exec";

pub(super) fn check_replay_supported() -> Result<(), VmError> {
    if nested::process_is_sandboxed() {
        return Err(super::replay::relocation_unconfined(
            "cannot replay commands in a moved workspace inside an inherited macOS sandbox; its isolated filesystem boundary cannot be applied",
        ));
    }
    if !Backend::filesystem_available() {
        return Err(super::replay::relocation_unconfined(
            "cannot replay commands in a moved workspace without an available macOS filesystem sandbox",
        ));
    }
    Ok(())
}

pub(super) struct Backend;

impl SandboxBackend for Backend {
    fn name() -> &'static str {
        "macos"
    }

    fn filesystem_mechanism() -> super::SandboxMechanism {
        super::SandboxMechanism::MacosSandboxExec
    }

    fn available() -> bool {
        Path::new(SANDBOX_EXEC_PATH).exists()
    }

    fn inherits_network_grants() -> bool {
        nested::process_is_sandboxed()
    }

    fn admits_own_servers_behind_proxy() -> bool {
        own_listeners::admitted()
    }

    fn filesystem_available() -> bool {
        Self::available() && parent_environment::available()
    }

    fn filesystem_unavailable(profile: SandboxProfile) -> super::SandboxMechanismUnavailable {
        let mechanism = Self::filesystem_mechanism();
        match parent_environment::gap() {
            Some(gap) if Self::available() => {
                super::SandboxMechanismUnavailable::host_protection_unavailable(
                    mechanism, gap, profile,
                )
            }
            _ => super::SandboxMechanismUnavailable::new(
                mechanism,
                super::SandboxMechanismAvailability::AbsentOnHost,
                profile,
            ),
        }
    }

    fn confine_current_process(
        policy: &CapabilityPolicy,
    ) -> Result<super::SandboxMechanism, VmError> {
        self_confinement::confine(policy)?;
        Ok(Self::filesystem_mechanism())
    }

    fn prepare_std_command(
        program: &str,
        args: &[String],
        _command: &mut Command,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError> {
        wrap_with_sandbox_exec(program, args, policy, profile)
    }

    fn prepare_tokio_command(
        program: &str,
        args: &[String],
        _command: &mut tokio::process::Command,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<PrepareOutcome, VmError> {
        wrap_with_sandbox_exec(program, args, policy, profile)
    }

    fn run_to_output(
        program: &str,
        args: &[String],
        config: &ProcessCommandConfig,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<Output, VmError> {
        Self::run_to_output_in_session(program, args, config, policy, profile)
            .map(|(output, _)| output)
    }

    fn run_to_output_in_session(
        program: &str,
        args: &[String],
        config: &ProcessCommandConfig,
        policy: &CapabilityPolicy,
        profile: SandboxProfile,
    ) -> Result<(Output, u32), VmError> {
        let mut command = super::build_std_command::<Self>(program, args, policy, profile)?;
        super::apply_process_config(&mut command, config, Some(policy));
        let (output, session) = crate::op_interrupt::capture_output_interruptible_in_session(
            &mut command,
        )
        .map_err(|error| process_spawn_error(&error).unwrap_or_else(|| spawn_error(error)))?;
        match crate::process_sandbox::macos_wrapped_spawn_io_error(
            output.status.code().unwrap_or(-1),
            &output.stderr,
        ) {
            Some(error) => Err(spawn_error(error)),
            None => Ok((output, session)),
        }
    }
}

fn wrap_with_sandbox_exec(
    program: &str,
    args: &[String],
    policy: &CapabilityPolicy,
    profile: SandboxProfile,
) -> Result<PrepareOutcome, VmError> {
    if !Path::new(SANDBOX_EXEC_PATH).exists() {
        return unavailable(
            super::SandboxMechanism::MacosSandboxExec,
            super::SandboxMechanismAvailability::AbsentOnHost,
            profile,
        );
    }
    parent_environment::protect(profile)?;
    super::denials::refuse_limited_patterns(policy)?;
    if super::replay::boundary().is_some() {
        check_replay_supported()?;
    }
    match nested::nesting(policy) {
        nested::Nesting::NotNested => {}
        // Already confined at least as strictly: macOS would refuse a second
        // profile, so the child runs under this process's own. The program
        // still gets the arguments that adapt it to confinement.
        nested::Nesting::Inherit => {
            nested::report_inherited();
            return Ok(PrepareOutcome::WrappedExec {
                wrapper: program.to_string(),
                args: swiftpm::prepare_args(program, args, policy).map_err(|error| {
                    super::sandbox_rejection(format!(
                        "cannot prepare confined SwiftPM command: {error}"
                    ))
                })?,
            });
        }
        nested::Nesting::Unenforceable(narrowing) => {
            nested::report_unenforceable(&narrowing);
            return Err(super::sandbox_rejection(format!(
                "this process is already inside another sandbox, which allows {}; this run's \
                 policy denies that, and macOS cannot apply a second sandbox to enforce it, so \
                 the child was not started",
                narrowing.describe()
            )));
        }
    }
    hold_managed_proxy(policy)?;
    let mut profile = render_profile_for_program(policy, program);
    match own_listeners::rules(policy, &profile) {
        Some(Ok(rules)) => profile.push_str(&rules),
        Some(Err(reason)) => own_listeners::report_strict(&reason),
        None => {}
    }
    let mut wrapped_args = vec![
        "-p".to_string(),
        profile,
        "--".to_string(),
        program.to_string(),
    ];
    wrapped_args.extend(
        swiftpm::prepare_args(program, args, policy).map_err(|error| {
            super::sandbox_rejection(format!("cannot prepare confined SwiftPM command: {error}"))
        })?,
    );
    Ok(PrepareOutcome::WrappedExec {
        wrapper: SANDBOX_EXEC_PATH.to_string(),
        args: wrapped_args,
    })
}

/// A profile that grants the managed proxy's ports grants every listener on
/// them at any local address, so it is used only while a live proxy in this
/// process holds them all. Refused by name otherwise.
fn hold_managed_proxy(policy: &CapabilityPolicy) -> Result<(), VmError> {
    let grant = super::policy::ProcessNetworkGrant::for_policy(policy);
    match policy.process_network_proxy {
        Some(proxy) if grant.managed_proxy() => {
            crate::egress::hold_proxy_ports(proxy).map_err(|reason| {
                super::sandbox_rejection(format!("{reason}; the child was not started"))
            })
        }
        _ => Ok(()),
    }
}

/// Whether a child spawned under `policy` could write `target`, measured on
/// the confinement the spawn path will really apply (harn#9622).
///
/// An unsandboxed process wraps the child in the rendered profile, so that
/// profile is read. An already-sandboxed one runs the child under its own
/// inherited profile instead, so that profile is asked directly about the
/// target, and only a denial of every write operation there counts. A refused
/// spawn measures nothing.
pub(super) fn child_write_disposition(
    policy: &CapabilityPolicy,
    target: &Path,
) -> super::child_write::ChildWriteDisposition {
    use super::child_write::ChildWriteDisposition;
    match nested::nesting(policy) {
        nested::Nesting::NotNested => {
            let workspaces = process_sandbox_roots(policy);
            let denials = super::denials::Denials::of(policy, &workspaces, &[]);
            if denials
                .deny_change(&super::normalize_for_policy(target))
                .is_some()
            {
                return ChildWriteDisposition::EnforcedReadOnly;
            }
            // The profile reader knows no expressions, and the answer about
            // them is given above.
            let mut plain = policy.clone();
            plain.process_sandbox.read_deny_patterns.clear();
            plain.process_sandbox.closed_folders.clear();
            super::child_write::seatbelt_write_disposition(
                &render_profile_for_program(&plain, "/bin/sh"),
                target,
            )
        }
        nested::Nesting::Inherit => {
            // `sandbox_check` cannot be trusted on a path that does not exist:
            // measured, it reports a denial the profile does not make. An
            // ancestor is no substitute, since a rule may name the target
            // alone, so a missing target measures nothing.
            if !target.exists() {
                return ChildWriteDisposition::Unknown;
            }
            let denied = ["file-write-data", "file-write-create", "file-write-unlink"]
                .iter()
                .all(|operation| nested::outer_denies(operation, Some(target)));
            if denied {
                ChildWriteDisposition::EnforcedReadOnly
            } else {
                ChildWriteDisposition::Unknown
            }
        }
        nested::Nesting::Unenforceable(_) => ChildWriteDisposition::Unknown,
    }
}

fn render_profile_for_program(policy: &CapabilityPolicy, program: &str) -> String {
    let mut developer_toolchain_read_roots = process_sandbox_developer_toolchain_read_roots(policy);
    developer_toolchain_read_roots.extend(toolchain_roots::go_read_root(policy, program));
    // Rendered with the other toolchain reads, so the read denylist emitted at
    // the end of the profile beats these grants too (last match wins).
    developer_toolchain_read_roots.extend(
        super::read_roots::path_grants::process_sandbox_path_entry_grants(policy)
            .into_iter()
            .map(|grant| grant.root),
    );
    developer_toolchain_read_roots.sort_unstable();
    developer_toolchain_read_roots.dedup();

    render_profile_with_extra_read_roots(
        policy,
        &developer_toolchain_read_roots,
        &process_sandbox_package_manager_config_read_roots(policy),
        &super::process_sandbox_developer_toolchain_cache_roots(policy),
    )
}

#[cfg(test)]
fn render_profile(policy: &CapabilityPolicy) -> String {
    let developer_toolchain_read_roots = process_sandbox_developer_toolchain_read_roots(policy);
    let package_manager_read_roots = process_sandbox_package_manager_config_read_roots(policy);
    let developer_toolchain_cache_roots =
        super::process_sandbox_developer_toolchain_cache_roots(policy);
    render_profile_with_extra_read_roots(
        policy,
        &developer_toolchain_read_roots,
        &package_manager_read_roots,
        &developer_toolchain_cache_roots,
    )
}

fn render_profile_with_extra_read_roots(
    policy: &CapabilityPolicy,
    developer_toolchain_read_roots: &[std::path::PathBuf],
    package_manager_read_roots: &[std::path::PathBuf],
    developer_toolchain_cache_roots: &[std::path::PathBuf],
) -> String {
    // Callers may provide roots outside the normal policy-root builders (for
    // example, an isolated toolchain cache in a test or an embedder-owned
    // cache). Normalize them here as well so macOS aliases such as
    // `/var/folders` and `/private/var/folders` cannot make a broad preset
    // allow miss a narrower read-only deny.
    let developer_toolchain_read_roots = normalize_profile_roots(developer_toolchain_read_roots);
    let package_manager_read_roots = normalize_profile_roots(package_manager_read_roots);
    let developer_toolchain_cache_roots = normalize_profile_roots(developer_toolchain_cache_roots);
    let roots = process_sandbox_roots(policy);
    let read_only_roots = process_sandbox_readonly_roots(policy);
    let policy_read_roots = process_sandbox_policy_read_roots(policy);
    let policy_write_roots = process_sandbox_policy_write_roots(policy);
    // `signal` is its own SBPL operation, so `(deny default)` blocks it even
    // with `(allow process*)`. A script that backgrounds a helper and kills it
    // from a `trap` would silently fail to reap it, and the orphan keeps the
    // parent's stdout pipe open — the caller then hangs on a read that never
    // returns EOF, which reads as "the sandbox made my program hang" rather
    // than as a denial. Signalling is scoped to the sandbox the process is
    // already in, so this grants reach over its own children, not the host.
    //
    // `ipc-posix-sem` is likewise its own operation. Python's
    // `multiprocessing.Lock()` calls `sem_open`, so without it every linter or
    // test runner that fans out over a process pool fails with a bare
    // `PermissionError: [Errno 1] Operation not permitted`. Semaphore names
    // are host-global, so an unfiltered grant would let a child unlink, post,
    // or wait on another process's semaphore and break its locking. The grant
    // is limited to the `/mp-` names `multiprocessing` generates for itself.
    let mut profile = String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow process*)\n\
         (allow signal (target same-sandbox))\n\
         (allow ipc-posix-sem (ipc-posix-name-prefix \"/mp-\"))\n\
         (allow sysctl-read)\n\
         (allow file-read-metadata)\n\
         (allow file-read-data (literal \"/\"))\n",
    );
    profile.push_str(standard_device_profile_rules());
    profile.push_str(MACH_SERVICES);
    for root in preset_read_roots(policy) {
        profile.push_str(&format!(
            "(allow file-read* (subpath \"{}\"))\n",
            sandbox_profile_escape(&root.display().to_string())
        ));
    }
    for root in developer_toolchain_read_roots
        .iter()
        .chain(developer_toolchain_cache_roots.iter())
    {
        profile.push_str(&format!(
            "(allow file-read* (subpath \"{}\"))\n",
            sandbox_profile_escape(&root.display().to_string())
        ));
    }
    // Process-only read roots and Harn read-only roots are granted read but
    // never write — the write block below iterates only writable roots.
    for root in roots
        .iter()
        .chain(read_only_roots.iter())
        .chain(policy_read_roots.iter())
        .chain(package_manager_read_roots.iter())
    {
        profile.push_str(&format!(
            "(allow file-read* (subpath \"{}\"))\n",
            sandbox_profile_escape(&root.display().to_string())
        ));
    }
    if policy_allows_child_writes(policy) {
        for root in preset_write_roots(policy) {
            profile.push_str(&format!(
                "(allow file-read* (subpath \"{}\"))\n",
                sandbox_profile_escape(&root.display().to_string())
            ));
        }
        for root in &policy_write_roots {
            profile.push_str(&format!(
                "(allow file-read* (subpath \"{}\"))\n",
                sandbox_profile_escape(&root.display().to_string())
            ));
        }
        // `(allow file-write*)` with no filter is an unqualified grant, so the
        // aggregate rule is emitted only when it names at least one root. A
        // policy with no preset, policy, or cache write roots can still write
        // its workspace roots below, and nothing else.
        let aggregate_write_roots: Vec<_> = preset_write_roots(policy)
            .into_iter()
            .chain(policy_write_roots.iter().cloned())
            .chain(developer_toolchain_cache_roots.iter().cloned())
            .collect();
        if !aggregate_write_roots.is_empty() {
            profile.push_str("(allow file-write*");
            for root in &aggregate_write_roots {
                profile.push_str(&format!(
                    " (subpath \"{}\")",
                    sandbox_profile_escape(&root.display().to_string())
                ));
            }
            profile.push_str(")\n");
        }
        for root in &roots {
            profile.push_str(&format!(
                "(allow file-write* (subpath \"{}\"))\n",
                sandbox_profile_escape(&root.display().to_string())
            ));
        }
        // A read-only root nested under a writable workspace root would
        // otherwise inherit write from the broad allow above —
        // `sandbox-exec` is last-match-wins, so an explicit deny emitted
        // *after* every write allow re-asserts hermetic read-only scope
        // even when the lists are not disjoint. The deny is a no-op for
        // disjoint read-only roots (which never received a write allow).
        //
        // Exception: a read-only root that coincides with or nests under a
        // developer-toolchain cache-write root is NOT re-denied. A host may
        // list a cache/dependency path (e.g. `~/.cargo/registry`, `~/go/pkg/mod`)
        // read-only so the agent can browse dependency sources; but the
        // toolchain must WRITE that same cache while it builds, and the preset
        // granted it write above. Last-match-wins would otherwise cancel that
        // grant, breaking the build with a misleading toolchain error
        // (`operation not permitted`, or Go's "not in std"). The cache preset's
        // write intent wins for its own roots; a read-only root OUTSIDE every
        // cache root (a vendored dir, a workspace subtree) is still re-denied.
        for root in read_only_roots
            .iter()
            .chain(package_manager_read_roots.iter())
        {
            if developer_toolchain_cache_roots
                .iter()
                .any(|cache| root.starts_with(cache))
            {
                continue;
            }
            for path in sandbox_profile_path_aliases(&root.display().to_string()) {
                profile.push_str(&format!(
                    "(deny file-write* (subpath \"{}\"))\n",
                    sandbox_profile_escape(&path)
                ));
            }
        }
        // A read-only root that *contains* an explicitly granted write root is
        // the mirror of the nesting handled above, and last-match-wins would
        // otherwise let the broad deny revoke the narrow grant. A policy that
        // says "read anywhere, write here" is coherent and common — it is the
        // only way to scope Harn's own file builtins without also deciding
        // where a subprocess may write — so re-assert the specific grant after
        // the broad deny. Grants disjoint from every read-only root re-emit an
        // allow they already had, which is a no-op.
        for root in granted_write_roots(&roots, &policy_write_roots, policy)
            .iter()
            .filter(|root| {
                read_only_roots
                    .iter()
                    .any(|read_only| root.starts_with(read_only))
            })
        {
            profile.push_str(&format!(
                "(allow file-write* (subpath \"{}\"))\n",
                sandbox_profile_escape(&root.display().to_string())
            ));
        }
        // Standard process I/O devices are not workspace filesystem mutations
        // (see `check_fs_path_scope`, which exempts them on the Harn side).
        // They are emitted at the top of the profile too; a broad read-only
        // root would otherwise deny `/dev/null` and break any child that opens
        // it, which is a confusing way to learn a read root was too wide.
        profile.push_str(standard_device_profile_rules());
    }
    use super::policy::ProcessNetworkGrant;
    let network = ProcessNetworkGrant::for_policy(policy);
    // Local test servers need bind/listen and accept. Permission to listen is
    // not permission to connect, so it never widens a managed proxy's reach.
    if matches!(network, ProcessNetworkGrant::Loopback { .. }) {
        profile.push_str("(allow network-bind (local ip \"localhost:*\"))\n");
        profile.push_str("(allow network-inbound (local ip \"localhost:*\"))\n");
    }
    match network {
        // Seatbelt's `localhost` is every address of this host, so a port rule
        // also matches other listeners on that port. `tcp4` keeps out the
        // separate IPv6 and UDP port spaces, and the proxy claims its ports on
        // every local IPv4 address (`egress::proxy_ports`), which the spawn
        // path confirms before this profile is used.
        ProcessNetworkGrant::Public { proxy: Some(proxy) }
        | ProcessNetworkGrant::Loopback { proxy: Some(proxy) } => {
            for port in [proxy.http_port, proxy.socks_port] {
                profile.push_str(&format!(
                    "(allow network-outbound (remote tcp4 \"localhost:{port}\"))\n"
                ));
            }
        }
        ProcessNetworkGrant::Public { proxy: None } => profile.push_str("(allow network*)\n"),
        // Match the remote endpoint on outbound. A `local ip` outbound filter
        // also matches an unbound socket's wildcard source and would silently
        // admit remote egress.
        ProcessNetworkGrant::Loopback { proxy: None } => {
            profile.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
        }
        ProcessNetworkGrant::Denied => {}
    }
    // Unix-domain sockets are filtered by the socket file's path, so a
    // `subpath` filter on the three socket operations admits exactly the
    // sockets under the granted roots and nothing over IP: `subpath` never
    // matches an inet endpoint, and the loopback block above never matches a
    // socket file. Creating the socket (`socket(2)`) is not filtered; the
    // bind or connect is, which is where a build server dies today with a
    // bare EPERM. Both spellings of a `/tmp`- or `/var`-rooted path are
    // emitted for the same reason the write denies emit them.
    //
    // Sockets under the session temp dir come only with an explicit grant: the
    // dir is shared by every run in the workspace, so socket IPC there is the
    // host's decision, not a side effect of write access. A daemon
    // that binds under the host's shared temp dirs instead (sbt's boot server
    // under `/tmp/bsbt`) needs that root named in the grant.
    //
    // Binding creates the socket file, which is a file-write the bind rule
    // does not carry. A root outside every writable root therefore also gets
    // creation and removal, narrowed to socket vnodes so the root does not
    // become a place to write ordinary files.
    for root in unix_socket_profile_roots(policy) {
        for path in sandbox_profile_path_aliases(&root.display().to_string()) {
            let escaped = sandbox_profile_escape(&path);
            profile.push_str(&format!(
                "(allow network-bind (subpath \"{escaped}\"))\n\
                 (allow network-inbound (subpath \"{escaped}\"))\n\
                 (allow network-outbound (subpath \"{escaped}\"))\n\
                 (allow file-write-create file-write-unlink \
                 (require-all (subpath \"{escaped}\") (vnode-type SOCKET)))\n"
            ));
        }
    }
    // The read denylist is emitted LAST, after every allow in this function.
    //
    // `sandbox-exec` is last-match-wins, so position is the enforcement: a deny
    // written here beats the preset allows, the workspace and read-only allows,
    // the policy read roots, and the write block's read re-grants. That ordering
    // is the requirement, not an optimization: `PackageManagerConfig` grants
    // credential-bearing roots such as `~/.config/composer`, so a denial that
    // competed with presets instead of beating them would never fire on the
    // paths it exists for.
    //
    // Metadata has its own global grant, so append_read_denial names that
    // operation explicitly as well as denying the read family.
    //
    // A read deny alone does not hold inside a writable root: the child could
    // rename the denied path, or any directory above it, and read it under the
    // new name (harn#9788). `file-write-unlink` covers rename, so denying it on
    // the denied subtree and on each directory above holds the denial while
    // every other entry in those directories stays writable. The subtree also
    // refuses every other write, so a denied path cannot be changed either.
    // Create and unlink are named because the socket grant above names them,
    // which a wildcard denial does not outrank.
    let mut writable = policy_write_roots;
    writable.extend(preset_write_roots(policy).iter().map(PathBuf::from));
    writable.extend(developer_toolchain_cache_roots);
    let denied = super::denials::Denials::of(policy, &roots, &writable);
    if denials::append(&mut profile, &denied).is_err() {
        // `refuse_limited_patterns` stops such a spawn; no other caller may
        // take this profile for one that holds the pattern.
        profile.push_str("(deny file-read* file-write*)\n");
    }
    // A per-spawn directory may hold a socket that serves a login (a granted
    // git's credential socket), so no confined child connects to anything
    // there, whatever network or socket roots it was granted above.
    if let Some(root) = super::workspace_env::grant_spawn::denied_read_root() {
        for path in sandbox_profile_path_aliases(&root.display().to_string()) {
            profile.push_str(&format!(
                "(deny network-outbound (subpath \"{}\"))\n",
                sandbox_profile_escape(&path)
            ));
        }
    }
    // A granted spawn re-reads its own private directory inside the denied
    // per-spawn root. Later rules win, so this follows the denials, and it
    // names only that one directory. The denial names metadata on its own,
    // which a wildcard read grant does not outrank, so the grant names it too:
    // without it the directory reads but cannot be listed or stat'd, and a
    // granted git refuses it as "not a git repository". Resolving the
    // directory's real path also stats the per-spawn root itself, which is
    // allowed as that one literal: its listing stays denied.
    if let Some(own) = super::workspace_env::grant_spawn::own_spawn_read_root() {
        for path in sandbox_profile_path_aliases(&own.display().to_string()) {
            let escaped = sandbox_profile_escape(&path);
            profile.push_str(&format!(
                "(allow file-read* (subpath \"{escaped}\"))\n\
                 (allow file-read-metadata (subpath \"{escaped}\"))\n"
            ));
            if let Some(root) = std::path::Path::new(&path).parent() {
                profile.push_str(&format!(
                    "(allow file-read-metadata (literal \"{}\"))\n",
                    sandbox_profile_escape(&root.display().to_string())
                ));
            }
        }
        // A granted git asks its own per-spawn credential socket for its login.
        let socket = own.join(super::workspace_env::git_network::CREDENTIAL_SOCKET);
        for path in sandbox_profile_path_aliases(&socket.display().to_string()) {
            profile.push_str(&format!(
                "(allow network-outbound (literal \"{}\"))\n",
                sandbox_profile_escape(&path)
            ));
        }
    }
    for root in super::workspace_env::grant_spawn::own_spawn_write_roots() {
        for path in sandbox_profile_path_aliases(&root.display().to_string()) {
            let escaped = sandbox_profile_escape(&path);
            profile.push_str(&format!(
                "(allow file-read* file-write* (subpath \"{escaped}\"))\n\
                 (allow file-write-create file-write-unlink (subpath \"{escaped}\"))\n\
                 (deny file-write-unlink (literal \"{escaped}\"))\n"
            ));
        }
    }
    if let Some(socket) = &policy.process_sandbox.ssh_agent_socket {
        for path in sandbox_profile_path_aliases(socket) {
            let escaped = sandbox_profile_escape(&path);
            profile.push_str(&format!(
                "(allow network-outbound (literal \"{escaped}\"))\n\
                 (allow file-read-metadata (require-all (literal \"{escaped}\") (vnode-type SOCKET)))\n"
            ));
        }
    }
    replay::append_boundary(&mut profile);
    profile
}

fn append_read_denial(profile: &mut String, filter: &str) {
    // An operation-specific metadata grant outranks a wildcard read denial.
    profile.push_str(&format!(
        "(deny file-read* {filter})\n(deny file-read-metadata {filter})\n"
    ));
}

fn normalize_profile_roots(roots: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    roots
        .iter()
        .map(|root| super::normalize_for_policy(root))
        .collect()
}

fn preset_read_roots(policy: &CapabilityPolicy) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for preset in process_sandbox_presets(policy) {
        match preset {
            ProcessSandboxPreset::SystemRuntime => {
                roots.extend(
                    [
                        "/bin",
                        "/etc",
                        "/Library",
                        "/opt/homebrew",
                        "/private/etc",
                        "/private/var/select",
                        "/System",
                        "/usr",
                        "/var/select",
                    ]
                    .map(PathBuf::from),
                );
                // These resources already live under the preset's /etc and
                // /usr roots, but Seatbelt checks their resolved symlink
                // targets under /private/var. Admit only the actual public
                // resource, never the containing private directory.
                roots.extend(
                    ["/etc/resolv.conf", "/usr/share/zoneinfo"]
                        .into_iter()
                        .filter_map(|path| std::fs::canonicalize(path).ok()),
                );
            }
            ProcessSandboxPreset::DeveloperToolchains => roots.extend(
                [
                    "/Applications",
                    "/Library/Developer",
                    "/System/Library/Developer",
                ]
                .map(PathBuf::from),
            ),
            ProcessSandboxPreset::PackageManagerConfig => {}
            ProcessSandboxPreset::UserTemp => {}
        }
    }
    roots.sort_unstable();
    roots.dedup();
    roots
}

/// Every path this profile has explicitly granted write access to.
///
/// Used to re-assert those grants after a broader read-only deny. Preset roots
/// are included because a policy that opts into `UserTemp` and then declares a
/// wide read-only root still means for the temp dir to be writable.
fn granted_write_roots(
    workspace_roots: &[std::path::PathBuf],
    policy_write_roots: &[std::path::PathBuf],
    policy: &CapabilityPolicy,
) -> Vec<std::path::PathBuf> {
    let mut granted = workspace_roots.to_vec();
    granted.extend(policy_write_roots.iter().cloned());
    granted.extend(preset_write_roots(policy));
    granted.sort();
    granted.dedup();
    granted
}

fn preset_write_roots(policy: &CapabilityPolicy) -> Vec<std::path::PathBuf> {
    if process_sandbox_presets(policy).contains(&ProcessSandboxPreset::UserTemp) {
        user_temp_roots(policy)
    } else {
        Vec::new()
    }
}

/// The session's own temp dir, which the child's `TMPDIR`, `TMP`, and `TEMP`
/// name, including Foundation's native temporary-directory lookup. Not the host's
/// shared temp dirs: `/tmp` and `/var/folders` hold every other process's
/// files, so granting them lets a confined child read and overwrite its
/// neighbours'. Caches that default there are moved into the runtime dir by
/// the child's environment instead.
fn user_temp_roots(policy: &CapabilityPolicy) -> Vec<std::path::PathBuf> {
    // Provision before a server confines itself: subsequent spawns can read
    // the existing alias without modifying the ungranted shared parent.
    let _ = private_temp::prepare(policy);
    super::workspace_local_tmpdir(policy).into_iter().collect()
}

/// Socket-file roots the profile will admit: the explicit grant, plus the
/// UserTemp roots when that preset is on and the grant is non-empty. The temp
/// dir is shared by every run in the workspace, so socket IPC there stays a
/// host decision; a host running JVM tests (whose attach socket binds there)
/// grants a socket root.
fn unix_socket_profile_roots(policy: &CapabilityPolicy) -> Vec<std::path::PathBuf> {
    let mut roots: Vec<std::path::PathBuf> = policy
        .process_sandbox
        .unix_socket_roots
        .iter()
        .map(std::path::PathBuf::from)
        .collect();
    if !roots.is_empty()
        && process_sandbox_presets(policy).contains(&ProcessSandboxPreset::UserTemp)
    {
        roots.extend(user_temp_roots(policy));
    }
    super::policy_projection::host_resolved_roots(
        policy,
        roots,
        super::policy_projection::RootUse::Write,
    )
}

fn sandbox_profile_escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// macOS exposes `/tmp` and parts of `/var` through both logical and
/// `/private` paths. Seatbelt evaluates those spellings independently, so a
/// writable alias can bypass a deny rule emitted for only one spelling.
pub(super) fn sandbox_profile_path_aliases(path: &str) -> Vec<String> {
    let mut aliases = vec![path.to_string()];
    if path == "/tmp" || path.starts_with("/tmp/") || path == "/var" || path.starts_with("/var/") {
        aliases.push(format!("/private{path}"));
    } else if path == "/private/tmp"
        || path.starts_with("/private/tmp/")
        || path == "/private/var"
        || path.starts_with("/private/var/")
    {
        aliases.push(path.replacen("/private", "", 1));
    }
    aliases.sort_unstable();
    aliases.dedup();
    aliases
}

fn standard_device_profile_rules() -> &'static str {
    // Keep this aligned with `is_standard_io_device` in `mod.rs`, but include
    // common read-only entropy/zero devices that language runtimes and test
    // harnesses legitimately open while still avoiding a broad `/dev` grant.
    "(allow file-read* \
       (literal \"/dev/null\") \
       (literal \"/dev/zero\") \
       (literal \"/dev/random\") \
       (literal \"/dev/urandom\") \
       (literal \"/dev/stdin\") \
       (literal \"/dev/stdout\") \
       (literal \"/dev/stderr\") \
       (subpath \"/dev/fd\"))\n\
     (allow file-write* \
       (literal \"/dev/null\") \
       (literal \"/dev/stdout\") \
       (literal \"/dev/stderr\") \
       (subpath \"/dev/fd\"))\n"
}

/// The system services a confined command may look up. A service runs
/// outside the command's profile, so only services a command needs are
/// reachable, as defense in depth. Seeded from the Chromium and
/// OpenAI Codex CLI Seatbelt base policies, then trimmed and extended by the
/// lookups that Rust, Go, Node, Python, Swift, Xcode tools and git, including
/// its keychain credential helper, make on macOS.
const MACH_SERVICES: &str = "(allow mach-lookup\n\
       (global-name \"com.apple.system.opendirectoryd.libinfo\")\n\
       (global-name \"com.apple.system.opendirectoryd.membership\")\n\
       (global-name \"com.apple.system.DirectoryService.libinfo_v1\")\n\
       (global-name \"com.apple.bsd.dirhelper\")\n\
       (global-name \"com.apple.system.notification_center\")\n\
       (global-name \"com.apple.logd\")\n\
       (global-name \"com.apple.logd.events\")\n\
       (global-name \"com.apple.system.logger\")\n\
       (global-name \"com.apple.analyticsd\")\n\
       (global-name \"com.apple.analyticsd.messagetracer\")\n\
       (global-name \"com.apple.cfprefsd.daemon\")\n\
       (global-name \"com.apple.cfprefsd.agent\")\n\
       (global-name \"com.apple.SecurityServer\")\n\
       (global-name \"com.apple.securityd.xpc\")\n\
       (global-name \"com.apple.trustd\")\n\
       (global-name \"com.apple.trustd.agent\")\n\
       (global-name \"com.apple.ocspd\")\n\
       (global-name \"com.apple.TrustEvaluationAgent\")\n\
       (global-name \"com.apple.SystemConfiguration.configd\")\n\
       (global-name \"com.apple.SystemConfiguration.DNSConfiguration\")\n\
       (global-name \"com.apple.FSEvents\")\n\
       (global-name \"com.apple.security.syspolicy.exec\")\n\
       (global-name \"com.apple.secinitd\")\n\
       (global-name \"com.apple.PowerManagement.control\"))\n";

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "macos/write_roots_tests.rs"]
mod write_roots_tests;

#[cfg(test)]
#[path = "macos/external_root_tests.rs"]
mod external_root_tests;

#[cfg(test)]
#[path = "macos/mach_services_tests.rs"]
mod mach_services_tests;

#[cfg(test)]
#[path = "macos/socket_root_tests.rs"]
mod socket_root_tests;

#[cfg(test)]
#[path = "macos/child_write_nested_tests.rs"]
mod child_write_nested_tests;

#[cfg(test)]
#[path = "macos/writable_denial_tests.rs"]
mod writable_denial_tests;

#[cfg(test)]
#[path = "macos/parent_environment_tests.rs"]
mod parent_environment_tests;

#[cfg(test)]
#[path = "macos/system_runtime_read_tests.rs"]
mod system_runtime_read_tests;
