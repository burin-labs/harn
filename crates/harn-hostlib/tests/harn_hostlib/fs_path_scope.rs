//! Workspace-root path-scope enforcement for the path-touching hostlib
//! builtins (issue #2600).
//!
//! Under a restricted `SandboxProfile` with explicit `workspace_roots`,
//! every builtin that resolves a host filesystem path must reject paths
//! outside the roots — for reads, writes, deletes, patches, AST edits, and
//! the staged-fs commit flush — matching what `harness.fs.*` enforces
//! VM-side. In-root paths must still succeed, and relative paths must be
//! resolved before the check so the two surfaces agree.

use std::fs;
use std::path::Path;

use harn_hostlib::scanner::{scan_project_with_git, GitCapabilities, ScanProjectOptions};
use harn_hostlib::{
    ast::AstCapability, code_index::CodeIndexCapability, fs::FsCapability, tools::ToolsCapability,
    BuiltinRegistry, HostlibError,
};
use harn_vm::orchestration::{
    pop_execution_policy, push_execution_policy, CapabilityPolicy, DeniedPattern,
    ProcessSandboxPolicy, RunExecutionRecord, SandboxProfile,
};
use harn_vm::stdlib::process::set_thread_execution_context;
use harn_vm::VmValue;
use tempfile::TempDir;

use super::support::*;

/// Build a registry carrying every path-touching capability surface.
fn registry() -> BuiltinRegistry {
    registry_with(&[&ToolsCapability, &FsCapability, &AstCapability])
}

/// Push a restricted `Worktree` profile scoped to `roots`, returning a
/// guard that pops the policy (and clears any thread execution context) on
/// drop so a panicking assertion can't leak policy into a sibling test.
pub(super) struct PolicyGuard;

impl PolicyGuard {
    fn worktree(roots: &[&Path]) -> Self {
        push_execution_policy(CapabilityPolicy {
            sandbox_profile: SandboxProfile::Worktree,
            workspace_roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            ..CapabilityPolicy::default()
        });
        PolicyGuard
    }
}

impl Drop for PolicyGuard {
    fn drop(&mut self) {
        pop_execution_policy();
        set_thread_execution_context(None);
    }
}

struct ExecutionRootGuard;

impl ExecutionRootGuard {
    fn push(root: &Path) -> Self {
        let root = path_str(root);
        set_thread_execution_context(Some(RunExecutionRecord {
            cwd: Some(root.clone()),
            project_root: Some(root.clone()),
            source_dir: Some(root),
            ..Default::default()
        }));
        ExecutionRootGuard
    }
}

impl Drop for ExecutionRootGuard {
    fn drop(&mut self) {
        set_thread_execution_context(None);
    }
}

pub(super) fn call(
    reg: &BuiltinRegistry,
    name: &str,
    entries: &[(&str, VmValue)],
) -> Result<VmValue, HostlibError> {
    let entry = reg
        .find(name)
        .unwrap_or_else(|| panic!("{name} registered"));
    (entry.handler)(&dict_arg(entries))
}

/// Assert a call rejected with the typed sandbox violation pointing at the
/// builtin and carrying the canonical out-of-root message.
fn assert_rejected(result: Result<VmValue, HostlibError>, expect_builtin: &str) {
    match result {
        Err(HostlibError::SandboxViolation {
            builtin, message, ..
        }) => {
            assert_eq!(builtin, expect_builtin, "violation names the builtin");
            assert!(
                message.contains("outside workspace_roots"),
                "message describes the scope rejection: {message}"
            );
        }
        other => panic!("expected SandboxViolation from {expect_builtin}, got {other:?}"),
    }
}

