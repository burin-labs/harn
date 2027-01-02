use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub const HARN_STATE_DIR_ENV: &str = "HARN_STATE_DIR";
pub const HARN_RUN_DIR_ENV: &str = "HARN_RUN_DIR";
/// Where a run keeps its records. A spawn that changes one changes both.
pub(crate) const RECORD_ENV_KEYS: [&str; 2] = [HARN_STATE_DIR_ENV, HARN_RUN_DIR_ENV];
pub const HARN_WORKTREE_DIR_ENV: &str = "HARN_WORKTREE_DIR";
/// Overrides where the memory builtins keep their event log and vector cache.
///
/// Memory does not live under `HARN_STATE_DIR`: it resolves source-relative and
/// defaults to `.harn/memory` beside the running script. A caller that isolates
/// state therefore has to isolate memory as a second, separate act.
pub const HARN_MEMORY_ROOT_ENV: &str = "HARN_MEMORY_ROOT";
const NEXTEST_ENV: &str = "NEXTEST";
const NEXTEST_RUN_ID_ENV: &str = "NEXTEST_RUN_ID";
const NEXTEST_BINARY_ID_ENV: &str = "NEXTEST_BINARY_ID";
const NEXTEST_TEST_NAME_ENV: &str = "NEXTEST_TEST_NAME";
const NEXTEST_ATTEMPT_ID_ENV: &str = "NEXTEST_ATTEMPT_ID";

/// Directory name of the default run root, `<base>/.harn-runs`.
pub const DEFAULT_RUN_DIR_NAME: &str = ".harn-runs";

/// Names of runtime-owned entries inside a state root. User-authored entries,
/// such as `skills`, are deliberately not included.
pub const CHECKPOINTS_DIR: &str = "checkpoints";
pub const HOSTLIB_STATE_DIR: &str = "state";
pub const METADATA_DIR: &str = "metadata";
pub const EVENTS_DIR: &str = "events";
pub const WORKFLOWS_DIR: &str = "workflows";
pub const WORKTREES_DIR: &str = "worktrees";
pub const CACHE_DIR: &str = "cache";
pub const MEMORY_DIR: &str = "memory";
pub const LOCAL_DIR: &str = "local";
pub const POOLS_DIR: &str = "pools";
pub const LOGS_DIR: &str = "logs";
pub const WORKERS_DIR: &str = "workers";
pub const RECEIPTS_DIR: &str = "receipts";
pub const HOSTLIB_TESTS_DIR: &str = "hostlib-tests";
pub const DEFAULT_ORCHESTRATOR_PATH: &str = ".harn/orchestrator";
pub const DEFAULT_SKILLS_CACHE_PATH: &str = ".harn/skills-cache";
pub const DEFAULT_FLOW_DATABASE_PATH: &str = ".harn/flow.sqlite";
pub const STORE_FILE: &str = "store.json";
pub const EVENTS_DATABASE: &str = "events.sqlite";
pub const RATE_LIMIT_DATABASE: &str = "rate-limits.sqlite";
pub const LLM_RATE_LIMIT_DATABASE: &str = "llm-rate-limits.sqlite";
pub const RUNTIME_STATE_DIRECTORIES: &[&str] = &[
    HOSTLIB_STATE_DIR,
    CHECKPOINTS_DIR,
    METADATA_DIR,
    EVENTS_DIR,
    WORKFLOWS_DIR,
    WORKTREES_DIR,
    crate::conditional_replace::CONDITIONAL_REPLACE_LOCK_DIRECTORY,
    CACHE_DIR,
    MEMORY_DIR,
    LOCAL_DIR,
    POOLS_DIR,
    LOGS_DIR,
    WORKERS_DIR,
    RECEIPTS_DIR,
    HOSTLIB_TESTS_DIR,
    crate::tenant::TENANT_REGISTRY_DIR,
    harn_modules::package_snapshot::PACKAGE_GENERATIONS_DIR,
    harn_modules::package_snapshot::LEGACY_PACKAGES_DIR,
];
pub const RUNTIME_STATE_FILES: &[&str] = &[
    STORE_FILE,
    harn_modules::package_snapshot::PACKAGE_CURRENT_FILE,
    harn_modules::package_snapshot::PACKAGE_PUBLICATION_LOCK_FILE,
    harn_modules::package_snapshot::PACKAGE_INSTALL_LOCK_FILE,
    harn_modules::package_snapshot::PACKAGE_MANIFEST_LOCK_FILE,
    harn_modules::package_snapshot::PROJECT_MUTATION_LOCK_FILE,
];
pub const RUNTIME_STATE_DATABASES: &[&str] = &[
    EVENTS_DATABASE,
    RATE_LIMIT_DATABASE,
    LLM_RATE_LIMIT_DATABASE,
];

