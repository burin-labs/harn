//! A file the policy closes stays closed for every builtin that could return
//! something from it, whether the builtin is given a path or finds the file.

use std::path::Path;

use harn_hostlib::schemas::{self, SchemaKind};
use harn_hostlib::{
    ast::AstCapability, code_index::CodeIndexCapability, fs::FsCapability,
    fs_snapshot::FsSnapshotCapability, fs_watch::FsWatchCapability, scanner::ScannerCapability,
    tools::ToolsCapability, workspace_checkpoint::WorkspaceCheckpointCapability, BuiltinRegistry,
    HostlibError,
};
use harn_vm::VmValue;
use tempfile::TempDir;

use super::fs_path_scope::{call, found, partly_closed, PolicyGuard};
use super::support::*;

/// Builtins that take a path and may answer for a closed file, and why.
const ANSWERS: &[(&str, &str)] = &[
    ("code_index/deps_get", "names of files"),
    ("code_index/file_hash_snapshot", "marks the file as closed"),
    ("code_index/id_to_path", "names of files"),
    ("code_index/imports_for", "names of files"),
    ("code_index/language_server", "names a language server"),
    ("code_index/lock_release", "a name to lock"),
    ("code_index/lock_try", "a name to lock"),
    ("code_index/path_to_id", "names of files"),
    ("code_index/reindex_file", "only says that it was indexed"),
    ("code_index/version_record", "a name to record"),
    ("fs/checkpoint_restore", "puts back copies, returns names"),
    ("fs/commit_staged", "works on staged text, returns names"),
    ("fs/discard_staged", "works on staged text, returns names"),
    (
        "fs/emit_safe_text_patch_result",
        "repeats its own arguments",
    ),
    ("fs/restore", "puts back copies, returns names"),
    ("fs_watch/subscribe", "names of files"),
    ("tools/git", "a folder, in which Git runs as a command"),
    ("tools/read_command_output", "only the output of a command"),
];

/// Every capability that reads files of the project, and an index of it.
fn indexed(root: &Path) -> BuiltinRegistry {
    let registry = registry_with(&[
        &ToolsCapability,
        &FsCapability,
        &FsSnapshotCapability,
        &FsWatchCapability,
        &WorkspaceCheckpointCapability,
        &ScannerCapability,
        &AstCapability,
        &CodeIndexCapability::new(),
    ]);
    let root = [("root", vm_string(&path_str(root)))];
    call(&registry, "hostlib_code_index_rebuild", &root).expect("rebuild");
    registry
}

/// Arguments for a builtin with this request schema, or `None` if it takes no
/// path of a file.
fn arguments(
    registry: &BuiltinRegistry,
    schema: &serde_json::Value,
    path: &Path,
) -> Option<Vec<(String, VmValue)>> {
    let properties = schema["properties"].as_object()?;
    let required = schema["required"].as_array().cloned().unwrap_or_default();
    let mut takes_a_file = false;
    let mut arguments = Vec::new();
    for name in properties.keys() {
        let value = match name.as_str() {
            "path" | "path_a" | "path_b" => vm_string(&path_str(path)),
            "paths" => vlist_str(&[&path_str(path)]),
            "file_id" => {
                let path = [("path", vm_string(&path_str(path)))];
                call(registry, "hostlib_code_index_path_to_id", &path).expect("a file id")
            }
            "start_line" | "end_line" => VmValue::Int(1),
            "dry_run" => VmValue::Bool(true),
            "replacement" => vm_string("pub fn other() {}\n"),
            "symbol" => vm_string("needle_function"),
            "to_path" => vm_string("moved.rs"),
            // Other languages are answered without reading the file.
            "language" if properties.contains_key("container_line") => vm_string("java"),
            _ if !required.iter().any(|required| required == name) => continue,
            "container_line" => VmValue::Int(1),
            "names" => vlist_str(&["needle_function"]),
            "function_name" => vm_string("needle_function"),
            "query" => vm_string("(function_item) @target"),
            "position" => vm_string("after"),
            "content" => vm_string("pub fn other() {}\n"),
            "operation" => vm_string("status"),
            "result" => dict(&[]),
            _ => vm_string("other"),
        };
        takes_a_file |= name.starts_with("path") || name == "file_id";
        arguments.push((name.clone(), value));
    }
    takes_a_file.then_some(arguments)
}