#[test]
fn read_write_delete_list_respect_workspace_roots() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let in_file = root.path().join("in.txt");
    fs::write(&in_file, "hello").unwrap();
    let out_file = outside.path().join("out.txt");
    fs::write(&out_file, "secret").unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);

    // Reads
    call(
        &reg,
        "hostlib_tools_read_file",
        &[("path", vm_string(&path_str(&in_file)))],
    )
    .expect("in-root read succeeds");
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_read_file",
            &[("path", vm_string(&path_str(&out_file)))],
        ),
        "hostlib_tools_read_file",
    );

    // Lists
    call(
        &reg,
        "hostlib_tools_list_directory",
        &[("path", vm_string(&path_str(root.path())))],
    )
    .expect("in-root list succeeds");
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_list_directory",
            &[("path", vm_string(&path_str(outside.path())))],
        ),
        "hostlib_tools_list_directory",
    );

    // Writes
    let new_in = root.path().join("created.txt");
    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&path_str(&new_in))),
            ("content", vm_string("x")),
        ],
    )
    .expect("in-root write succeeds");
    assert!(new_in.exists());
    let new_out = outside.path().join("created.txt");
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_write_file",
            &[
                ("path", vm_string(&path_str(&new_out))),
                ("content", vm_string("x")),
            ],
        ),
        "hostlib_tools_write_file",
    );
    assert!(!new_out.exists(), "rejected write must not touch disk");

    // Deletes
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_delete_file",
            &[("path", vm_string(&path_str(&out_file)))],
        ),
        "hostlib_tools_delete_file",
    );
    assert!(out_file.exists(), "rejected delete must not touch disk");
    call(
        &reg,
        "hostlib_tools_delete_file",
        &[("path", vm_string(&path_str(&in_file)))],
    )
    .expect("in-root delete succeeds");
    assert!(!in_file.exists());
}

#[test]
fn search_and_outline_respect_workspace_roots() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    fs::write(root.path().join("a.rs"), "fn alpha() {}\n").unwrap();
    fs::write(outside.path().join("b.rs"), "fn beta() {}\n").unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);

    call(
        &reg,
        "hostlib_tools_search",
        &[
            ("pattern", vm_string("fn ")),
            ("path", vm_string(&path_str(root.path()))),
        ],
    )
    .expect("in-root search succeeds");
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_search",
            &[
                ("pattern", vm_string("fn ")),
                ("path", vm_string(&path_str(outside.path()))),
            ],
        ),
        "hostlib_tools_search",
    );

    call(
        &reg,
        "hostlib_tools_get_file_outline",
        &[("path", vm_string(&path_str(&root.path().join("a.rs"))))],
    )
    .expect("in-root outline succeeds");
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_get_file_outline",
            &[("path", vm_string(&path_str(&outside.path().join("b.rs"))))],
        ),
        "hostlib_tools_get_file_outline",
    );
}

#[test]
fn safe_text_patch_and_read_text_respect_workspace_roots() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let in_file = root.path().join("p.txt");
    fs::write(&in_file, "v1\n").unwrap();
    let out_file = outside.path().join("p.txt");
    fs::write(&out_file, "v1\n").unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);

    call(
        &reg,
        "hostlib_fs_read_text",
        &[("path", vm_string(&path_str(&in_file)))],
    )
    .expect("in-root read_text succeeds");
    assert_rejected(
        call(
            &reg,
            "hostlib_fs_read_text",
            &[("path", vm_string(&path_str(&out_file)))],
        ),
        "hostlib_fs_read_text",
    );

    call(
        &reg,
        "hostlib_fs_safe_text_patch",
        &[
            ("path", vm_string(&path_str(&in_file))),
            ("content", vm_string("v2\n")),
        ],
    )
    .expect("in-root patch succeeds");
    assert_eq!(fs::read_to_string(&in_file).unwrap(), "v2\n");
    assert_rejected(
        call(
            &reg,
            "hostlib_fs_safe_text_patch",
            &[
                ("path", vm_string(&path_str(&out_file))),
                ("content", vm_string("v2\n")),
            ],
        ),
        "hostlib_fs_safe_text_patch",
    );
    assert_eq!(
        fs::read_to_string(&out_file).unwrap(),
        "v1\n",
        "rejected patch must not touch disk"
    );
}

