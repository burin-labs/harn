//! Symlink-safe file effects and conditional replacement inside sandbox scopes.

use super::paths::{is_standard_io_device_for_access, normalize_io_device_path};
use super::*;
#[cfg(unix)]
use std::io::Write as _;

/// Apply one recorded file effect beneath the branch-owned workspace root.
#[cfg(any(unix, windows))]
pub(crate) fn apply_effect(
    root: &Path,
    relative: &Path,
    contents: Option<&[u8]>,
) -> io::Result<()> {
    let target = ScopedMutationTarget {
        root: root.to_path_buf(),
        relative: relative.to_path_buf(),
    };
    match contents {
        Some(contents) => atomic_replace_scoped_target(
            &target,
            contents,
            crate::atomic_io::AtomicWriteDurability::Flush,
            true,
        )
        .map(|_| ()),
        None => remove_workspace_effect(&target),
    }
}

#[cfg(unix)]
fn remove_workspace_effect(target: &ScopedMutationTarget) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let (parent, file_name) = match open_parent_dir_scoped(target) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    match unlinkat_name(parent.as_raw_fd(), &file_name, 0) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
fn remove_workspace_effect(target: &ScopedMutationTarget) -> io::Result<()> {
    let (parent, file_name) = match win_scoped_parent(target, false) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let full = parent.join(file_name);
    win_reject_reparse_leaf(&full)?;
    match std::fs::remove_file(full) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(all(not(unix), not(windows)))]
pub(crate) fn apply_effect(
    _root: &Path,
    _relative: &Path,
    _contents: Option<&[u8]>,
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "safe replay effects are unsupported on this platform",
    ))
}

pub(crate) fn atomic_write_scoped_at_open(
    builtin: &str,
    path: &Path,
    contents: &[u8],
) -> io::Result<()> {
    atomic_replace_scoped_at_open(
        builtin,
        path,
        contents,
        crate::atomic_io::AtomicWriteDurability::Flush,
        true,
    )
    .map(|_| ())
}

pub(crate) fn atomic_replace_scoped_at_open(
    builtin: &str,
    path: &Path,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    let Some(target) = scoped_mutation_target(builtin, path, FsAccess::Write)? else {
        if !is_standard_io_device_for_access(&normalize_io_device_path(path), FsAccess::Write) {
            refuse_linked_file(path, None)?;
        }
        crate::conditional_replace::require_parent(path, create_parents)?;
        return crate::atomic_io::atomic_write_with_durability(path, contents, durability);
    };
    refuse_linked_file(&target.root.join(&target.relative), Some(&target.root))?;
    atomic_replace_scoped_target(&target, contents, durability, create_parents)
}

/// Replace while the caller holds the canonical destination lock.
pub(crate) fn atomic_replace_scoped_at_open_unlocked(
    builtin: &str,
    path: &Path,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    let Some(target) = scoped_mutation_target(builtin, path, FsAccess::Write)? else {
        if !is_standard_io_device_for_access(&normalize_io_device_path(path), FsAccess::Write) {
            refuse_linked_file(path, None)?;
        }
        crate::conditional_replace::require_parent(path, create_parents)?;
        return crate::atomic_io::atomic_write_with_durability_unlocked(path, contents, durability);
    };
    refuse_linked_file(&target.root.join(&target.relative), Some(&target.root))?;
    atomic_replace_scoped_target_unlocked(&target, contents, durability, create_parents)
}

/// Replacing a link would leave an ordinary file in its place and the real
/// file unchanged, so name the real one instead. A link that appears after
/// this check is replaced, never followed.
fn refuse_linked_file(path: &Path, workspace: Option<&Path>) -> io::Result<()> {
    if !std::fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_symlink()) {
        return Ok(());
    }
    let advice = match std::fs::canonicalize(path) {
        Ok(real) if workspace.is_none_or(|root| path_is_within(&real, root)) => {
            format!("write to '{}' instead", real.display())
        }
        Ok(_) => "the file it leads to is outside the workspace".to_string(),
        Err(_) => "the file it leads to does not exist".to_string(),
    };
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("'{}' is a symbolic link: {advice}", path.display()),
    ))
}

