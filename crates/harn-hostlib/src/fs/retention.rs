//! Removing what a staged session no longer needs.

use std::collections::BTreeSet;
use std::fs as stdfs;

use harn_vm::runtime_paths::linked_state_folder;

use super::{session_dir, SessionState, StagedEntry};

/// Remove the stored bodies no entry refers to. Only names [`super::write_body`]
/// gives a body are considered.
pub(super) fn prune_unreferenced_bodies(state: &SessionState) {
    let live: BTreeSet<&str> = state
        .entries
        .values()
        .filter_map(|entry| match entry {
            StagedEntry::Write { body_hash, .. } => Some(body_hash.as_str()),
            StagedEntry::Delete { .. } => None,
        })
        .collect();
    let body_dir = session_dir(&state.root, &state.session_id).join("bodies");
    if linked_state_folder(&body_dir).is_some() {
        return;
    }
    let Ok(entries) = stdfs::read_dir(&body_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| is_body_name(name) && !live.contains(name))
        {
            let _ = stdfs::remove_file(entry.path());
        }
    }
}

pub(super) fn remove_session_dir(state: &SessionState) -> Result<(), String> {
    let dir = session_dir(&state.root, &state.session_id);
    if let Some(link) = linked_state_folder(&dir) {
        return Err(format!(
            "remove staged session {}: {} is a link",
            dir.display(),
            link.display()
        ));
    }
    match stdfs::remove_dir_all(&dir) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("remove staged session {}: {err}", dir.display()))
        }
        _ => Ok(()),
    }
}

fn is_body_name(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
