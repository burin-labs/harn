use std::path::Path;

use super::ClosedPaths;
use crate::orchestration::{
    CapabilityPolicy, ClosedFolder, DeniedPattern, ProcessSandboxPolicy, SandboxProfile,
};

/// Every file in the folder, and whether a walk may open it.
const FILES: &[(&str, bool)] = &[
    ("open.txt", true),
    ("keys/open.txt", true),
    ("keys/server.pem", false),
    ("denied/file.txt", false),
    ("closed/file.txt", false),
    ("closed/shared/file.txt", true),
];

/// Run `work` in a folder holding [`FILES`], under a policy that closes some.
pub(crate) fn in_partly_closed_folder(text: &str, work: impl FnOnce(&Path)) {
    struct Pop;
    impl Drop for Pop {
        fn drop(&mut self) {
            crate::orchestration::pop_execution_policy();
        }
    }
    let root = tempfile::tempdir().expect("root");
    let name = |path: &str| root.path().join(path).display().to_string();
    for (file, _) in FILES {
        let path = root.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).expect("parent");
        std::fs::write(path, text).expect("file");
    }
    crate::orchestration::push_execution_policy(CapabilityPolicy {
        sandbox_profile: SandboxProfile::Worktree,
        workspace_roots: vec![name("")],
        process_sandbox: Box::new(ProcessSandboxPolicy {
            read_deny_roots: vec![name("denied")],
            read_deny_patterns: vec![DeniedPattern {
                root: name(""),
                pattern: "*.pem".to_string(),
            }],
            closed_folders: vec![ClosedFolder {
                path: name("closed"),
                except: vec![name("closed/shared")],
                commands_only: false,
            }],
            ..Default::default()
        }),
        ..CapabilityPolicy::default()
    });
    let _pop = Pop;
    work(root.path());
}

/// The names of the files a walk may open, for comparing with what it found.
#[cfg(unix)]
pub(crate) fn open_files() -> Vec<&'static str> {
    let open = FILES.iter().filter(|(_, open)| *open);
    let mut names: Vec<_> = open.map(|(name, _)| *name).collect();
    names.sort_unstable();
    names
}

#[test]
fn a_walk_gets_the_answer_of_the_single_check() {
    in_partly_closed_folder("text", |root| {
        let unrelated = ClosedPaths::below(&root.join("keys"), false);
        assert!(unrelated.contains(&root.join("keys/server.pem")));
        for follow_links in [false, true] {
            let closed = ClosedPaths::below(root, follow_links);
            assert!(!closed.contains(root));
            for (file, open) in FILES {
                let path = root.join(file);
                assert_eq!(closed.contains(&path), !open, "{file}");
                let single = super::super::check_fs_path_scope(&path, super::FsAccess::Read);
                assert_eq!(single.is_ok(), *open, "{file}");
            }
        }
    });
}

#[test]
fn a_walk_without_a_policy_leaves_nothing_out() {
    let closed = ClosedPaths::below(Path::new("/project"), false);
    assert!(!closed.contains(Path::new("/project/server.pem")));
}

#[test]
fn the_built_in_read_file_opens_open_files_only() {
    in_partly_closed_folder("needle", |root| {
        for (file, open) in FILES {
            let arguments = serde_json::json!({ "path": root.join(file) });
            let answer = crate::llm::tools::handle_tool_locally("read_file", &arguments);
            let answer = answer.expect("an answer");
            assert_eq!(answer.contains("needle"), *open, "{answer}");
            assert_eq!(answer.starts_with("Error: cannot read file"), !open);
        }
    });
}

/// Files of one folder share a lookup, which must not hide where a link leads.
#[cfg(unix)]
#[test]
fn a_walk_that_follows_links_checks_where_they_lead() {
    use std::os::unix::fs::symlink;
    in_partly_closed_folder("text", |root| {
        symlink(root.join("denied/file.txt"), root.join("keys/link.txt")).expect("link");
        symlink(root.join("denied"), root.join("keys/linked")).expect("link");
        symlink(root.join("open.txt"), root.join("keys/link.ok")).expect("link");
        let closed = ClosedPaths::below(root, true);
        for (file, is_closed) in [
            ("keys/open.txt", false),
            ("keys/link.txt", true),
            ("keys/link.ok", false),
            ("keys/linked/file.txt", true),
            ("keys/open.txt", false),
        ] {
            assert_eq!(closed.contains(&root.join(file)), is_closed, "{file}");
        }
    });
}
