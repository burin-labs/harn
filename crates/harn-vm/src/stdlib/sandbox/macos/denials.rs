//! Denied patterns and closed folders as macOS profile rules.
//!
//! Every filter was measured against `sandbox-exec`, which reads a small
//! expression dialect of its own; see `denials_tests.rs`.

use std::path::{Path, PathBuf};

use super::super::denials::{escape_literal, name_regex, named_folders, Denials, PatternLimit};
use super::{append_read_denial, sandbox_profile_escape, sandbox_profile_path_aliases};

/// Append the rules after every grant, because the last match wins. Each name
/// reaches the profile only inside a quoted string, escaped by
/// [`sandbox_profile_escape`].
pub(super) fn append(profile: &mut String, denials: &Denials) -> Result<(), PatternLimit> {
    for folder in &denials.folders {
        let all = subpaths(std::slice::from_ref(&folder.path));
        for filter in without(&all, &subpaths(&folder.except)) {
            append_read_denial(profile, &filter);
        }
        for filter in without(&all, &subpaths(&folder.workspaces)) {
            append_change_denial(profile, &filter);
        }
        // Resolving an excepted path asks about the folders on the way to it.
        for open in &folder.except {
            for step in open.ancestors().skip(1) {
                if step.starts_with(&folder.path) {
                    for path in aliases(step) {
                        profile.push_str(&format!(
                            "(allow file-read-metadata (literal \"{}\"))\n",
                            sandbox_profile_escape(&path)
                        ));
                    }
                }
            }
        }
        append_pins(profile, &folder.path);
    }
    for denied in &denials.patterns {
        for filter in filters(&denied.root, &denied.pattern, &denials.reach)? {
            append_read_denial(profile, &filter);
            append_change_denial(profile, &filter);
        }
        for folder in named_folders(&denied.pattern)? {
            for filter in filters(&denied.root, folder, &denials.reach)? {
                profile.push_str(&format!(
                    "(deny file-write-unlink (require-all {filter} (vnode-type DIRECTORY)))\n"
                ));
            }
        }
        append_pins(profile, &denied.root.join("*"));
    }
    Ok(())
}

/// What a pattern matches: names below its root, and whole paths in `reach`.
fn filters(root: &Path, pattern: &str, reach: &[PathBuf]) -> Result<Vec<String>, PatternLimit> {
    let regex = |expression: String| format!("(regex \"{}\")", sandbox_profile_escape(&expression));
    if pattern.starts_with('/') {
        return sandbox_profile_path_aliases(pattern)
            .iter()
            .map(|name| Ok(regex(format!("^{}$", name_regex(name)?))))
            .collect();
    }
    let body = name_regex(pattern)?;
    let mut filters: Vec<_> = aliases(root)
        .iter()
        .map(|root| {
            regex(format!(
                "^{}/{body}$",
                escape_literal(root.trim_end_matches('/'))
            ))
        })
        .collect();
    if !reach.is_empty() {
        filters.push(format!(
            "(require-all (require-any {}) {})",
            subpaths(reach).join(" "),
            regex(format!("^{body}$"))
        ));
    }
    Ok(filters)
}

fn aliases(path: &Path) -> Vec<String> {
    sandbox_profile_path_aliases(&path.display().to_string())
}

fn subpaths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .flat_map(|path| aliases(path))
        .map(|path| format!("(subpath \"{}\")", sandbox_profile_escape(&path)))
        .collect()
}

fn without(all: &[String], open: &[String]) -> Vec<String> {
    if open.is_empty() {
        return all.to_vec();
    }
    let open = open.join(" ");
    all.iter()
        .map(|path| format!("(require-all {path} (require-not (require-any {open})))"))
        .collect()
}

/// Create and unlink are named because a grant that names them outranks a
/// wildcard denial.
pub(super) fn append_change_denial(profile: &mut String, filter: &str) {
    profile.push_str(&format!(
        "(deny file-write* {filter})\n(deny file-write-create file-write-unlink {filter})\n"
    ));
}

/// Keep every directory above `denied` where it is: moving one would carry the
/// denied path to a name no rule covers.
pub(super) fn append_pins(profile: &mut String, denied: &Path) {
    for ancestor in denied.ancestors().skip(1) {
        if ancestor.parent().is_none() {
            continue;
        }
        for path in aliases(ancestor) {
            profile.push_str(&format!(
                "(deny file-write-unlink (literal \"{}\"))\n",
                sandbox_profile_escape(&path)
            ));
        }
    }
}

#[cfg(test)]
#[path = "denials_tests.rs"]
mod tests;
