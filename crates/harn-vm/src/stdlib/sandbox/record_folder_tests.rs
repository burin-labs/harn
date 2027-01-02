//! Commands get their own record folder only while the run's places are closed
//! to them.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use super::{active_workspace_env_for_read, caller_decides, RECORD_ENV_KEYS, RECORD_FOLDERS};
use crate::orchestration::{CapabilityPolicy, ClosedFolder, ProcessSandboxPolicy, SandboxProfile};
use crate::runtime_paths::{run_root, state_root};
use crate::stdlib::sandbox::{command_output, ProcessCommandConfig};

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("project");
    let path = std::fs::canonicalize(dir.path()).expect("canonical project");
    (dir, path)
}

fn policy(project: &Path, closed: &[PathBuf]) -> CapabilityPolicy {
    let closed = closed.iter().map(|path| ClosedFolder {
        path: path.display().to_string(),
        except: Vec::new(),
        commands_only: true,
    });
    CapabilityPolicy {
        sandbox_profile: SandboxProfile::Worktree,
        workspace_roots: vec![project.display().to_string()],
        process_sandbox: Box::new(ProcessSandboxPolicy {
            closed_folders: closed.collect(),
            allow_child_workspace_write: true,
            ..Default::default()
        }),
        ..CapabilityPolicy::default()
    }
}

/// The folders a real command finds and can write. None where the host can't
/// confine a command and refuses it.
fn folders_of_a_command(
    project: &Path,
    closed: &[PathBuf],
    given: &[String],
) -> Option<Vec<String>> {
    let env = RECORD_ENV_KEYS.map(str::to_string).into_iter();
    let script = "for d in \"$HARN_STATE_DIR\" \"$HARN_RUN_DIR\"; do \
                  mkdir -p \"$d\" && echo record > \"$d/one\" && echo \"$d\"; done";
    crate::orchestration::push_execution_policy(policy(project, closed));
    let output = command_output(
        "/bin/sh",
        &["-c".to_string(), script.to_string()],
        &ProcessCommandConfig {
            cwd: Some(project.to_path_buf()),
            env: env.zip(given.iter().cloned()).collect(),
            ..Default::default()
        },
    );
    crate::orchestration::pop_execution_policy();
    if crate::sandbox_host::assert_unavailable_result(&output) {
        return None;
    }
    let output = output.expect("the command runs");
    let text = String::from_utf8_lossy(&output.stdout);
    Some(text.lines().map(str::to_string).collect())
}

#[test]
fn only_a_command_that_finds_the_places_closed_gets_its_own() {
    let (_dir, project) = project();
    let [state, runs] = [state_root(&project), run_root(&project)];
    let given = ["state", "runs"].map(|name| project.join(name).display().to_string());

    // Nothing closed, or something else closed.
    let Some(found) = folders_of_a_command(&project, &[], &given) else {
        eprintln!("record folders not_measured: host process confinement unavailable");
        return;
    };
    assert_eq!(found, given);
    let other = project.join("notes");
    let found = folders_of_a_command(&project, &[other], &given);
    assert_eq!(found.as_deref(), Some(&given[..]));

    // One place closed, or only a part of one: both move.
    for closed in [state.clone(), runs, state.join("events.sqlite")] {
        let moved = folders_of_a_command(&project, &[closed.clone()], &given).unwrap();
        assert_eq!(moved.len(), 2, "{closed:?}: the command writes to both");
        let [state, runs] = [&moved[0], &moved[1]].map(Path::new);
        assert_eq!(state.parent(), runs.parent(), "{closed:?}");
        assert!(!state.starts_with(&project), "{closed:?}: {moved:?}");
        let folder = state.parent().unwrap();
        let mode = folder.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(RECORD_FOLDERS
            .lock()
            .unwrap()
            .contains(&folder.to_path_buf()));
        std::fs::remove_dir_all(folder).unwrap();
    }
}

#[test]
fn a_read_in_harns_own_process_keeps_the_runs_places() {
    let (_dir, project) = project();
    crate::orchestration::push_execution_policy(policy(&project, &[state_root(&project)]));
    let read = active_workspace_env_for_read();
    crate::orchestration::pop_execution_policy();
    let read: BTreeMap<_, _> = read.into_iter().collect();
    assert!(read.contains_key("TMPDIR"));
    assert!(RECORD_ENV_KEYS.iter().all(|key| !read.contains_key(*key)));
}

#[test]
fn a_caller_that_names_one_folder_decides_about_both() {
    let [state, run] = RECORD_ENV_KEYS;
    assert!(caller_decides(run, |name| name == state));
    assert!(!caller_decides("TMPDIR", |name| name == state));
    assert!(!caller_decides(run, |name| name == "TMPDIR"));
}