pub(crate) fn read_for_replace_scoped_at_open(builtin: &str, path: &Path) -> io::Result<Vec<u8>> {
    let Some(target) = scoped_mutation_target(builtin, path, FsAccess::Write)? else {
        return std::fs::read(path);
    };
    read_for_replace_scoped_target(&target)
}

#[cfg(unix)]
fn scoped_tmp_name(path: &Path) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    format!(".{file_name}.harn-tmp.{}.{counter}", std::process::id())
}

#[cfg(unix)]
pub(super) fn atomic_replace_scoped_target(
    target: &ScopedMutationTarget,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    use std::os::fd::AsRawFd;

    let (parent, file_name) = if create_parents {
        ensure_parent_dirs_scoped(target)?
    } else {
        open_parent_dir_scoped(target)?
    };
    let tmp_name = scoped_tmp_name(Path::new(&file_name));
    let mut file = openat_file(
        parent.as_raw_fd(),
        &tmp_name,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        0o666,
    )?;
    let write_result = (|| -> io::Result<()> {
        if let Ok(existing) = openat_file(
            parent.as_raw_fd(),
            &file_name,
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0,
        ) {
            if let Ok(metadata) = existing.metadata() {
                file.set_permissions(metadata.permissions())?;
            }
        }
        file.write_all(contents)?;
        file.flush()?;
        if durability == crate::atomic_io::AtomicWriteDurability::Flush {
            file.sync_all()?;
        }
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = unlinkat_name(parent.as_raw_fd(), &tmp_name, 0);
        return Err(error);
    }
    if let Err(error) = renameat_name(
        parent.as_raw_fd(),
        &tmp_name,
        parent.as_raw_fd(),
        &file_name,
    ) {
        let _ = unlinkat_name(parent.as_raw_fd(), &tmp_name, 0);
        return Err(error);
    }
    let namespace_synced = durability == crate::atomic_io::AtomicWriteDurability::Flush
        && sync_dir_fd(parent.as_raw_fd());
    Ok(crate::atomic_io::AtomicWriteReceipt {
        file_synced: durability == crate::atomic_io::AtomicWriteDurability::Flush,
        namespace_synced,
    })
}

#[cfg(unix)]
fn read_for_replace_scoped_target(target: &ScopedMutationTarget) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    use std::os::fd::AsRawFd;

    let (parent, file_name) = open_parent_dir_scoped(target)?;
    let mut file = openat_file(
        parent.as_raw_fd(),
        &file_name,
        libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        0,
    )?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(windows)]
pub(super) fn atomic_replace_scoped_target(
    target: &ScopedMutationTarget,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    let (parent, file_name) = win_scoped_parent(target, create_parents)?;
    let full = parent.join(&file_name);
    win_reject_reparse_leaf(&full)?;
    crate::atomic_io::atomic_write_with_durability(&full, contents, durability)
}

#[cfg(windows)]
fn atomic_replace_scoped_target_unlocked(
    target: &ScopedMutationTarget,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    let (parent, file_name) = win_scoped_parent(target, create_parents)?;
    let full = parent.join(&file_name);
    win_reject_reparse_leaf(&full)?;
    crate::atomic_io::atomic_write_with_durability_unlocked(&full, contents, durability)
}

#[cfg(not(windows))]
fn atomic_replace_scoped_target_unlocked(
    target: &ScopedMutationTarget,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    atomic_replace_scoped_target(target, contents, durability, create_parents)
}

#[cfg(windows)]
fn read_for_replace_scoped_target(target: &ScopedMutationTarget) -> io::Result<Vec<u8>> {
    let (parent, file_name) = win_scoped_parent(target, false)?;
    let full = parent.join(&file_name);
    win_reject_reparse_leaf(&full)?;
    std::fs::read(full)
}

