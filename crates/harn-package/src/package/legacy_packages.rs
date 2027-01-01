//! The `.harn/packages` folder of releases that installed packages in place.
//!
//! Publishing a generation replaces that layout, so installation removes it.
//! It removes only what those releases wrote: links to path dependencies, and
//! copies that still match the content hash recorded beside them.

use harn_modules::package_execution::excluded_package_name;
use harn_modules::package_snapshot::{
    package_generations_dir, LEGACY_PACKAGES_DIR, PACKAGE_STATE_DIR,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{
    materialized_hash_matches, read_cached_content_hash, ManifestContext, PackageError,
    CACHE_METADATA_FILE, CONTENT_HASH_FILE,
};

/// Refuse to install where the package folders are reached through a link:
/// installation removes old packages and generations from them.
pub(crate) fn refuse_linked_package_state(ctx: &ManifestContext) -> Result<(), PackageError> {
    for folder in [legacy_packages_dir(ctx), package_generations_dir(&ctx.dir)] {
        if let Some(link) = harn_vm::runtime_paths::linked_state_folder(&folder) {
            return Err(format!(
                "{} is a link, and packages are not installed through links. Replace it with a real folder, then run the command again",
                link.display()
            )
            .into());
        }
    }
    Ok(())
}

/// Remove what an older release certainly installed, and nothing else.
/// Returns the folder when something in it was left in place.
pub(crate) fn remove_legacy_packages(
    ctx: &ManifestContext,
) -> Result<Option<PathBuf>, PackageError> {
    refuse_linked_package_state(ctx)?;
    let folder = legacy_packages_dir(ctx);
    let read_error = |error: io::Error| {
        PackageError::from(format!("failed to read {}: {error}", folder.display()))
    };
    let entries = match fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(read_error(error)),
    };
    let mut kept = false;
    for entry in entries {
        let entry = entry.map_err(read_error)?;
        let path = entry.path();
        let removed = if entry.file_type().map_err(read_error)?.is_symlink() {
            remove_link(&path)
        } else if is_unchanged_copy(&path) {
            fs::remove_dir_all(&path)
        } else {
            kept = true;
            Ok(())
        };
        removed.map_err(|error| format!("failed to remove {}: {error}", path.display()))?;
    }
    if kept {
        return Ok(Some(folder));
    }
    fs::remove_dir(&folder)
        .map_err(|error| format!("failed to remove {}: {error}", folder.display()))?;
    Ok(None)
}

pub(crate) fn kept_legacy_packages_notice(folder: &Path) -> String {
    format!(
        "Harn no longer uses {}, but some of its contents may be yours, so they were left there. You can delete the folder once you have checked it.",
        folder.display()
    )
}

/// The link itself goes, never what it leads to.
fn remove_link(path: &Path) -> io::Result<()> {
    fs::remove_file(path).or_else(|error| {
        // Windows removes a link to a folder as a folder.
        if cfg!(windows) {
            fs::remove_dir(path)
        } else {
            Err(error)
        }
    })
}

fn legacy_packages_dir(ctx: &ManifestContext) -> PathBuf {
    ctx.dir.join(PACKAGE_STATE_DIR).join(LEGACY_PACKAGES_DIR)
}

/// Whether every file in `path` is one an older release put there. The content
/// hash leaves some names out, so a copy holding one of them never counts.
fn is_unchanged_copy(path: &Path) -> bool {
    matches!(read_cached_content_hash(path), Ok(Some(hash)) if materialized_hash_matches(path, &hash))
        && matches!(holds_unhashed_entry(path, true), Ok(false))
}

