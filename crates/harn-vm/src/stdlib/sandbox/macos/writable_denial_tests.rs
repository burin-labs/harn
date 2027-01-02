//! A read denial inside a writable root holds against renames (harn#9788) and
//! refuses changes to the denied path.
//!
//! A `file-read*` deny is path-based, so a child that can write the root could
//! rename the denied file, or a directory above it, and read it under the new
//! name. The profile also denies unlink, which covers rename, on the denied
//! subtree and on each directory above it. The control strips those rules from
//! the same rendered profile and shows each rename then leaks.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;

const SECRET: &str = "synthetic-denied-secret";

struct Fixture {
    _root: tempfile::TempDir,
    workspace: PathBuf,
    denied: PathBuf,
}

/// `<workspace>/a/dir/secret.json`, so the file, its directory, and the
/// directory above that can each be renamed.
fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("fixture root");
    let workspace = std::fs::canonicalize(root.path())
        .expect("canonical root")
        .join("workspace");
    let denied = workspace.join("a/dir/secret.json");
    std::fs::create_dir_all(denied.parent().unwrap()).expect("denied parent");
    std::fs::write(&denied, SECRET).expect("denied file");
    std::fs::write(workspace.join("a.txt"), "a").expect("source file");
    Fixture {
        _root: root,
        workspace,
        denied,
    }
}

fn profile(fixture: &Fixture) -> String {
    let policy = CapabilityPolicy {
        sandbox_profile: SandboxProfile::Worktree,
        workspace_roots: vec![fixture.workspace.display().to_string()],
        process_sandbox: Box::new(crate::orchestration::ProcessSandboxPolicy {
            read_deny_roots: vec![
                fixture.denied.display().to_string(),
                fixture
                    .workspace
                    .join("a/later/secret.json")
                    .display()
                    .to_string(),
            ],
            ..Default::default()
        }),
        ..CapabilityPolicy::default()
    };
    render_profile(&policy)
}

fn run(profile: &str, workspace: &Path, script: &str) -> String {
    let output = Command::new(SANDBOX_EXEC_PATH)
        .args(["-p", profile, "--", "/bin/sh", "-c", script])
        .current_dir(workspace)
        .output()
        .expect("run sandbox-exec");
    eprint!("{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Each script moves something on the path to the secret, then reads it under
/// the new name.
const RENAMES: &[(&str, &str)] = &[
    ("the file", "mv a/dir/secret.json moved; cat moved"),
    ("its directory", "mv a/dir moved; cat moved/secret.json"),
    (
        "the directory above",
        "mv a moved; cat moved/dir/secret.json",
    ),
];

#[test]
fn a_denied_file_inside_a_writable_root_cannot_be_renamed_out_of_its_denial() {
    let fixture = fixture();
    let profile = profile(&fixture);
    for (moved, script) in RENAMES {
        let stdout = run(&profile, &fixture.workspace, script);
        assert!(
            !stdout.contains(SECRET),
            "renaming {moved} exposed the denied file"
        );
        assert!(
            fixture.denied.exists(),
            "renaming {moved} moved the denied file"
        );
    }

    // The writable root stays writable around the denial.
    let stdout = run(
        &profile,
        &fixture.workspace,
        "cp a.txt b.txt && touch a/dir/created && rm a/dir/created && echo created",
    );
    assert_eq!(stdout.trim(), "created");
}

/// Each script changes the denied file, or creates something under a denied
/// path that doesn't exist yet.
const CHANGES: &[(&str, &str)] = &[
    ("overwriting", "echo changed > a/dir/secret.json"),
    ("appending", "echo changed >> a/dir/secret.json"),
    ("deleting", "rm -f a/dir/secret.json"),
    (
        "replacing",
        "echo changed > new; mv -f new a/dir/secret.json",
    ),
    (
        "creating",
        "mkdir -p a/later; echo changed > a/later/secret.json",
    ),
];

fn changed(fixture: &Fixture) -> bool {
    std::fs::read_to_string(&fixture.denied).ok().as_deref() != Some(SECRET)
        || fixture.workspace.join("a/later/secret.json").exists()
}

#[test]
fn a_denied_path_inside_a_writable_root_cannot_be_changed() {
    for (change, script) in CHANGES {
        let fixture = fixture();
        run(&profile(&fixture), &fixture.workspace, script);
        assert!(!changed(&fixture), "{change} changed a denied path");
    }
}

/// The control: without the write rules each script above changes something.
/// Not the deletion, which macOS 27 refuses for a file that can't be read.
#[test]
fn without_the_write_rules_each_change_reaches_the_denied_path() {
    for (change, script) in CHANGES.iter().filter(|(change, _)| *change != "deleting") {
        let fixture = fixture();
        run(&read_deny_only(&fixture), &fixture.workspace, script);
        assert!(changed(&fixture), "{change} proves nothing");
    }
}

/// The rendered profile without the write rules that belong to the denial.
fn read_deny_only(fixture: &Fixture) -> String {
    profile(fixture)
        .lines()
        .filter(|line| !line.starts_with("(deny file-write"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The control: the same profile without its write rules, which is the read
/// deny alone, lets every rename above reach the secret.
#[test]
fn without_the_unlink_rules_each_rename_reaches_the_denied_file() {
    for (moved, script) in RENAMES {
        let fixture = fixture();
        let stdout = run(&read_deny_only(&fixture), &fixture.workspace, script);
        assert!(
            stdout.contains(SECRET),
            "renaming {moved} did not reach the secret even without the unlink rules, so \
             the test above proves nothing"
        );
    }
}