/// Concrete entries owned by the runtime, including SQLite's sidecars.
pub fn owned_state_paths(state_root: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = RUNTIME_STATE_DIRECTORIES
        .iter()
        .chain(RUNTIME_STATE_FILES)
        .map(|name| state_root.join(name))
        .collect();
    for name in RUNTIME_STATE_DATABASES {
        paths.extend(harn_sqlite::database_runtime_paths(&state_root.join(name)));
    }
    paths.extend(harn_session_store::sqlite::session_store_runtime_paths(
        &state_root.join(harn_session_store::SESSION_STORE_DATABASE_FILE),
    ));
    paths
}

/// Runtime outputs whose default location is relative to the project root.
pub fn owned_project_paths(root: &Path) -> Vec<PathBuf> {
    let activation = root.join(harn_modules::package_snapshot::PERSONA_ACTIVATION_DIR);
    let mut paths = vec![
        root.join(DEFAULT_RUN_DIR_NAME),
        root.join(DEFAULT_ORCHESTRATOR_PATH),
        root.join(DEFAULT_SKILLS_CACHE_PATH),
        activation.join(harn_modules::package_snapshot::PERSONA_ACTIVATION_FILE),
        activation.join(harn_modules::package_snapshot::PERSONA_ACTIVATION_LOCK_FILE),
    ];
    paths.extend(harn_sqlite::database_runtime_paths(
        &root.join(DEFAULT_FLOW_DATABASE_PATH),
    ));
    paths
}

/// The first link on the way from the `.harn` or `.harn-runs` directory that
/// contains `folder` down to `folder` itself. `None` when there is none, or
/// when the caller chose a location outside those directories.
///
/// Cleanup must not go through one: what lies behind it is not Harn's. The
/// project root may itself be reached through a link.
pub fn linked_state_folder(folder: &Path) -> Option<PathBuf> {
    // Collecting drops a trailing separator, which would resolve the link.
    let folder: PathBuf = folder.components().collect();
    let top = folder.ancestors().find(|path| {
        path.file_name()
            .is_some_and(|name| name == ".harn" || name == DEFAULT_RUN_DIR_NAME)
    })?;
    folder
        .ancestors()
        .take_while(|path| path.starts_with(top))
        .filter(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_symlink())
        })
        .last()
        .map(Path::to_path_buf)
}

pub(crate) const SELF_IGNORE_CONTENTS: &str = "# Created by Harn; safe to delete.\n*\n";

/// Give a Harn-owned directory inside someone's checkout a `.gitignore` that
/// ignores everything in it, so its contents never show in `git status`.
///
/// An existing `.gitignore` is left as it is: a person who wrote one there
/// decided what that directory tracks.
pub fn ensure_self_ignored_dir(dir: &Path) -> std::io::Result<()> {
    let opened = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(".gitignore"));
    match opened {
        Ok(mut file) => std::io::Write::write_all(&mut file, SELF_IGNORE_CONTENTS.as_bytes()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

/// Self-ignore the default run root that contains `written`, if any.
///
/// Called after a record lands under it. Only the default `.harn-runs` name is
/// Harn's to hide: an explicit `HARN_RUN_DIR` is a directory the caller chose,
/// and may be one they mean to keep. Best effort, because a record that was
/// written must not fail on its ignore file.
pub fn self_ignore_default_run_root(written: &Path) {
    let root = written
        .ancestors()
        .find(|dir| dir.file_name() == Some(std::ffi::OsStr::new(DEFAULT_RUN_DIR_NAME)));
    if let Some(root) = root {
        let _ = ensure_self_ignored_dir(root);
    }
}

/// Prepare a record's parent before any record or transcript writes. Shared
/// temporary stores require a private directory owned by the effective user.
pub(crate) fn prepare_run_record_parent(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};

        if let Ok(temporary) = std::env::temp_dir().canonicalize() {
            // SAFETY: geteuid has no arguments or preconditions.
            let uid = unsafe { libc::geteuid() };
            let private = temporary.join(format!("harn-user-{uid}"));
            if path.starts_with(&private) {
                // TMPDIR is a launcher-selected root, including Harn's
                // workspace-local temp directory. Validate the namespace we
                // own without reclassifying the launcher's workspace policy.
                match std::fs::DirBuilder::new().mode(0o700).create(&private) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error),
                }
                let metadata = std::fs::symlink_metadata(&private)?;
                if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "shared-temp run directory must be private, owned by the effective user, and not a symlink",
                    ));
                }
            }
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        self_ignore_default_run_root(parent);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn test_env_lock() -> &'static std::sync::Mutex<()> {
    use std::sync::{Mutex, OnceLock};
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn resolve_root_value(base_dir: &Path, env_value: Option<&str>, default_relative: &str) -> PathBuf {
    match env_value {
        Some(value) if !value.trim().is_empty() => {
            let candidate = PathBuf::from(value);
            if candidate.is_absolute() {
                candidate
            } else {
                base_dir.join(candidate)
            }
        }
        _ => base_dir.join(default_relative),
    }
}

