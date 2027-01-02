//! What a policy denies, answered the same way for Harn's file builtins and for
//! the profile of a confined child.
//!
//! A pattern has one meaning: [`harn_glob::match_name`], the matcher of path
//! rules. [`name_regex`] turns the expression that matcher compiles into the
//! dialect a macOS profile reads, so neither side has a parser of its own.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use regex::bytes::{Regex, RegexBuilder};

use super::{normalize_for_policy, paths::path_is_within, process_sandbox_read_deny_roots};
use crate::orchestration::CapabilityPolicy;

/// Why a pattern can't be held exactly as written.
pub type PatternLimit = &'static str;

const MALFORMED: PatternLimit = "the pattern is not valid";
/// A macOS profile reads `[...]` by other rules.
const CHARACTER_SET: PatternLimit = "character sets such as [a-c] are not supported";
/// The folder to keep in place can't be told apart from the file.
const FOLDER_CHOICE: PatternLimit = "a choice such as {a/b,c} can't contain a slash";

/// Why `pattern` can't be denied to confined commands on this system, if it
/// can't. A host asks before it passes the pattern on, so it can tell the person.
pub fn denied_pattern_limit(pattern: &str) -> Option<PatternLimit> {
    spelling_limit(pattern).or_else(system_limit)
}

fn spelling_limit(pattern: &str) -> Option<PatternLimit> {
    name_regex(pattern)
        .and_then(|_| named_folders(pattern))
        .err()
}

fn system_limit() -> Option<PatternLimit> {
    (!cfg!(target_os = "macos")).then_some("this system can't keep commands from single files")
}

/// Refuse a command rather than run it with a pattern left out or widened.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn refuse_limited_patterns(policy: &CapabilityPolicy) -> Result<(), crate::VmError> {
    for denied in &policy.process_sandbox.read_deny_patterns {
        if let Some(limit) = spelling_limit(&denied.pattern) {
            return Err(super::sandbox_rejection(format!(
                "the denied pattern {:?} can't be enforced: {limit}",
                denied.pattern
            )));
        }
    }
    Ok(())
}

/// The expression [`harn_glob::match_name`] tests, without its anchors, as a
/// macOS profile spells it.
///
/// The source holds groups, `.`, `*`, `?`, `|`, escaped ASCII and `\xNN` bytes,
/// and only a character set opens an unescaped bracket.
pub(super) fn name_regex(pattern: &str) -> Result<String, PatternLimit> {
    let source = harn_glob::name_regex(pattern)
        .filter(|_| !pattern.is_empty() && !pattern.contains('\0'))
        .ok_or(MALFORMED)?;
    let body = source
        .strip_prefix("(?-u)^")
        .and_then(|rest| rest.strip_suffix('$'))
        .ok_or(MALFORMED)?
        .replace("(?:", "(");
    let mut literal = Vec::new();
    let mut regex = String::new();
    let flush = |literal: &mut Vec<u8>, regex: &mut String| {
        let text = String::from_utf8(std::mem::take(literal)).ok()?;
        regex.push_str(&escape_literal(&text));
        Some(())
    };
    let mut chars = body.chars();
    while let Some(next) = chars.next() {
        match next {
            '\\' => match chars.next().ok_or(MALFORMED)? {
                'x' => {
                    let digits: String = chars.by_ref().take(2).collect();
                    let byte = u8::from_str_radix(&digits, 16);
                    literal.push(byte.map_err(|_| MALFORMED)?);
                }
                escaped => literal.extend(escaped.to_string().bytes()),
            },
            '[' => return Err(CHARACTER_SET),
            '(' | ')' | '|' | '.' | '*' | '?' => {
                flush(&mut literal, &mut regex).ok_or(MALFORMED)?;
                regex.push(next);
            }
            plain => literal.extend(plain.to_string().bytes()),
        }
    }
    flush(&mut literal, &mut regex).ok_or(MALFORMED)?;
    // A name equal to the pattern always matches, as in the matcher.
    if pattern.contains(['{', '\\']) {
        regex = format!("({regex}|{})", escape_literal(pattern));
    }
    Ok(regex)
}

/// `text` as an expression that matches only itself.
pub(super) fn escape_literal(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for next in text.chars() {
        if r"\.+*?()|[]{}^$".contains(next) {
            escaped.push('\\');
        }
        escaped.push(next);
    }
    escaped
}

/// The part of `pattern` before each slash, where it names a folder.
///
/// Moving such a folder would carry a file out of the pattern. `**/.env` names
/// none: the file matches wherever its folder goes.
pub(super) fn named_folders(pattern: &str) -> Result<Vec<&str>, PatternLimit> {
    let mut folders = Vec::new();
    let (mut depth, mut escaped) = (0_usize, false);
    for (at, next) in pattern.char_indices() {
        match next {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '/' if depth > 0 => return Err(FOLDER_CHOICE),
            '/' => {
                let (folder, _) = pattern.split_at(at);
                if folder.contains(|c| !matches!(c, '*' | '?' | '/')) {
                    folders.push(folder);
                }
            }
            _ => {}
        }
    }
    Ok(folders)
}