#[test]
fn ast_edits_respect_workspace_roots() {
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let src = "fn alpha() { return 1 }\n";
    let in_file = root.path().join("edit.rs");
    fs::write(&in_file, src).unwrap();
    let out_file = outside.path().join("edit.rs");
    fs::write(&out_file, src).unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);

    // apply_node rewrites the integer literal in-place.
    call(
        &reg,
        "hostlib_ast_apply_node",
        &[
            ("path", vm_string(&path_str(&in_file))),
            ("query", vm_string("(integer_literal) @target")),
            ("replacement", vm_string("2")),
        ],
    )
    .expect("in-root apply_node succeeds");
    assert!(fs::read_to_string(&in_file).unwrap().contains("return 2"));
    assert_rejected(
        call(
            &reg,
            "hostlib_ast_apply_node",
            &[
                ("path", vm_string(&path_str(&out_file))),
                ("query", vm_string("(integer_literal) @target")),
                ("replacement", vm_string("2")),
            ],
        ),
        "hostlib_ast_apply_node",
    );
    assert_eq!(
        fs::read_to_string(&out_file).unwrap(),
        src,
        "rejected AST edit must not touch disk"
    );

    assert_rejected(
        call(
            &reg,
            "hostlib_ast_insert_at_anchor",
            &[
                ("path", vm_string(&path_str(&out_file))),
                ("query", vm_string("(function_item) @anchor")),
                ("content", vm_string("// added\n")),
                ("position", vm_string("before")),
            ],
        ),
        "hostlib_ast_insert_at_anchor",
    );
}

#[test]
fn staged_commit_enforces_scope_against_target_path() {
    // The overlay path always lives inside the workspace; commit flushes to
    // the logical target. A target outside the roots active at commit time
    // must be refused even though staging it under a permissive context
    // succeeded.
    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let session = "fs-path-scope-commit";
    let in_target = root.path().join("staged_in.txt");
    let out_target = outside.path().join("staged_out.txt");

    let reg = registry();

    // Stage two writes with no active policy (unrestricted), so both land in
    // the overlay regardless of where the target points.
    call(
        &reg,
        "hostlib_fs_set_mode",
        &[
            ("session_id", vm_string(session)),
            ("mode", vm_string("staged")),
            ("root", vm_string(&path_str(root.path()))),
        ],
    )
    .expect("set staged mode");
    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("session_id", vm_string(session)),
            ("path", vm_string(&path_str(&in_target))),
            ("content", vm_string("in\n")),
        ],
    )
    .expect("stage in-root write");
    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("session_id", vm_string(session)),
            ("path", vm_string(&path_str(&out_target))),
            ("content", vm_string("out\n")),
        ],
    )
    .expect("stage out-of-root write");

    // Now commit under a restricted profile scoped to `root`. The in-root
    // target flushes; the out-of-root target is rejected and left unwritten.
    let result = {
        let _guard = PolicyGuard::worktree(&[root.path()]);
        call(
            &reg,
            "hostlib_fs_commit_staged",
            &[("session_id", vm_string(session))],
        )
        .expect("commit returns a result envelope")
    };

    assert!(in_target.exists(), "in-root target flushed to disk");
    assert!(!out_target.exists(), "out-of-root target must not flush");

    let committed = match dict_get(&result, "committed_paths") {
        VmValue::List(items) => items.clone(),
        other => panic!("committed_paths is a list, got {other:?}"),
    };
    assert_eq!(committed.len(), 1, "exactly one path committed");
    let failed = match dict_get(&result, "failed_paths_with_reasons") {
        VmValue::List(items) => items.clone(),
        other => panic!("failed_paths_with_reasons is a list, got {other:?}"),
    };
    assert_eq!(failed.len(), 1, "the out-of-root target is reported failed");
    let reason = dict_get(&failed[0], "reason");
    match reason {
        VmValue::String(s) => assert!(
            s.contains("outside workspace_roots"),
            "failure reason is the scope rejection: {s}"
        ),
        other => panic!("reason is a string, got {other:?}"),
    }

    call(
        &reg,
        "hostlib_fs_discard_staged",
        &[("session_id", vm_string(session))],
    )
    .ok();
}

