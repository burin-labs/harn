//! Consolidated integration-test binary for `harn-hostlib`.
//!
//! Every former `tests/<name>.rs` integration file is now a submodule of this
//! single binary (`tests/harn_hostlib/<name>.rs`). Collapsing ~33 separate
//! integration binaries into one cuts total link time and shrinks the
//! `cargo nextest` archive — each extra binary otherwise pays a full link and
//! is stored separately in the archive.
//!
//! Conventions for files under `tests/harn_hostlib/`:
//! * Fixtures are addressed through `CARGO_MANIFEST_DIR` (e.g.
//!   `tests/fixtures/ast/...`), so they resolve identically regardless of the
//!   source file's location.
//! * Platform-gated files keep their own `#![cfg(...)]` inner attribute, so a
//!   module simply compiles to nothing on unsupported targets — no `cfg` on the
//!   `mod` line is needed here.
//! * `recursion_limit` is a crate-level-only attribute, so the raised limit
//!   that `code_librarian_recall` and `smoke_harn_script` used to declare per
//!   file is hoisted here to cover the whole binary.
#![recursion_limit = "256"]

#[allow(dead_code)]
mod sandbox_host {
    use harn_hostlib as host;
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/support/sandbox_host.rs"
    ));
}

#[allow(dead_code)]
mod support;

mod ast_builtins;
mod ast_fixtures;
mod ast_function_body_imports;
mod ast_language_coverage;
mod closed_files;
mod code_index;
mod code_index_cypher_recall;
mod code_index_graph_surface;
mod code_index_incremental;
mod code_index_live_state;
mod code_index_node_api;
mod code_index_scenario;
mod code_librarian_recall;
mod embed;
mod fs_path_scope;
mod fs_snapshot;
mod fs_staging;
mod fs_watch;
mod host_conditions;
mod operator_precedence_agreement;
mod parser_agreement_corpus;
mod prepared_source_verifier;
mod process_adoption_e2e;
mod process_artifact_retention;
mod process_command_grant_e2e;
mod process_owner_death_e2e;
#[cfg(target_os = "linux")]
mod process_reexec_e2e;
mod process_sandbox_env_e2e;
mod process_session_environment;
mod process_session_handles_e2e;
mod process_tools;
mod process_tools_background_schema;
mod process_tools_capture_transport;
mod process_tools_e2e;
mod process_tools_e2e_term_grace;
mod process_tools_toolchain;
mod process_tools_wait_command;
mod process_tools_wait_output;
mod registration;
mod sandbox_conformance;
mod sandbox_npm_offline_install;
mod scanner_e2e;
mod secret_store;
mod secret_store_os_native;
mod session;
mod smoke_harn_script;
mod tools_file_io;
mod tools_git;
mod tools_outline;
mod tools_search;
mod workspace_checkpoint;
#[cfg(unix)]
harn_hostlib::process_guardian_test_fixture!();