/// A name as the host compares it. A macOS profile ignores case and treats both
/// forms of an accented letter alike, whatever the volume does.
fn comparable(name: &str) -> String {
    if !cfg!(target_os = "macos") {
        return name.to_string();
    }
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    use unicode_normalization::UnicodeNormalization;
    name.nfd()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfd()
        .collect()
}

/// [`path_is_within`], with names compared as a profile compares them. What
/// doesn't exist yet has no spelling on disk to go by.
fn is_within(path: &Path, root: &Path) -> bool {
    if !cfg!(target_os = "macos") {
        return path_is_within(path, root);
    }
    let same = |name: &OsStr, wanted: &OsStr| {
        let (name, wanted) = (name.to_string_lossy(), wanted.to_string_lossy());
        name.eq_ignore_ascii_case(&wanted)
            || !(name.is_ascii() && wanted.is_ascii()) && comparable(&name) == comparable(&wanted)
    };
    let mut names = path.components();
    (root.components())
        .all(|wanted| (names.next()).is_some_and(|name| same(name.as_os_str(), wanted.as_os_str())))
}

#[cfg(target_os = "macos")]
use super::macos::sandbox_profile_path_aliases as spellings;

#[cfg(not(target_os = "macos"))]
fn spellings(path: &str) -> Vec<String> {
    vec![path.to_string()]
}

/// A denied folder or file, except for some of its entries.
#[derive(Clone, Debug)]
pub(super) struct ClosedFolder {
    pub(super) path: PathBuf,
    /// Left to the policy's other grants for reading.
    pub(super) except: Vec<PathBuf>,
    /// The excepted workspace roots, left to those grants for changes too.
    pub(super) workspaces: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub(super) struct ScopedPattern {
    /// What a pattern that doesn't start with `/` is relative to.
    pub(super) root: PathBuf,
    pub(super) pattern: String,
    /// Both as [`comparable`] names, made once: a check runs for every file.
    wanted_root: String,
    wanted: String,
}

impl ScopedPattern {
    fn new(root: PathBuf, pattern: &str) -> Self {
        Self {
            wanted_root: comparable(root.to_string_lossy().trim_end_matches('/')),
            wanted: comparable(pattern),
            pattern: pattern.to_string(),
            root,
        }
    }
}

/// One expression for all `patterns`, so a path that none of them closes costs
/// one comparison. It may match too much, never too little: a match is asked of
/// each pattern again. `None` when a pattern has no expression.
fn any_pattern(patterns: &[ScopedPattern]) -> Option<Regex> {
    let one = |denied: &ScopedPattern| {
        let source = harn_glob::name_regex(&denied.wanted)?;
        let body = source.strip_prefix("(?-u)^")?.strip_suffix('$')?;
        let literal = regex::escape(&denied.wanted);
        let root = regex::escape(&denied.wanted_root);
        Some(format!("(?u:{root}[/\\\\])?(?:{body}|(?u:{literal}))"))
    };
    let all: Vec<_> = patterns.iter().map(one).collect::<Option<_>>()?;
    RegexBuilder::new(&format!("(?-u)^(?:{})$", all.join("|")))
        .dot_matches_new_line(true)
        .build()
        .ok()
}

/// Every spelling of `path`, as [`comparable`] names.
fn comparable_names(path: &Path) -> Vec<String> {
    spellings(&comparable(&path.to_string_lossy()))
}

/// A path as the patterns see it.
struct Asked {
    names: Vec<String>,
    in_reach: bool,
}

/// Every denial of one policy.
#[derive(Clone, Debug, Default)]
pub(crate) struct Denials {
    pub(super) folders: Vec<ClosedFolder>,
    pub(super) patterns: Vec<ScopedPattern>,
    /// [`any_pattern`] of `patterns`.
    any: Option<Regex>,
    /// Where a relative pattern also matches the whole path, so a file moved
    /// out of the project stays denied. Nothing outside is affected: a rule for
    /// `*.pem` must not take the system's certificates from every command.
    pub(super) reach: Vec<PathBuf>,
}

impl Denials {
    /// `workspaces` are the roots the policy opens as projects, `writable` every
    /// other place it lets a child write.
    pub(crate) fn of(
        policy: &CapabilityPolicy,
        workspaces: &[PathBuf],
        writable: &[PathBuf],
    ) -> Self {
        let process = &policy.process_sandbox;
        let normalize = |path: &String| normalize_for_policy(Path::new(path));
        let whole = process_sandbox_read_deny_roots(policy)
            .into_iter()
            .map(|path| ClosedFolder {
                path,
                except: Vec::new(),
                workspaces: Vec::new(),
            });
        let folders = process.closed_folders.iter().map(|folder| {
            let path = normalize(&folder.path);
            let except: Vec<_> = folder.except.iter().map(normalize).collect();
            let opened = |root: &&PathBuf| {
                is_within(root, &path) && except.iter().any(|open| is_within(root, open))
            };
            ClosedFolder {
                workspaces: workspaces.iter().filter(opened).cloned().collect(),
                path,
                except,
            }
        });
        let patterns: Vec<_> = process
            .read_deny_patterns
            .iter()
            .map(|denied| ScopedPattern::new(normalize(&denied.root), &denied.pattern))
            .collect();
        Self {
            folders: whole.chain(folders).collect(),
            any: any_pattern(&patterns),
            patterns,
            reach: workspaces.iter().chain(writable).cloned().collect(),
        }
    }