#[test]
fn relative_paths_are_resolved_before_the_scope_check() {
    // Hostlib resolves relative paths against the process CWD, which cargo
    // sets to the crate directory. Anchoring the workspace root there keeps
    // the scope check and the actual I/O consistent, and lets us exercise
    // `..` normalization against real files without chdir-ing the process.
    let root = std::env::current_dir().unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.as_path()]);

    // `src/../Cargo.toml` only lands in-root *after* `..` collapses — a
    // literal prefix check would not recognize it as in-scope, so this
    // proves the path is normalized before the scope decision.
    call(
        &reg,
        "hostlib_tools_read_file",
        &[("path", vm_string("src/../Cargo.toml"))],
    )
    .expect("relative in-root read succeeds after normalization");

    // `..` that escapes the crate root (into a sibling crate) is rejected.
    assert_rejected(
        call(
            &reg,
            "hostlib_tools_read_file",
            &[("path", vm_string("../harn-vm/Cargo.toml"))],
        ),
        "hostlib_tools_read_file",
    );
}

#[test]
fn write_surfaces_resolve_relative_noncanonical_paths_against_execution_root() {
    let root = TempDir::new().unwrap();
    fs::create_dir(root.path().join("src")).unwrap();
    let unique = format!("hostlib-scope-{}", uuid::Uuid::now_v7());
    let write_rel = format!("src/../generated/{unique}-tools.txt");
    let patch_rel = format!("src/../generated/{unique}-patch.txt");
    let escaped_rel = format!("../{unique}-escape.txt");

    let process_cwd_shadow = std::env::current_dir()
        .unwrap()
        .join("generated")
        .join(format!("{unique}-tools.txt"));
    assert!(
        !process_cwd_shadow.exists(),
        "test fixture should start without the process-cwd shadow path"
    );
    let escaped_target = root
        .path()
        .parent()
        .unwrap()
        .join(format!("{unique}-escape.txt"));
    assert!(
        !escaped_target.exists(),
        "test fixture should start without the sibling escape path"
    );

    let reg = registry();
    let _execution = ExecutionRootGuard::push(root.path());
    let _guard = PolicyGuard::worktree(&[root.path()]);

    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&write_rel)),
            ("content", vm_string("tool write\n")),
        ],
    )
    .expect("relative non-canonical tool write succeeds in execution root");
    assert_eq!(
        fs::read_to_string(root.path().join(format!("generated/{unique}-tools.txt"))).unwrap(),
        "tool write\n"
    );
    assert!(
        !process_cwd_shadow.exists(),
        "relative hostlib write must not land under the process cwd"
    );

    call(
        &reg,
        "hostlib_fs_safe_text_patch",
        &[
            ("path", vm_string(&patch_rel)),
            ("content", vm_string("safe patch\n")),
        ],
    )
    .expect("relative non-canonical safe_text_patch succeeds in execution root");
    assert_eq!(
        fs::read_to_string(root.path().join(format!("generated/{unique}-patch.txt"))).unwrap(),
        "safe patch\n"
    );

    assert_rejected(
        call(
            &reg,
            "hostlib_tools_write_file",
            &[
                ("path", vm_string(&escaped_rel)),
                ("content", vm_string("escape\n")),
            ],
        ),
        "hostlib_tools_write_file",
    );
    assert_rejected(
        call(
            &reg,
            "hostlib_fs_safe_text_patch",
            &[
                ("path", vm_string(&escaped_rel)),
                ("content", vm_string("escape\n")),
            ],
        ),
        "hostlib_fs_safe_text_patch",
    );
    assert!(
        !escaped_target.exists(),
        "out-of-root relative writes must not touch disk"
    );
}

