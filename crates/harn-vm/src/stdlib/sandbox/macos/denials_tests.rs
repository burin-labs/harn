//! Denied patterns and closed folders, asked of Harn's own check and of the
//! real macOS sandbox, which must agree.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::super::super::denials::{denied_pattern_limit, Denials};
use super::super::super::{check_fs_path_scope, FsAccess};
use super::super::{render_profile, SANDBOX_EXEC_PATH};
use crate::orchestration::{
    CapabilityPolicy, ClosedFolder, DeniedPattern, ProcessSandboxPolicy, ProcessSandboxPreset,
    SandboxProfile,
};

const SECRET: &str = "synthetic-denied-secret";

/// A project, a second writable place, and a place commands may only read.
struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
    temp: PathBuf,
    outside: PathBuf,
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().expect("fixture root");
    let base = std::fs::canonicalize(root.path()).expect("canonical root");
    let place = |name: &str| {
        let path = base.join(name);
        std::fs::create_dir(&path).expect("place");
        path
    };
    Fixture {
        project: place("project"),
        temp: place("temp"),
        outside: place("outside"),
        _root: root,
    }
}

fn write(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).expect("parent");
    std::fs::write(path, SECRET).expect("file");
}

fn policy(fixture: &Fixture, process: ProcessSandboxPolicy) -> CapabilityPolicy {
    let text = |path: &PathBuf| path.display().to_string();
    CapabilityPolicy {
        sandbox_profile: SandboxProfile::Worktree,
        workspace_roots: vec![text(&fixture.project)],
        process_sandbox: Box::new(ProcessSandboxPolicy {
            presets: Some(vec![
                ProcessSandboxPreset::SystemRuntime,
                ProcessSandboxPreset::DeveloperToolchains,
            ]),
            write_roots: vec![text(&fixture.temp)],
            read_roots: vec![text(&fixture.outside)],
            ..process
        }),
        ..CapabilityPolicy::default()
    }
}

fn closed(fixture: &Fixture, patterns: &[&str]) -> CapabilityPolicy {
    let denied = |pattern: &&str| DeniedPattern {
        root: fixture.project.display().to_string(),
        pattern: (*pattern).to_string(),
    };
    policy(
        fixture,
        ProcessSandboxPolicy {
            read_deny_patterns: patterns.iter().map(denied).collect(),
            ..Default::default()
        },
    )
}

fn denials(fixture: &Fixture, policy: &CapabilityPolicy) -> Denials {
    Denials::of(
        policy,
        std::slice::from_ref(&fixture.project),
        std::slice::from_ref(&fixture.temp),
    )
}