    /// The rule that closes `path` for reading, as a person would name it.
    pub(crate) fn deny_read(&self, path: &Path) -> Option<String> {
        self.rule(path, |folder| &folder.except)
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn compares_once(&self) -> bool {
        self.any.is_some()
    }

    /// Drop closed folders that hold nothing below `root`, a folder that may
    /// itself be read.
    pub(super) fn keep_below(&mut self, root: &Path) {
        self.folders.retain(|folder| is_within(&folder.path, root));
    }

    /// Whether a closed folder leaves a place open at or below `path`.
    pub(super) fn opens_below(&self, path: &Path) -> bool {
        let mut open = self.folders.iter().flat_map(|folder| &folder.except);
        open.any(|open| is_within(open, path))
    }

    /// The denials that also bind Harn's own file functions.
    pub(crate) fn for_files(policy: &CapabilityPolicy, workspaces: &[PathBuf]) -> Self {
        let mut policy = std::borrow::Cow::Borrowed(policy);
        if (policy.process_sandbox.closed_folders.iter()).any(|folder| folder.commands_only) {
            let folders = &mut policy.to_mut().process_sandbox.closed_folders;
            folders.retain(|folder| !folder.commands_only);
        }
        Self::of(&policy, workspaces, &[])
    }

    pub(crate) fn deny_change(&self, path: &Path) -> Option<String> {
        self.rule(path, |folder| &folder.workspaces)
    }

    fn rule(&self, path: &Path, open: fn(&ClosedFolder) -> &Vec<PathBuf>) -> Option<String> {
        let folder = self.folders.iter().find(|folder| {
            is_within(path, &folder.path) && !open(folder).iter().any(|open| is_within(path, open))
        });
        if let Some(folder) = folder {
            return Some(folder.path.display().to_string());
        }
        if self.patterns.is_empty() {
            return None;
        }
        let names = comparable_names(path);
        if let Some(any) = &self.any {
            if !names.iter().any(|name| any.is_match(name.as_bytes())) {
                return None;
            }
        }
        let asked = self.asked(path, names);
        let denied = (self.patterns.iter()).find(|denied| asked.matches(denied, &denied.wanted))?;
        Some(denied.pattern.clone())
    }

    fn asked(&self, path: &Path, names: Vec<String>) -> Asked {
        Asked {
            names,
            in_reach: self.reach.iter().any(|root| is_within(path, root)),
        }
    }

    /// The rule that deleting or moving `path` would break, for the path itself
    /// or for something inside it.
    pub(crate) fn deny_removal(&self, path: &Path) -> Option<String> {
        let above = |denied: &Path| is_within(denied, path);
        let folder = self.folders.iter().find(|folder| above(&folder.path));
        let inside = folder.map(|folder| folder.path.display().to_string());
        let found = self.deny_change(path).or(inside);
        if found.is_some() || self.patterns.is_empty() || !path.is_dir() || path.is_symlink() {
            return found;
        }
        let asked = self.asked(path, comparable_names(path));
        let named = self.patterns.iter().find(|denied| {
            above(&denied.root)
                || named_folders(&denied.wanted)
                    .is_ok_and(|all| all.iter().any(|folder| asked.matches(denied, folder)))
        });
        if let Some(denied) = named {
            return Some(denied.pattern.clone());
        }
        let deadline = Instant::now() + SEARCH_TIME;
        for entry in walkdir::WalkDir::new(path)
            .into_iter()
            .filter_map(Result::ok)
        {
            if let Some(rule) = self.deny_change(entry.path()) {
                return Some(rule);
            }
            if Instant::now() > deadline {
                return Some("the folder is too large to search for closed files".to_string());
            }
        }
        None
    }
}

impl Asked {
    /// Whether `wanted`, which is the pattern of `denied` or a folder it names,
    /// is this path.
    fn matches(&self, denied: &ScopedPattern, wanted: &str) -> bool {
        let whole = || (self.names.iter()).any(|name| harn_glob::match_name(wanted, name));
        if wanted.starts_with('/') {
            return whole();
        }
        let inside = (self.names.iter()).find_map(|name| {
            name.strip_prefix(&denied.wanted_root)?
                .strip_prefix(std::path::is_separator)
        });
        inside.is_some_and(|rest| !rest.is_empty() && harn_glob::match_name(wanted, rest))
            || (self.in_reach && whole())
    }
}

/// How long one search for matching files may take.
const SEARCH_TIME: Duration = Duration::from_secs(2);