/// A directory on the path swapped for a symlink while writes run: every
/// write either lands beneath the root or is refused, never outside it. The
/// swap must be observed at least once, so a run that never raced fails.
#[cfg(unix)]
#[test]
fn write_file_parent_swap_never_lands_outside_the_root() {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let sub = root.path().join("sub");
    let parked = root.path().join("sub.real");
    fs::create_dir(&sub).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let swapper = {
        let (stop, sub, parked, outside) = (
            stop.clone(),
            sub.clone(),
            parked,
            outside.path().to_path_buf(),
        );
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                fs::rename(&sub, &parked).unwrap();
                symlink(&outside, &sub).unwrap();
                std::thread::yield_now();
                fs::remove_file(&sub).unwrap();
                fs::rename(&parked, &sub).unwrap();
            }
        })
    };

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);
    let target = path_str(&sub.join("f.txt"));
    let mut refused = 0;
    for _ in 0..2000 {
        let result = call(
            &reg,
            "hostlib_tools_write_file",
            &[
                ("path", vm_string(&target)),
                ("content", vm_string("payload\n")),
                ("create_parents", VmValue::Bool(false)),
            ],
        );
        if matches!(result, Err(HostlibError::SandboxViolation { .. })) {
            refused += 1;
        }
    }
    stop.store(true, Ordering::Relaxed);
    swapper.join().unwrap();

    assert!(
        !outside.path().join("f.txt").exists(),
        "a write through the swapped parent landed outside the root"
    );
    assert!(
        refused > 0,
        "the swap was never observed; the run did not race"
    );
}

/// Regression for audit finding F5 (filesystem write/delete symlink-swap
/// TOCTOU), with symlinks planted before the call:
///
/// 1. An in-root symlink pointing *outside*: refused, and the outside
///    target stays untouched.
/// 2. An in-root symlink pointing to *another in-root* file: it passes the
///    canonical scope check, so only the no-follow open can refuse it. The
///    refusal must be a sandbox violation on every Unix.
///
/// A normal in-root real-file write + overwrite + delete must still
/// succeed (no regression).
#[cfg(unix)]
#[test]
fn write_delete_reject_symlink_swap_escape() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();

    // A real, secret file living outside the workspace roots.
    let secret = outside.path().join("secret.txt");
    fs::write(&secret, "original-secret\n").unwrap();

    // A symlink *inside* the root whose target escapes to the outside file.
    let evil_link = root.path().join("evil_link.txt");
    symlink(&secret, &evil_link).unwrap();

    let reg = registry();
    let _guard = PolicyGuard::worktree(&[root.path()]);

    // (1) Writing through the in-root → outside symlink must NOT clobber the
    // outside file.
    let write_res = call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&path_str(&evil_link))),
            ("content", vm_string("attacker-payload\n")),
        ],
    );
    assert!(
        write_res.is_err(),
        "write through an escaping symlink must be rejected, got {write_res:?}"
    );
    assert_eq!(
        fs::read_to_string(&secret).unwrap(),
        "original-secret\n",
        "the outside target must not be modified through the symlink"
    );

    // Deleting through the in-root → outside symlink must NOT remove the
    // outside file.
    let delete_res = call(
        &reg,
        "hostlib_tools_delete_file",
        &[("path", vm_string(&path_str(&evil_link)))],
    );
    assert!(
        delete_res.is_err(),
        "delete through an escaping symlink must be rejected, got {delete_res:?}"
    );
    assert!(
        secret.exists(),
        "the outside target must not be deleted through the symlink"
    );

    // (2) Isolate the no-follow guard: a symlink whose target is *in-root*
    // passes the canonical scope check, so only the new guard can stop the
    // write from following it.
    let in_root_target = root.path().join("victim.txt");
    fs::write(&in_root_target, "victim-original\n").unwrap();
    let benign_link = root.path().join("benign_link.txt");
    symlink(&in_root_target, &benign_link).unwrap();
    let write_through_in_root = call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&path_str(&benign_link))),
            ("content", vm_string("payload-via-symlink\n")),
        ],
    );
    // A symlink refusal is reported as one on every Unix, whatever errno the
    // platform uses for a refused no-follow open.
    assert!(
        matches!(
            write_through_in_root,
            Err(HostlibError::SandboxViolation { ref message, .. }) if message.contains("is a symlink")
        ),
        "the no-follow guard must refuse to write through a symlink-final path as a sandbox \
         violation, got {write_through_in_root:?}"
    );
    assert_eq!(
        fs::read_to_string(&in_root_target).unwrap(),
        "victim-original\n",
        "the symlink's target must not be modified by writing through the link"
    );

    // No regression: a normal in-root real file still writes, overwrites,
    // and deletes cleanly.
    let real = root.path().join("real.txt");
    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&path_str(&real))),
            ("content", vm_string("v1\n")),
        ],
    )
    .expect("in-root real-file create succeeds");
    assert_eq!(fs::read_to_string(&real).unwrap(), "v1\n");

    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string(&path_str(&real))),
            ("content", vm_string("v2\n")),
        ],
    )
    .expect("in-root real-file overwrite succeeds");
    assert_eq!(fs::read_to_string(&real).unwrap(), "v2\n");

    call(
        &reg,
        "hostlib_tools_delete_file",
        &[("path", vm_string(&path_str(&real)))],
    )
    .expect("in-root real-file delete succeeds");
    assert!(!real.exists());
}