pub fn state_root(base_dir: &Path) -> PathBuf {
    if let Some(root) = crate::persistent_state::current_persistent_state_root() {
        return root;
    }
    let state_env_value = std::env::var(HARN_STATE_DIR_ENV).ok();
    state_root_value(
        base_dir,
        state_env_value.as_deref(),
        nextest_attempt_root().as_deref(),
    )
}

pub(crate) fn captured_state_root(
    base_dir: &Path,
    launcher: &crate::security::LauncherEnvironment,
) -> PathBuf {
    if let Some(root) = launcher
        .captured_value("HARN_SESSION_STORE_ROOT")
        .filter(|root| !root.trim().is_empty())
    {
        return resolve_root_value(base_dir, Some(root), ".").join(".harn");
    }
    state_root_value(base_dir, launcher.captured_value(HARN_STATE_DIR_ENV), None)
}

/// Resolve the state root for a path stored in a portable record.
pub fn state_root_reference(base_dir: &Path) -> PathBuf {
    if let Some(root) = crate::persistent_state::current_persistent_state_root() {
        return root;
    }
    let state_env_value = std::env::var(HARN_STATE_DIR_ENV).ok();
    root_reference_value(
        base_dir,
        state_env_value.as_deref(),
        ".harn",
        nextest_attempt_root().as_deref(),
        None,
    )
}

pub fn run_root(base_dir: &Path) -> PathBuf {
    let run_env_value = std::env::var(HARN_RUN_DIR_ENV).ok();
    crate::run_tape::branch_path(
        run_root_value(
            base_dir,
            run_env_value.as_deref(),
            nextest_attempt_root().as_deref(),
        ),
        "run records",
    )
}

/// Resolve the run root for a path stored in a portable record.
///
/// The ordinary checkout-local default remains the relative `.harn-runs`
/// reference existing records use. An explicit override or an isolated test
/// attempt names a different physical root and therefore remains absolute.
pub fn run_root_reference(base_dir: &Path) -> PathBuf {
    let run_env_value = std::env::var(HARN_RUN_DIR_ENV).ok();
    root_reference_value(
        base_dir,
        run_env_value.as_deref(),
        DEFAULT_RUN_DIR_NAME,
        nextest_attempt_root().as_deref(),
        Some("runs"),
    )
}

fn worktree_root_value(
    base_dir: &Path,
    state_env_value: Option<&str>,
    worktree_env_value: Option<&str>,
    nextest_root: Option<&Path>,
) -> PathBuf {
    match worktree_env_value {
        Some(value) if !value.trim().is_empty() => {
            let candidate = PathBuf::from(value);
            if candidate.is_absolute() {
                candidate
            } else {
                base_dir.join(candidate)
            }
        }
        _ => state_root_value(base_dir, state_env_value, nextest_root).join(WORKTREES_DIR),
    }
}

pub fn worktree_root(base_dir: &Path) -> PathBuf {
    let state_env_value = std::env::var(HARN_STATE_DIR_ENV).ok();
    let worktree_env_value = std::env::var(HARN_WORKTREE_DIR_ENV).ok();
    if worktree_env_value
        .as_deref()
        .is_none_or(|value| value.trim().is_empty())
    {
        if let Some(root) = crate::persistent_state::current_persistent_state_root() {
            return root.join(WORKTREES_DIR);
        }
    }
    worktree_root_value(
        base_dir,
        state_env_value.as_deref(),
        worktree_env_value.as_deref(),
        nextest_attempt_root().as_deref(),
    )
}