#[cfg(all(not(unix), not(windows)))]
pub(super) fn atomic_replace_scoped_target(
    target: &ScopedMutationTarget,
    contents: &[u8],
    durability: crate::atomic_io::AtomicWriteDurability,
    create_parents: bool,
) -> io::Result<crate::atomic_io::AtomicWriteReceipt> {
    let full = target.root.join(&target.relative);
    crate::conditional_replace::require_parent(&full, create_parents)?;
    crate::atomic_io::atomic_write_with_durability(&full, contents, durability)
}

#[cfg(all(not(unix), not(windows)))]
fn read_for_replace_scoped_target(target: &ScopedMutationTarget) -> io::Result<Vec<u8>> {
    std::fs::read(target.root.join(&target.relative))
}

#[cfg(all(test, unix))]
pub(super) fn atomic_write_scoped_target(
    target: &ScopedMutationTarget,
    contents: &[u8],
) -> io::Result<()> {
    atomic_replace_scoped_target(
        target,
        contents,
        crate::atomic_io::AtomicWriteDurability::Flush,
        true,
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_linked_file_is_kept_and_the_real_one_is_named() {
        use crate::orchestration::{pop_execution_policy, push_execution_policy, CapabilityPolicy};
        use std::os::unix::fs::symlink;
        let (workspace, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = std::fs::canonicalize(workspace.path()).unwrap();
        std::fs::create_dir(root.join("real")).unwrap();
        std::fs::write(root.join("real/a.txt"), "before").unwrap();
        std::fs::write(outside.path().join("b.txt"), "outside").unwrap();
        symlink("real/a.txt", root.join("inside")).unwrap();
        symlink(outside.path().join("b.txt"), root.join("out")).unwrap();
        symlink("missing", root.join("nowhere")).unwrap();
        symlink("real", root.join("folder")).unwrap();
        push_execution_policy(CapabilityPolicy {
            sandbox_profile: SandboxProfile::Worktree,
            workspace_roots: vec![root.to_string_lossy().into_owned()],
            ..CapabilityPolicy::default()
        });
        let write =
            |name: &str| atomic_write_scoped_at_open("write_file", &root.join(name), b"new");

        let results = ["inside", "out", "nowhere", "folder/a.txt"].map(write);

        pop_execution_policy();
        let [inside, out, nowhere, through_folder] = results;
        let inside = inside.unwrap_err().to_string();
        let real = root.join("real/a.txt");
        assert!(
            inside.contains(&format!("write to '{}' instead", real.display())),
            "{inside}"
        );
        assert!(out.unwrap_err().to_string().contains("outside"));
        assert!(nowhere.unwrap_err().to_string().contains("does not exist"));
        for link in ["inside", "out", "nowhere"] {
            assert!(root.join(link).is_symlink(), "{link}");
        }
        assert_eq!(
            std::fs::read(outside.path().join("b.txt")).unwrap(),
            b"outside"
        );
        // Without a sandbox there is no workspace, and the same answer.
        let error = write("inside").unwrap_err().to_string();
        assert!(error.contains(&real.display().to_string()), "{error}");
        let error = write("out").unwrap_err().to_string();
        assert!(error.contains("b.txt' instead"), "{error}");
        assert!(root.join("inside").is_symlink() && root.join("out").is_symlink());

        // A linked folder still leads to the right file.
        through_folder.unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        std::fs::write(&real, "before").unwrap();
        write("folder/a.txt").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
    }

    #[test]
    fn disabled_parent_creation_does_not_create_the_parent() {
        let workspace = tempfile::tempdir().unwrap();
        let path = workspace.path().join("missing/state.json");
        let target = ScopedMutationTarget {
            root: workspace.path().to_path_buf(),
            relative: PathBuf::from("missing/state.json"),
        };

        let error = atomic_replace_scoped_target(
            &target,
            b"state",
            crate::atomic_io::AtomicWriteDurability::Namespace,
            false,
        )
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(!path.exists());
        assert!(!workspace.path().join("missing").exists());
    }
}
