//! The denials of the active policy, applied to everything a walk meets.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::{denials::Denials, normalize_for_policy, scope_memo, FsAccess, SandboxViolation};

/// What a walk below one folder must leave out, worked out once for the walk.
///
/// [`super::check_fs_path_scope`] decides where a walk may start; this decides
/// what it may open on the way. Make it on the thread that holds the policy:
/// threads that do the walking don't inherit one.
#[derive(Clone, Debug)]
pub struct ClosedPaths {
    root: PathBuf,
    real_root: PathBuf,
    follow_links: bool,
    denials: Arc<Denials>,
    /// The folder resolved last and where it really is: a walk asks for the
    /// files of one folder after another.
    resolved: Arc<Mutex<(PathBuf, PathBuf)>>,
}

impl ClosedPaths {
    /// `follow_links` says that a path below `root` can lead somewhere else,
    /// which costs one lookup on disk for each path.
    pub fn below(root: &Path, follow_links: bool) -> Self {
        let real_root = normalize_for_policy(root);
        let mut denials = crate::orchestration::current_execution_policy()
            .filter(|policy| policy.sandbox_profile.enforces_path_scope())
            .map(|policy| {
                let roots = scope_memo::scope_roots(&policy, FsAccess::Read);
                roots.denials.clone()
            })
            .unwrap_or_default();
        if !follow_links {
            denials.keep_below(&real_root);
        }
        Self {
            root: root.to_path_buf(),
            real_root,
            follow_links,
            denials: Arc::new(denials),
            resolved: Arc::default(),
        }
    }

    /// Whether the policy closes `path`, a path below the root.
    pub fn contains(&self, path: &Path) -> bool {
        !self.is_empty() && self.denials.deny_read(&self.real(path)).is_some()
    }

    /// Whether the walk can skip the folder `path`: it is closed, and nothing
    /// in it is open.
    pub fn skips_folder(&self, path: &Path) -> bool {
        self.contains(path) && !self.denials.opens_below(&self.real(path))
    }

    /// Keep `walker` out of closed folders and away from closed files. A
    /// walker holds one filter, so a walk with its own asks the two above.
    pub fn leave_out_of(&self, walker: &mut ignore::WalkBuilder) {
        if self.is_empty() {
            return;
        }
        let closed = self.clone();
        walker.filter_entry(move |entry| {
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                !closed.skips_folder(entry.path())
            } else {
                !closed.contains(entry.path())
            }
        });
    }

    fn is_empty(&self) -> bool {
        self.denials.folders.is_empty() && self.denials.patterns.is_empty()
    }

    fn real<'path>(&self, path: &'path Path) -> Cow<'path, Path> {
        match path.strip_prefix(&self.root) {
            Ok(_) if !self.follow_links && self.root == self.real_root => Cow::Borrowed(path),
            Ok(rest) if !self.follow_links => Cow::Owned(self.real_root.join(rest)),
            _ => Cow::Owned(self.resolve(path)),
        }
    }

    /// [`normalize_for_policy`], with one lookup for the files of a folder.
    fn resolve(&self, path: &Path) -> PathBuf {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return normalize_for_policy(path);
        };
        if path.is_symlink() {
            return normalize_for_policy(path);
        }
        let mut last = self.resolved.lock().unwrap_or_else(PoisonError::into_inner);
        if last.0 != folder {
            *last = (folder.to_path_buf(), normalize_for_policy(folder));
        }
        last.1.join(name)
    }
}

/// Refuse to read `path` if the policy closes it. Unlike
/// [`super::check_fs_path_scope`], this doesn't ask whether the path lies in the
/// workspace: some builtins read dependencies outside it on purpose.
pub fn check_closed_path(path: &Path) -> Result<(), SandboxViolation> {
    let Some(policy) = crate::orchestration::current_execution_policy()
        .filter(|policy| policy.sandbox_profile.enforces_path_scope())
    else {
        return Ok(());
    };
    let attempted = normalize_for_policy(path);
    let roots = scope_memo::scope_roots(&policy, FsAccess::Read);
    match roots.denials.deny_read(&attempted) {
        None => Ok(()),
        denied => Err(SandboxViolation {
            attempted,
            roots: roots.workspace.clone(),
            access: FsAccess::Read,
            read_only: false,
            denied,
        }),
    }
}

/// [`std::fs::read`] for a file that a builtin picks itself.
pub fn read_open_file(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    check_closed_path(path.as_ref()).map_err(|violation| {
        let refusal = violation.message("read");
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, refusal)
    })?;
    std::fs::read(path)
}

/// [`read_open_file`] for text.
pub fn read_open_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    String::from_utf8(read_open_file(path)?)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
#[path = "closed_paths_tests.rs"]
pub(crate) mod tests;