pub fn store_path(base_dir: &Path) -> PathBuf {
    state_root(base_dir).join(STORE_FILE)
}

pub fn checkpoint_dir(base_dir: &Path) -> PathBuf {
    state_root(base_dir).join(CHECKPOINTS_DIR)
}

pub fn metadata_dir(base_dir: &Path) -> PathBuf {
    state_root(base_dir).join(METADATA_DIR)
}

pub fn event_log_dir(base_dir: &Path) -> PathBuf {
    event_log_dir_at_state_root(&state_root(base_dir))
}

pub fn event_log_sqlite_path(base_dir: &Path) -> PathBuf {
    event_log_sqlite_path_at_state_root(&state_root(base_dir))
}

/// Event-log directory under an already-resolved state root.
///
/// Callers that own their state root exactly — an orchestrator told where to
/// keep its state, an embedder running concurrent isolated VMs — use this and
/// the sibling sqlite helper instead of the `base_dir` forms, which route
/// through [`state_root`] and therefore let an absolute `HARN_STATE_DIR`
/// discard the caller's path entirely.
pub fn event_log_dir_at_state_root(state_root: &Path) -> PathBuf {
    state_root.join(EVENTS_DIR)
}

/// Sqlite event-log path under an already-resolved state root. See
/// [`event_log_dir_at_state_root`].
pub fn event_log_sqlite_path_at_state_root(state_root: &Path) -> PathBuf {
    state_root.join(EVENTS_DATABASE)
}

pub fn workflow_dir(base_dir: &Path) -> PathBuf {
    state_root(base_dir).join(WORKFLOWS_DIR)
}

fn state_root_value(
    base_dir: &Path,
    state_env_value: Option<&str>,
    nextest_root: Option<&Path>,
) -> PathBuf {
    attempt_scoped_root_value(base_dir, state_env_value, ".harn", nextest_root, None)
}

fn run_root_value(
    base_dir: &Path,
    run_env_value: Option<&str>,
    nextest_root: Option<&Path>,
) -> PathBuf {
    if env_value_is_default(run_env_value) && nextest_root.is_none() {
        return default_run_root(base_dir);
    }
    attempt_scoped_root_value(
        base_dir,
        run_env_value,
        DEFAULT_RUN_DIR_NAME,
        nextest_root,
        Some("runs"),
    )
}

fn root_reference_value(
    base_dir: &Path,
    explicit_value: Option<&str>,
    default_relative: &str,
    nextest_root: Option<&Path>,
    nextest_child: Option<&str>,
) -> PathBuf {
    if env_value_is_default(explicit_value) && nextest_root.is_none() {
        if default_relative == DEFAULT_RUN_DIR_NAME {
            let root = default_run_root(base_dir);
            if root != base_dir.join(DEFAULT_RUN_DIR_NAME) {
                return root;
            }
        }
        PathBuf::from(default_relative)
    } else {
        attempt_scoped_root_value(
            base_dir,
            explicit_value,
            default_relative,
            nextest_root,
            nextest_child,
        )
    }
}

fn env_value_is_default(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.trim().is_empty())
}

fn default_run_root(base_dir: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        let temporary = std::env::temp_dir();
        // Generated command drivers can live directly in the shared temp
        // directory. Root and ordinary users must never share its run store.
        if let (Ok(base), Ok(temp)) = (base_dir.canonicalize(), temporary.canonicalize()) {
            if base == temp {
                // SAFETY: geteuid has no arguments or preconditions.
                let uid = unsafe { libc::geteuid() };
                return temp
                    .join(format!("harn-user-{uid}"))
                    .join(DEFAULT_RUN_DIR_NAME);
            }
        }
    }
    base_dir.join(DEFAULT_RUN_DIR_NAME)
}

fn attempt_scoped_root_value(
    base_dir: &Path,
    explicit_value: Option<&str>,
    default_relative: &str,
    nextest_root: Option<&Path>,
    nextest_child: Option<&str>,
) -> PathBuf {
    if explicit_value.is_some_and(|value| !value.trim().is_empty()) {
        return resolve_root_value(base_dir, explicit_value, default_relative);
    }
    nextest_root
        .map(|root| nextest_child.map_or_else(|| root.to_path_buf(), |child| root.join(child)))
        .unwrap_or_else(|| base_dir.join(default_relative))
}

