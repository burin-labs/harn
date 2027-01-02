//! Durable Harn session-store primitive.
//!
//! One source of truth for persisted agent/session events (`Message`,
//! `ToolCall`, `ToolResult`, `Plan`, `Compaction`, `SystemReminder`,
//! `Hypothesis`, `Receipt`, `Reminder`, `PermissionDecision`, plus
//! arbitrary `Custom` shapes), snapshots, replay, fork/truncate, signed
//! receipts (Ed25519 over canonical JSON), and retention. Server and host
//! adapters can layer transport, auth, and product policy on top without
//! reimplementing transcript storage semantics.
//!
//! ## Layout
//!
//! - [`event`] - event taxonomy and canonical JSON encoder
//! - [`identity`] - typed producer identity over canonical signed headers
//! - [`lease`] - process-owned writer/maintenance exclusion
//! - [`redaction`] - dependency-inverted event redaction contract
//! - [`signing`] - Ed25519 chain hashes and receipt signatures
//! - [`store`] - public `SessionStore` trait and shared types
//! - [`memory`] - in-memory backend for tests and headless dev
//! - [`sqlite`] - persistent SQLite backend for local/self-hosted use
//! - [`wal_watch`] - read-only data_version + title snapshots for cross-process watchers
//! - [`retention`] - declarative per-tenant retention policy

pub mod boundary;
pub mod change;
pub mod control;
pub mod cuts;
pub mod event;
pub mod identity;
pub mod lease;
pub mod memory;
pub(crate) mod memory_helpers;
mod process_locks;
pub mod redaction;
pub mod retention;
pub mod search;
pub mod signing;
pub mod sqlite;
pub mod store;
pub mod task;
pub mod wal_watch;
mod workspace_roots;

/// Default database name inside a session-store state directory.
pub const SESSION_STORE_DATABASE_FILE: &str = "session-store.sqlite";

pub use boundary::{
    CanonicalHistoryBoundaries, CanonicalHistoryPosition, CanonicalSessionBoundary,
    CANONICAL_HISTORY_BOUNDARIES_SCHEMA, CANONICAL_SESSION_BOUNDARY_SCHEMA,
};
pub use change::{SessionChangeObserver, SharedSessionChangeObserver};
pub use control::{
    ControlAction, ControlEvent, ControlGoal, ControlProvenance, CONTROL_EVENT_KIND,
    CONTROL_EVENT_SCHEMA,
};
pub use cuts::{HistoryCuts, CUT_FROM_FIELD, MESSAGE_REMOVED_KIND};
pub use event::{
    canonical_event_bytes, canonical_json_bytes, AppendEvent, EventId, EventSignature,
    SessionEventKind, StoredEvent,
};
pub use identity::{EventIdentity, EventIdentityError, EventIdentityField};
pub use lease::{
    session_lease_directory, session_write_lease_path, SessionLeaseError, SessionMaintenanceLease,
    SessionWriteLease, TaskExecutionLease,
};
pub use memory::MemorySessionStore;
pub use redaction::{EventRedactor, SharedEventRedactor};
pub use retention::{ArchiveSink, RetentionPolicy, SharedArchiveSink, Tombstone};
pub use search::{
    cosine, default_embedder, event_search_text, Embedder, LexicalEmbedder, SearchFilter,
    SearchHit, SearchMode, SearchQuery, SearchResponse, DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT,
};
pub use signing::{
    chain_root_fold, chain_root_hash, chain_root_init, compute_record_hash, re_anchor_events,
    verify_event, verify_event_chain, verify_receipt_root, verify_session_chain, SessionSigner,
    VerifyError, ALGORITHM as SIGNATURE_ALGORITHM,
};
pub use sqlite::{SessionJournalPresence, SqliteSessionStore};
pub use store::{
    CreateSession, EventPage, ForkResult, ImportResult, ImportSession, ListFilter, ListOrder,
    ListSortKey, ReadRange, SessionId, SessionImporter, SessionMeta, SessionStatus, SessionStore,
    SessionType, SharedSessionStore, Snapshot, SnapshotId, StoreContention, StoreError, StoreHooks,
    StoreResult, SweepReport, TruncateResult, UpdateSession, VerifyFailure, VerifyReport,
    MAX_READ_BATCH,
};
