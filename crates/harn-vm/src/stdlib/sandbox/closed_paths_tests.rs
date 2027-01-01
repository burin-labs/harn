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