#[test]
fn every_builtin_that_takes_a_path_refuses_a_closed_file() {
    let (root, _guard): (TempDir, PolicyGuard) = partly_closed();
    let registry = indexed(root.path());
    let (mut tried, mut wrong) = (0, Vec::new());
    for builtin in registry.iter() {
        let name = format!("{}/{}", builtin.module, builtin.method);
        if ANSWERS.iter().any(|(answers, _)| *answers == name) {
            continue;
        }
        let schema = schemas::lookup(builtin.module, builtin.method, SchemaKind::Request)
            .unwrap_or_else(|| panic!("{name} has a schema"));
        let schema = serde_json::from_str(schema).expect("a schema");
        // The open file comes last: some of these builtins change it.
        for (file, closed) in [
            ("closed.pem.rs", true),
            ("denied/file.rs", true),
            ("open.rs", false),
        ] {
            let path = root.path().join(file);
            std::fs::write(&path, "pub fn needle_function() {}\n").unwrap();
            let Some(arguments) = arguments(&registry, &schema, &path) else {
                break;
            };
            tried += 1;
            let arguments: Vec<_> = arguments
                .iter()
                .map(|(name, value)| (name.as_str(), value.clone()))
                .collect();
            let result = call(&registry, builtin.name, &arguments);
            let refused = matches!(result, Err(HostlibError::SandboxViolation { .. }));
            let says = match &result {
                Ok(value) => value.display(),
                Err(error) => error.to_string(),
            };
            if refused != closed || (closed && says.contains("needle_function")) {
                wrong.push(format!("{name} for {file}: {says}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(tried >= 60, "only {tried} calls were made");
}

#[test]
fn the_exceptions_are_registered_builtins() {
    let (root, _guard) = partly_closed();
    let registry = indexed(root.path());
    for (name, _) in ANSWERS {
        let found = registry
            .iter()
            .any(|builtin| format!("{}/{}", builtin.module, builtin.method) == *name);
        assert!(found, "{name}");
    }
}

#[test]
fn what_the_index_answers_from_memory_leaves_out_closed_files() {
    let (root, guard) = partly_closed();
    let registry = indexed(root.path());
    let asked = |name: &str, key: &str, value: &str| {
        let result = call(&registry, name, &[(key, vm_string(value))]).expect(name);
        result.display()
    };
    let nodes = "MATCH (f:Function) RETURN f.path AS path";
    let answers = || {
        [
            asked("hostlib_code_index_cypher", "query", nodes),
            asked("hostlib_code_index_repo_map", "task", "needle_function"),
        ]
    };
    let words = || {
        let word = [("word", vm_string("needle_function"))];
        let result = call(&registry, "hostlib_code_index_word_get", &word).expect("word_get");
        extract_list(&result).len()
    };
    for answer in answers() {
        assert!(answer.contains("open.rs"), "{answer}");
        assert!(!answer.contains("closed.pem.rs"), "{answer}");
        assert!(!answer.contains("denied"), "{answer}");
    }
    assert_eq!(words(), 1);

    let paths = [("paths", vlist_str(&["open.rs", "closed.pem.rs"]))];
    let result = call(&registry, "hostlib_code_index_file_hash_snapshot", &paths).unwrap();
    assert_eq!(
        found(&result, "files", "path"),
        ["closed.pem.rs", "open.rs"]
    );
    let files = extract_list(&dict_field(&result, "files"));
    let sources = files
        .iter()
        .map(|file| extract_str(&dict_field(file, "hash_source")));
    assert_eq!(sources.collect::<Vec<_>>(), ["indexed", "closed"]);

    drop(guard);
    for answer in answers() {
        assert!(answer.contains("closed.pem.rs"), "{answer}");
    }
    assert_eq!(words(), 3);
}

/// The copies lie in the project under another name, so a closed file must not
/// be copied there.
#[test]
fn a_checkpoint_copies_open_files_and_not_closed_ones() {
    let (root, _guard) = partly_closed();
    let arguments = [
        ("session_id", vm_string("closed-files")),
        ("boundary_id", vm_string("first")),
        ("root", vm_string(&path_str(root.path()))),
    ];
    std::fs::write(root.path().join("closed.pem.rs"), "closed text").unwrap();
    std::fs::write(root.path().join("open.rs"), "open text").unwrap();
    let registry = indexed(root.path());
    let made = std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(root.path())
        .status();
    assert!(made.expect("git").success());
    call(&registry, "hostlib_fs_checkpoint_capture", &arguments).expect("capture");
    let copies: Vec<_> = walkdir::WalkDir::new(root.path().join(".harn"))
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .collect();
    assert!(copies.iter().any(|copy| copy == "open text"));
    assert!(!copies.iter().any(|copy| copy == "closed text"));
}