#[cfg(unix)]
#[test]
fn write_surfaces_respect_symlinked_intermediate_directories() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new().unwrap();
    let outside = TempDir::new().unwrap();
    let real_dir = root.path().join("real");
    fs::create_dir(&real_dir).unwrap();
    symlink(&real_dir, root.path().join("inside_link")).unwrap();
    symlink(outside.path(), root.path().join("outside_link")).unwrap();

    let reg = registry();
    let _execution = ExecutionRootGuard::push(root.path());
    let _guard = PolicyGuard::worktree(&[root.path()]);

    call(
        &reg,
        "hostlib_tools_write_file",
        &[
            ("path", vm_string("inside_link/tool.txt")),
            ("content", vm_string("through in-root symlink\n")),
        ],
    )
    .expect("in-root symlinked intermediate tool write succeeds");
    assert_eq!(
        fs::read_to_string(real_dir.join("tool.txt")).unwrap(),
        "through in-root symlink\n"
    );

    call(
        &reg,
        "hostlib_fs_safe_text_patch",
        &[
            ("path", vm_string("inside_link/patch.txt")),
            ("content", vm_string("through in-root symlink patch\n")),
        ],
    )
    .expect("in-root symlinked intermediate safe_text_patch succeeds");
    assert_eq!(
        fs::read_to_string(real_dir.join("patch.txt")).unwrap(),
        "through in-root symlink patch\n"
    );

    assert_rejected(
        call(
            &reg,
            "hostlib_tools_write_file",
            &[
                ("path", vm_string("outside_link/tool.txt")),
                ("content", vm_string("escape\n")),
            ],
        ),
        "hostlib_tools_write_file",
    );
    assert!(
        !outside.path().join("tool.txt").exists(),
        "tool write must not follow an escaping intermediate symlink"
    );

    assert_rejected(
        call(
            &reg,
            "hostlib_fs_safe_text_patch",
            &[
                ("path", vm_string("outside_link/patch.txt")),
                ("content", vm_string("escape\n")),
            ],
        ),
        "hostlib_fs_safe_text_patch",
    );
    assert!(
        !outside.path().join("patch.txt").exists(),
        "safe_text_patch must not follow an escaping intermediate symlink"
    );
}

