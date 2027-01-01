use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, TransactionBehavior};
use serde_json::{json, Map, Value};

use super::{
    chrono_now_iso, merge_namespace_shard, namespace_path_component, NamespaceChanges,
    PathMetadata, NAMESPACE_ENTRIES_FILE,
};

/// How long a save waits for other writers of the same entries file.
const SAVE_WAIT: Duration = Duration::from_secs(3);

/// Loaded form of a namespace shard: directory entries plus file entries
/// keyed by normalized relative path. File entries do not inherit.
#[derive(Default)]
pub(super) struct LoadedEntries {
    pub(super) dirs: BTreeMap<String, PathMetadata>,
    pub(super) files: BTreeMap<String, PathMetadata>,
}

pub(super) trait MetadataBackend {
    fn backend_name(&self) -> &'static str;
    fn load(&self, root: &Path) -> Result<LoadedEntries, String>;
    /// Merge `changes` into what the store holds for `namespace` now.
    fn save(&self, root: &Path, namespace: &str, changes: &NamespaceChanges) -> Result<(), String>;
}

#[derive(Default)]
pub(super) struct FilesystemMetadataBackend;

impl FilesystemMetadataBackend {
    pub(super) fn new() -> Self {
        Self
    }
}

impl MetadataBackend for FilesystemMetadataBackend {
    fn backend_name(&self) -> &'static str {
        "filesystem"
    }

    fn load(&self, root: &Path) -> Result<LoadedEntries, String> {
        let mut loaded = LoadedEntries::default();
        let namespace_dirs = match std::fs::read_dir(root) {
            Ok(read_dir) => read_dir,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(loaded),
            Err(error) => return Err(format!("metadata load: {error}")),
        };

        let mut dirs = namespace_dirs
            .flatten()
            .filter(|entry| entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false))
            .collect::<Vec<_>>();
        dirs.sort_by_key(|entry| entry.file_name());

        for dir in dirs {
            let shard_path = dir.path().join(NAMESPACE_ENTRIES_FILE);
            let Ok(contents) = std::fs::read_to_string(&shard_path) else {
                continue;
            };
            merge_namespace_shard(&mut loaded, &contents);
        }

        Ok(loaded)
    }

    fn save(&self, root: &Path, namespace: &str, changes: &NamespaceChanges) -> Result<(), String> {
        let path = root
            .join(namespace_path_component(namespace))
            .join(NAMESPACE_ENTRIES_FILE);
        std::fs::create_dir_all(path.parent().unwrap_or(root))
            .map_err(|error| format!("metadata mkdir: {error}"))?;
        merge_into_file(&path, SAVE_WAIT, |shard| {
            for ((section, key), change) in changes {
                let fields = object_field(object_field(shard, section), key);
                if change.replace {
                    fields.clear();
                }
                fields.extend(change.fields.clone());
            }
            object_field(shard, "entries");
            shard.insert("version".to_string(), json!(1));
            shard.insert("namespace".to_string(), json!(namespace));
            shard.insert("backend".to_string(), json!(self.backend_name()));
            shard.insert("generatedAt".to_string(), json!(chrono_now_iso()));
        })
        .map_err(|error| format!("metadata save {}: {error}", path.display()))
    }
}

fn object_field<'a>(object: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let value = object.entry(key).or_insert(Value::Null);
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut().expect("set to an object above")
}

/// Apply `merge` to the JSON object stored at `path`, keeping what other
/// processes saved there. The new file is written and flushed first; the lock
/// is held only to check that the original is still the one that was merged
/// and to swap the files. Otherwise the merge starts over.
pub(super) fn merge_into_file(
    path: &Path,
    wait: Duration,
    merge: impl Fn(&mut Map<String, Value>),
) -> io::Result<()> {
    let deadline = Instant::now() + wait;
    loop {
        let original = read_if_present(path)?;
        let mut object = original
            .as_deref()
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or_default();
        merge(&mut object);
        let staged = path.with_file_name(crate::atomic_io::temp_sibling_name_os(
            NAMESPACE_ENTRIES_FILE.as_ref(),
        ));
        let swapped = write_flushed(&staged, &object, path).and_then(|()| {
            with_lock(path, deadline, || {
                let unchanged = read_if_present(path)? == original;
                if unchanged {
                    std::fs::rename(&staged, path)?;
                }
                Ok(unchanged)
            })
        });
        if !matches!(swapped, Ok(true)) {
            let _ = std::fs::remove_file(&staged);
        }
        if swapped? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "other processes kept changing the file",
            ));
        }
    }
}

fn read_if_present(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Write the file that takes the place of `replaces`, with its permissions.
fn write_flushed(path: &Path, object: &Map<String, Value>, replaces: &Path) -> io::Result<()> {
    let mut file = std::fs::File::create(path)?;
    if let Ok(metadata) = std::fs::metadata(replaces) {
        file.set_permissions(metadata.permissions())?;
    }
    file.write_all(&serde_json::to_vec_pretty(object)?)?;
    file.sync_all()
}

/// The lock belongs to the file: a SQLite database beside it, which every
/// program that writes the file can take and which a crash releases.
pub(super) fn lock_path(path: &Path) -> PathBuf {
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock.sqlite3");
    lock.into()
}

fn with_lock<T>(
    path: &Path,
    deadline: Instant,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    let mut connection = Connection::open(lock_path(path)).map_err(io::Error::other)?;
    connection
        .busy_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(io::Error::other)?;
    connection
        .execute_batch("PRAGMA journal_mode=DELETE;")
        .map_err(io::Error::other)?;
    // Dropping the transaction releases the lock; nothing is stored in it.
    let _transaction = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    operation()
}