fn run(policy: &CapabilityPolicy, cwd: &Path, script: &str, args: &[&Path]) -> String {
    let output = Command::new(SANDBOX_EXEC_PATH)
        .args([
            "-p",
            &render_profile(policy),
            "--",
            "/bin/sh",
            "-c",
            script,
            "sh",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("run sandbox-exec");
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(
        !errors.contains("sandbox-exec:"),
        "the profile was refused: {errors}"
    );
    eprint!("{errors}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A pattern, a file in the project, and whether the file is denied.
const CASES: &[(&str, &str, bool)] = &[
    (".env", ".env", true),
    (".env", "dir/.env", false),
    (".env", ".env.example", false),
    ("**/.env", ".env", true),
    ("**/.env", "a/b/.env", true),
    ("**/.env", "a/x.env", false),
    ("*.pem", "server.pem", true),
    ("*.pem", "a/b/server.pem", true),
    ("*.pem", "server.pem.txt", false),
    ("keys/*", "keys/a/b", true),
    ("keys/**", "keys/a/b", true),
    ("keys/**", "other/a", false),
    ("src/**/key", "src/key", true),
    ("src/**/key", "src/a/b/key", true),
    ("a?c", "abc", true),
    ("a?c", "ac", false),
    ("*.{pem,key}", "a/server.key", true),
    ("*.{pem,key}", "server.txt", false),
    ("{a,b}", "{a,b}", true),
    ("a b/c d", "a b/c d", true),
    ("it's", "it's", true),
    ("say \"hi\"", "say \"hi\"", true),
    (r"a\*c", "a*c", true),
    (r"a\*c", "abc", false),
    (r"a\\c", r"a\c", true),
    ("a\nc", "a\nc", true),
    ("a*c", "a\nc", true),
    ("a\tc;#&-~|+(d)$^", "a\tc;#&-~|+(d)$^", true),
    ("a.c", "abc", false),
    ("x\"))(allow default)(\"", "x\"))(allow default)(\"", true),
    ("x\"))(allow default)(\"", "other", false),
    ("f\u{fc}r", "f\u{fc}r", true),
    ("f\u{fc}r", "fu\u{308}r", true),
    ("fu\u{308}r", "f\u{fc}r", true),
    ("f*r", "f\u{fc}r", true),
    ("\u{dc}BER", "\u{fc}ber", true),
    ("STRASSE", "stra\u{df}e", true),
    (".ENV", ".env", true),
    ("\u{1f600}*", "\u{1f600}a", true),
];

#[test]
fn a_pattern_gives_one_answer_in_harn_and_in_the_sandbox() {
    for (pattern, name, denied) in CASES {
        let fixture = fixture();
        // The second pattern shows that the first one closed no rule text.
        let policy = closed(&fixture, &[pattern, "kept"]);
        let file = fixture.project.join(name);
        let kept = fixture.project.join("kept");
        write(&file);
        write(&kept);
        assert_eq!(denied_pattern_limit(pattern), None, "{pattern:?}");
        assert!(
            denials(&fixture, &policy).compares_once(),
            "{pattern:?} has no expression"
        );
        assert_eq!(
            denials(&fixture, &policy).deny_read(&file).is_some(),
            *denied,
            "Harn's check of {name:?} against {pattern:?}"
        );
        let read =
            |path: &Path| run(&policy, &fixture.project, "cat \"$1\"", &[path]).contains(SECRET);
        assert_eq!(
            !read(&file),
            *denied,
            "the sandbox, {name:?} against {pattern:?}"
        );
        assert!(!read(&kept), "{pattern:?} opened another denied file");
    }
}

#[test]
fn a_pattern_outside_the_dialect_is_named_and_refused() {
    for (pattern, limit) in [
        ("*.[ch]", "character sets"),
        ("[!a]", "character sets"),
        ("{a/b,c}", "a choice"),
        ("{a", "not valid"),
        ("a\\", "not valid"),
        ("a\0b", "not valid"),
        ("", "not valid"),
    ] {
        let reason = denied_pattern_limit(pattern).expect("a reason");
        assert!(reason.contains(limit), "{pattern:?}: {reason}");
        let refusal =
            super::super::super::denials::refuse_limited_patterns(&closed(&fixture(), &[pattern]))
                .expect_err("a command must not run without the pattern");
        assert!(refusal.to_string().contains("can't be enforced"));
    }
}

/// Patterns that fit anywhere leave folders free to move and delete, and the
/// file stays denied wherever its folder went.
#[test]
fn a_denied_file_stays_denied_when_its_folder_moves() {
    for (pattern, name) in [("**/.env", ".env"), ("*.pem", "server.pem")] {
        for target in ["moved", "$1/moved"] {
            let fixture = fixture();
            let policy = closed(&fixture, &[pattern]);
            write(&fixture.project.join("dir").join(name));
            std::fs::write(fixture.project.join("dir/a.txt"), "neighbour").unwrap();
            let script = format!("mv dir \"{target}\"; cat \"{target}/a.txt\" \"{target}/{name}\"");
            let stdout = run(&policy, &fixture.project, &script, &[&fixture.temp]);
            assert_eq!(stdout, "neighbour", "{pattern} moved to {target}");
        }
    }
}

#[test]
fn branches_and_build_folders_work_with_patterns_that_fit_anywhere() {
    let fixture = fixture();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(&fixture.project)
            .output()
            .expect("git");
        assert!(status.status.success(), "{args:?}: {status:?}");
    };
    git(&["init", "-q", "-b", "small"]);
    std::fs::write(fixture.project.join(".gitignore"), ".env\nbuild\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "small"]);
    git(&["checkout", "-q", "-b", "large"]);
    std::fs::create_dir_all(fixture.project.join("feature/deep")).unwrap();
    std::fs::write(fixture.project.join("feature/deep/a.txt"), "a").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "large"]);
    write(&fixture.project.join(".env"));
    std::fs::create_dir_all(fixture.project.join("build/out")).unwrap();
    std::fs::write(fixture.project.join("build/out/x.o"), "x").unwrap();

    let policy = closed(&fixture, &["**/.env", "*.pem"]);
    let stdout = run(
        &policy,
        &fixture.project,
        "export GIT_CONFIG_GLOBAL=/dev/null; git checkout -q small && rm -rf build && git checkout -q large && echo done; cat .env",
        &[],
    );
    assert_eq!(stdout, "done\n");
    assert!(!fixture.project.join("build").exists());
    assert!(fixture.project.join("feature/deep/a.txt").exists());
}

/// A pattern that names a folder keeps that folder where it is.
#[test]
fn a_folder_that_a_pattern_names_cannot_be_moved() {
    let fixture = fixture();
    let policy = closed(&fixture, &["Sources/**/Secret.swift"]);
    write(&fixture.project.join("Sources/a/Secret.swift"));
    std::fs::write(fixture.project.join("Sources/a/b.swift"), "b").unwrap();
    std::fs::create_dir(fixture.project.join("build")).unwrap();
    let stdout = run(
        &policy,
        &fixture.project,
        "mv Sources/a \"$1/a\"; cat \"$1/a/Secret.swift\" Sources/a/Secret.swift; \
         rm Sources/a/b.swift && mv build other && echo free",
        &[&fixture.temp],
    );
    assert_eq!(stdout, "free\n");
}

#[test]
fn a_relative_pattern_leaves_files_outside_the_writable_places_alone() {
    let fixture = fixture();
    let certificate = fixture.outside.join("system.pem");
    write(&certificate);
    let relative = closed(&fixture, &["*.pem"]);
    let absolute = closed(&fixture, &[&format!("{}/*", fixture.outside.display())]);
    for (policy, denied) in [(&relative, false), (&absolute, true)] {
        assert_eq!(
            denials(&fixture, policy).deny_read(&certificate).is_some(),
            denied
        );
        let stdout = run(policy, &fixture.project, "cat \"$1\"", &[&certificate]);
        assert_eq!(!stdout.contains(SECRET), denied);
    }
}

#[test]
fn a_folder_that_holds_a_denied_file_cannot_be_removed_by_harn() {
    let fixture = fixture();
    let policy = closed(&fixture, &["**/.env"]);
    write(&fixture.project.join("dir/deep/.env"));
    write(&fixture.project.join("free/a.txt"));
    let denials = denials(&fixture, &policy);
    assert_eq!(
        denials
            .deny_removal(&fixture.project.join("dir"))
            .as_deref(),
        Some("**/.env")
    );
    assert_eq!(denials.deny_removal(&fixture.project.join("free")), None);
}

/// A closed home with one readable entry and one opened project inside it.
#[test]
fn a_closed_folder_keeps_only_its_exceptions_open() {
    let base = fixture();
    let home = base.outside.join("home");
    let project = home.join("workers/app");
    for name in [
        "notes",
        "skills/a",
        "workers/app/file",
        "workers/other/file",
    ] {
        write(&home.join(name));
    }
    let mut policy = policy(
        &base,
        ProcessSandboxPolicy {
            closed_folders: vec![ClosedFolder {
                path: home.display().to_string(),
                except: vec![
                    home.join("skills").display().to_string(),
                    project.display().to_string(),
                ],
                commands_only: false,
            }],
            ..Default::default()
        },
    );
    policy.workspace_roots = vec![project.display().to_string()];
    policy.process_sandbox.write_roots = vec![base.outside.display().to_string()];
    let denials = Denials::of(
        &policy,
        std::slice::from_ref(&project),
        std::slice::from_ref(&base.outside),
    );
    for (name, read, change) in [
        ("notes", false, false),
        ("skills/a", true, false),
        ("workers/app/file", true, true),
        ("workers/other/file", false, false),
        ("created", false, false),
    ] {
        let path = home.join(name);
        assert_eq!(
            denials.deny_read(&path).is_none(),
            read,
            "Harn reads {name}"
        );
        assert_eq!(
            denials.deny_change(&path).is_none(),
            change,
            "Harn changes {name}"
        );
        let stdout = run(
            &policy,
            &project,
            "cat \"$1\"; echo more >> \"$1\" && echo changed",
            &[&path],
        );
        assert_eq!(stdout.contains(SECRET), read, "a command reads {name}");
        assert_eq!(
            stdout.contains("changed"),
            change,
            "a command changes {name}"
        );
    }
    let stdout = run(
        &policy,
        &project,
        "pwd -P; ls ../..; mv ../.. \"$1/x\"",
        &[&base.outside],
    );
    assert_eq!(stdout.trim(), project.display().to_string());
    assert!(home.exists());
}

/// A volume that ignores case takes any spelling, also for a folder that
/// doesn't exist yet. Harn's own functions and a command get the same answer.
#[test]
fn a_denied_folder_is_denied_in_every_spelling() {
    let fixture = fixture();
    let text = |name: &str| fixture.project.join(name).display().to_string();
    write(&fixture.project.join("Exists/a"));
    write(&fixture.project.join("Neighbour/a"));
    for closed in [false, true] {
        let names = ["Exists", "Later", "F\u{fc}r"].map(text);
        let folder = |path: &String| ClosedFolder {
            path: path.clone(),
            except: vec![format!("{path}/Open")],
            commands_only: false,
        };
        let process = if closed {
            ProcessSandboxPolicy {
                closed_folders: names.iter().map(folder).collect(),
                ..Default::default()
            }
        } else {
            ProcessSandboxPolicy {
                read_deny_roots: names.to_vec(),
                ..Default::default()
            }
        };
        let mut policy = policy(&fixture, process);
        policy.process_sandbox.allow_child_workspace_write = true;
        for (name, denied) in [
            ("Exists/a", true),
            ("exists/a", true),
            ("EXISTS", true),
            ("Later/a", true),
            ("later/a", true),
            ("LATER", true),
            ("fu\u{308}R/a", true),
            ("later.txt", false),
            ("neighbour/a", false),
            ("exists/open/a", !closed),
            ("later/OPEN/a", !closed),
        ] {
            let path = fixture.project.join(name);
            crate::orchestration::push_execution_policy(policy.clone());
            let read = check_fs_path_scope(&path, FsAccess::Read);
            let changes = [FsAccess::Write, FsAccess::Delete]
                .map(|access| check_fs_path_scope(&path, access).is_err());
            crate::orchestration::pop_execution_policy();
            assert_eq!(read.is_err(), denied, "Harn reads {name}");
            let kept = denied || name.to_lowercase().contains("open");
            assert_eq!(changes, [kept; 2], "Harn changes {name}");
        }
        let script = "cat exists/a; mkdir later; echo x > later; cat neighbour/a";
        let stdout = run(&policy, &fixture.project, script, &[]);
        assert_eq!(stdout, SECRET, "only the neighbour is readable");
        assert!(!fixture.project.join("later").exists());
    }
}

/// The host's own records: a command reads and writes none of them, while the
/// host keeps writing through Harn's file functions. Without `commands_only`
/// the same folder is closed to both.
#[test]
fn a_folder_closed_to_commands_only_stays_open_to_file_functions() {
    let fixture = fixture();
    let record = fixture.project.join("records/one");
    write(&record);
    for commands_only in [true, false] {
        let mut policy = policy(
            &fixture,
            ProcessSandboxPolicy {
                closed_folders: vec![ClosedFolder {
                    path: fixture.project.join("records").display().to_string(),
                    except: Vec::new(),
                    commands_only,
                }],
                ..Default::default()
            },
        );
        policy.process_sandbox.allow_child_workspace_write = true;
        let script = "cat \"$1\"; echo more >> \"$1\" && echo changed; echo ran";
        assert_eq!(run(&policy, &fixture.project, script, &[&record]), "ran\n");

        crate::orchestration::push_execution_policy(policy);
        let checks = [FsAccess::Read, FsAccess::Write]
            .map(|access| check_fs_path_scope(&record, access).is_ok());
        crate::orchestration::pop_execution_policy();
        assert_eq!(checks, [commands_only; 2]);
    }
}