/// A linked folder inside the workspace passes the scope check, but the file
/// that would go is not the one the path names.
#[cfg(unix)]
#[test]
fn deletes_follow_no_linked_folder() {
    use std::os::unix::fs::symlink;

    for scoped in [true, false] {
        let root = TempDir::new().unwrap();
        let real = root.path().join("real");
        fs::create_dir_all(real.join("tree")).unwrap();
        let kept = real.join("tree/keep.txt");
        fs::write(&kept, "keep").unwrap();
        symlink(&real, root.path().join("linked")).unwrap();
        symlink(&kept, root.path().join("alias")).unwrap();
        let inside = fs::canonicalize(root.path()).unwrap();
        let through = inside.join("linked/tree");
        assert!(fs::canonicalize(&through).unwrap().starts_with(&inside));

        let reg = registry();
        let session = format!("linked-delete-{scoped}-{}", std::process::id());
        let in_session = |builtin: &str, more: &[(&str, VmValue)]| {
            let mut args = vec![("session_id", vm_string(&session))];
            args.extend_from_slice(more);
            call(&reg, builtin, &args)
        };
        in_session(
            "hostlib_fs_set_mode",
            &[
                ("mode", vm_string("staged")),
                ("root", vm_string(&path_str(&inside))),
            ],
        )
        .expect("set staged mode");
        // Staged while `linked` was still a folder.
        fs::remove_file(inside.join("linked")).unwrap();
        fs::create_dir_all(&through).unwrap();
        for path in ["linked/tree", "alias"] {
            in_session(
                "hostlib_tools_delete_file",
                &[
                    ("path", vm_string(&path_str(&inside.join(path)))),
                    ("recursive", VmValue::Bool(true)),
                ],
            )
            .expect("stage the delete");
        }
        fs::remove_dir_all(inside.join("linked")).unwrap();
        symlink(&real, inside.join("linked")).unwrap();

        let _guard = scoped.then(|| PolicyGuard::worktree(&[root.path()]));
        let result = in_session("hostlib_fs_commit_staged", &[]).expect("commit answers");

        assert!(kept.exists(), "scoped {scoped}: removed through the link");
        assert!(!inside.join("alias").is_symlink(), "a link itself can go");
        let VmValue::List(failed) = dict_get(&result, "failed_paths_with_reasons") else {
            panic!("a list of failures");
        };
        let VmValue::String(reason) = dict_get(&failed[0], "reason") else {
            panic!("a reason");
        };
        let named = fs::canonicalize(&kept).unwrap();
        let named = named.parent().unwrap().display().to_string();
        assert!(
            reason.contains("is a link") && reason.contains(&named),
            "{reason}"
        );
        in_session("hostlib_fs_discard_staged", &[]).ok();

        if scoped {
            let target = path_str(&through.join("keep.txt"));
            let direct = call(
                &reg,
                "hostlib_tools_delete_file",
                &[("path", vm_string(&target))],
            );
            assert!(kept.exists(), "deleted through the link");
            let error = direct.unwrap_err().to_string();
            assert!(error.contains("is a link"), "{error}");
        }
    }
}

#[cfg(unix)]
#[test]
fn deletes_work_in_a_workspace_opened_through_a_link() {
    let home = TempDir::new().unwrap();
    let real = home.path().join("workspace");
    fs::create_dir_all(real.join("folder")).unwrap();
    fs::write(real.join("folder/gone.txt"), "x").unwrap();
    let opened = home.path().join("opened");
    std::os::unix::fs::symlink(&real, &opened).unwrap();
    let reg = registry();
    let _guard = PolicyGuard::worktree(&[&opened]);

    call(
        &reg,
        "hostlib_tools_delete_file",
        &[(
            "path",
            vm_string(&path_str(&opened.join("folder/gone.txt"))),
        )],
    )
    .expect("the workspace's own link does not matter");

    assert!(!real.join("folder/gone.txt").exists());
}