fn holds_unhashed_entry(folder: &Path, is_package_root: bool) -> io::Result<bool> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_marker =
            is_package_root && (name == CONTENT_HASH_FILE || name == CACHE_METADATA_FILE);
        if excluded_package_name(&name) && !is_marker {
            return Ok(true);
        }
        if entry.file_type()?.is_dir() && holds_unhashed_entry(&entry.path(), false)? {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{compute_content_hash, publish_package_generation, LockFile};

    fn context(root: &Path) -> ManifestContext {
        ManifestContext {
            manifest: toml::from_str("[package]\nname = \"legacy-test\"\nversion = \"0.1.0\"\n")
                .unwrap(),
            dir: root.to_path_buf(),
        }
    }

    fn install(root: &Path) -> Result<usize, PackageError> {
        publish_package_generation(&context(root), &LockFile::default(), false, |_| Ok(0))
    }

    /// A package as older releases copied it into the project.
    fn write_installed_copy(packages: &Path, alias: &str) -> PathBuf {
        let package = packages.join(alias);
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("lib.harn"),
            "pub fn one() -> int { return 1 }\n",
        )
        .unwrap();
        let hash = compute_content_hash(&package).unwrap();
        fs::write(package.join(CONTENT_HASH_FILE), format!("{hash}\n")).unwrap();
        package
    }

    #[test]
    fn install_removes_packages_an_older_release_installed() {
        let temp = tempfile::tempdir().unwrap();
        let packages = temp.path().join(".harn/packages");
        write_installed_copy(&packages, "copied");

        install(temp.path()).unwrap();

        assert!(!packages.exists());
    }

    #[test]
    fn install_keeps_what_it_cannot_tell_is_an_older_releases() {
        let cases = [
            ("an edited file", "copied/lib.harn"),
            ("a file the hash leaves out", "copied/CLAUDE.md"),
            ("another one", "copied/.gitignore"),
            ("one further down", "copied/sub/CLAUDE.md"),
            ("a repository", "copied/.git/HEAD"),
            ("a repository further down", "copied/sub/.git/HEAD"),
            (
                "a marker name further down",
                "copied/sub/.harn-content-hash",
            ),
            ("a copy without a hash", "unhashed/lib.harn"),
            ("a copied file", "single.harn"),
            ("a file of the system", ".DS_Store"),
        ];
        for (what, file) in cases {
            let temp = tempfile::tempdir().unwrap();
            let packages = temp.path().join(".harn/packages");
            write_installed_copy(&packages, "copied");
            let certain = write_installed_copy(&packages, "certain");
            let kept = packages.join(file);
            fs::create_dir_all(kept.parent().unwrap()).unwrap();
            fs::write(&kept, "mine").unwrap();

            install(temp.path()).unwrap_or_else(|error| panic!("{what}: {error}"));

            assert_eq!(fs::read_to_string(&kept).unwrap(), "mine", "{what}");
            assert!(!certain.exists(), "{what}: the rest goes");
            let again = remove_legacy_packages(&context(temp.path())).unwrap();
            assert_eq!(
                again.as_ref(),
                Some(&packages),
                "{what}: the folder is named"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_removes_a_path_dependency_link_but_not_its_target() {
        let temp = tempfile::tempdir().unwrap();
        let packages = temp.path().join("project/.harn/packages");
        let source = temp.path().join("source");
        fs::create_dir_all(&packages).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("lib.harn"), "").unwrap();
        std::os::unix::fs::symlink(&source, packages.join("source")).unwrap();

        install(&temp.path().join("project")).unwrap();

        assert!(!packages.exists());
        assert!(source.join("lib.harn").exists());
    }

    #[cfg(unix)]
    #[test]
    fn install_refuses_linked_package_folders_and_removes_nothing() {
        use std::os::unix::fs::symlink;
        for linked in [".harn", ".harn/packages", ".harn/package-generations"] {
            let temp = tempfile::tempdir().unwrap();
            let project = temp.path().join("project");
            // Inside the project: a folder elsewhere is refused already.
            let other = project.join("src");
            let installed = write_installed_copy(&other.join("packages"), "copied");
            let here = write_installed_copy(&other, "copied");
            let staging = other.join(".staging-mine");
            fs::create_dir(&staging).unwrap();
            let link = project.join(linked);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(&other, &link).unwrap();
            let inside = fs::canonicalize(temp.path()).unwrap();
            assert!(fs::canonicalize(&link).unwrap().starts_with(inside));

            let result = install(&project);

            for kept in [&installed, &here, &staging] {
                assert!(kept.exists(), "{linked}: {}", kept.display());
            }
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains(&format!("{} is a link", link.display())),
                "{error}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn install_works_in_a_project_opened_through_a_link() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        write_installed_copy(&project.join(".harn/packages"), "copied");
        let opened = temp.path().join("opened");
        std::os::unix::fs::symlink(&project, &opened).unwrap();

        install(&opened).unwrap();

        assert!(!project.join(".harn/packages").exists());
    }
}