/// Nextest runs each test attempt in its own process and identifies that
/// attempt in the environment. Keep every default runtime root inside the
/// attempt instead of letting concurrent tests persist state, runs, or
/// worktrees into the checkout. Explicit root variables still win, and child
/// processes inherit the same Nextest identity.
fn nextest_attempt_root() -> Option<PathBuf> {
    std::env::var_os(NEXTEST_ENV)?;
    let identity = [
        std::env::var(NEXTEST_RUN_ID_ENV).ok()?,
        std::env::var(NEXTEST_BINARY_ID_ENV).ok()?,
        std::env::var(NEXTEST_TEST_NAME_ENV).ok()?,
        std::env::var(NEXTEST_ATTEMPT_ID_ENV).ok()?,
    ];
    Some(nextest_attempt_root_for_identity(
        &std::env::temp_dir(),
        identity.iter().map(String::as_str),
    ))
}

fn nextest_attempt_root_for_identity<'a>(
    temp_dir: &Path,
    identity: impl IntoIterator<Item = &'a str>,
) -> PathBuf {
    let mut hasher = Sha256::new();
    for part in identity {
        hasher.update((part.len() as u64).to_le_bytes());
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    temp_dir
        .join("harn-nextest-state")
        .join(hex::encode(&digest[..16]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_resolve_under_base_dir() {
        let base = Path::new("/tmp/harn-runtime-paths");
        assert_eq!(resolve_root_value(base, None, ".harn"), base.join(".harn"));
        assert_eq!(
            resolve_root_value(base, None, ".harn-runs"),
            base.join(".harn-runs")
        );
        assert_eq!(
            worktree_root_value(base, None, None, None),
            base.join(".harn").join("worktrees")
        );
        assert_eq!(
            resolve_root_value(base, None, ".harn").join("events"),
            base.join(".harn").join("events")
        );
        assert_eq!(
            resolve_root_value(base, None, ".harn").join("workflows"),
            base.join(".harn").join("workflows")
        );
        assert_eq!(
            resolve_root_value(base, None, ".harn").join("events.sqlite"),
            base.join(".harn").join("events.sqlite")
        );
    }

    #[test]
    fn nextest_default_roots_are_attempt_scoped_but_explicit_roots_still_win() {
        let base = Path::new("/workspace");
        let temp = Path::new("/tmp");
        let first =
            nextest_attempt_root_for_identity(temp, ["run-1", "harn-vm", "test-a", "attempt-1"]);
        let same =
            nextest_attempt_root_for_identity(temp, ["run-1", "harn-vm", "test-a", "attempt-1"]);
        let other =
            nextest_attempt_root_for_identity(temp, ["run-1", "harn-vm", "test-b", "attempt-1"]);

        assert_eq!(first, same);
        assert_ne!(first, other);
        assert_eq!(state_root_value(base, None, Some(&first)), first);
        assert_eq!(run_root_value(base, None, Some(&first)), first.join("runs"));
        assert_eq!(
            root_reference_value(base, None, ".harn-runs", Some(&first), Some("runs")),
            first.join("runs")
        );
        assert_eq!(
            root_reference_value(base, None, ".harn", Some(&first), None),
            first
        );
        assert_eq!(
            worktree_root_value(base, None, None, Some(&first)),
            first.join("worktrees")
        );
        assert_eq!(
            state_root_value(base, Some("/operator/state"), Some(&other)),
            PathBuf::from("/operator/state")
        );
        assert_eq!(
            state_root_value(base, Some("relative-state"), Some(&other)),
            base.join("relative-state")
        );
        assert_eq!(
            run_root_value(base, Some("/operator/runs"), Some(&other)),
            PathBuf::from("/operator/runs")
        );
        assert_eq!(
            run_root_value(base, Some("relative-runs"), Some(&other)),
            base.join("relative-runs")
        );
        assert_eq!(
            root_reference_value(base, None, ".harn-runs", None, Some("runs")),
            PathBuf::from(".harn-runs")
        );
        assert_eq!(
            root_reference_value(
                base,
                Some("relative-runs"),
                ".harn-runs",
                Some(&other),
                Some("runs"),
            ),
            base.join("relative-runs")
        );
        assert_eq!(
            worktree_root_value(base, Some("/operator/state"), None, Some(&other)),
            PathBuf::from("/operator/state/worktrees")
        );
        assert_eq!(
            worktree_root_value(base, None, Some("relative-worktrees"), Some(&other)),
            base.join("relative-worktrees")
        );
    }
}