/// A policy that closes `*.pem` and the folder `denied`, and the files it
/// leaves in a search for "needle".
pub(super) fn partly_closed() -> (TempDir, PolicyGuard) {
    let root = TempDir::new().unwrap();
    for name in ["open.rs", "closed.pem.rs", "server.pem", "denied/file.rs"] {
        let path = root.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "pub fn needle_function() {}\n").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("denied/file.rs", root.path().join("link.rs")).unwrap();
    push_execution_policy(CapabilityPolicy {
        sandbox_profile: SandboxProfile::Worktree,
        workspace_roots: vec![path_str(root.path())],
        process_sandbox: Box::new(ProcessSandboxPolicy {
            read_deny_roots: vec![path_str(&root.path().join("denied"))],
            read_deny_patterns: ["*.pem", "*.pem.rs"]
                .map(|pattern| DeniedPattern {
                    root: path_str(root.path()),
                    pattern: pattern.to_string(),
                })
                .to_vec(),
            ..Default::default()
        }),
        ..CapabilityPolicy::default()
    });
    (root, PolicyGuard)
}

pub(super) fn found(result: &VmValue, list: &str, key: &str) -> Vec<String> {
    let VmValue::Dict(result) = result else {
        panic!("a dict");
    };
    let Some(VmValue::List(rows)) = result.get(list) else {
        panic!("a list");
    };
    let mut names: Vec<_> = rows
        .iter()
        .map(|row| {
            let path = row.as_dict().expect("row")[key].display();
            let name = Path::new(&path).file_name().expect("name");
            name.to_string_lossy().into_owned()
        })
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn searching_finds_open_files_and_leaves_out_closed_ones() {
    let (root, _guard) = partly_closed();
    let base = path_str(root.path());
    let args = [("pattern", vm_string("needle")), ("path", vm_string(&base))];
    let result = call(&registry(), "hostlib_tools_search", &args).expect("search");
    assert_eq!(found(&result, "matches", "path"), ["open.rs"]);
}

/// What Git lists, or nothing when the scanner has to walk the folder itself.
struct Listed(Option<Vec<String>>);

impl GitCapabilities for Listed {
    fn list_files(&self, _root: &Path) -> Option<Vec<String>> {
        self.0.clone()
    }

    fn churn_scores(&self, _root: &Path) -> std::collections::BTreeMap<String, f64> {
        Default::default()
    }
}

#[test]
fn a_project_scan_reads_open_files_and_leaves_out_closed_ones() {
    let (root, _guard) = partly_closed();
    let listed = ["open.rs", "closed.pem.rs", "denied/file.rs", "link.rs"];
    for git in [Some(listed.map(str::to_string).to_vec()), None].map(Listed) {
        let result = scan_project_with_git(root.path(), ScanProjectOptions::default(), &git);
        let files: Vec<_> = result
            .files
            .iter()
            .map(|file| file.relative_path.as_str())
            .collect();
        assert_eq!(files, ["open.rs"]);
        assert!(result
            .symbols
            .iter()
            .any(|symbol| symbol.name == "needle_function"));
    }
}

#[test]
fn an_index_query_finds_open_files_and_leaves_out_closed_ones() {
    let (root, guard) = partly_closed();
    let index = registry_with(&[&CodeIndexCapability::new()]);
    let base = [("root", vm_string(&path_str(root.path())))];
    call(&index, "hostlib_code_index_rebuild", &base).expect("rebuild");
    let needle = [("needle", vm_string("needle_function"))];
    let query = || call(&index, "hostlib_code_index_query", &needle).expect("query");
    assert_eq!(found(&query(), "results", "path"), ["open.rs"]);
    drop(guard);
    assert_eq!(
        found(&query(), "results", "path"),
        ["closed.pem.rs", "file.rs", "open.rs"],
        "without the policy the same index finds all of them"
    );
}
