// Tests own their tasks and run no branch, so they spawn raw.
#![allow(clippy::disallowed_methods)]
//! Consolidated integration-test binary for the `harn-vm` crate.
//!
//! Most `harn-vm` integration tests compile into this single binary. Each
//! consolidated `tests/<name>.rs` file is now a submodule at
//! `tests/harn_vm/<name>.rs`, declared below. Collapsing 36 separate test
//! binaries into one cuts link time and shrinks the nextest archive. Three
//! tests remain separate because they rely on process isolation for global
//! allocator or inbox state. The binary name `harn_vm` is load-bearing (CI filters use
//! `package(harn-vm) and binary(harn_vm)`).
//!
//! `recursion_limit` is set here at the crate root because it is a
//! crate-level attribute: the former per-file `#![recursion_limit = "256"]`
//! declarations have no effect inside a module and are consolidated here.
#![recursion_limit = "256"]

// Shared helpers (still at `tests/support/mod.rs`, one level up), reached by
// the process-options and session-environment submodules via `crate::support`.
#[path = "../support/mod.rs"]
mod support;

mod agent_batch_controls;
mod agent_call_stage_attribution;
mod agent_fanout;
mod agent_loop_boundary_terminal;
mod agent_loop_final_wrapup;
mod agent_loop_output_schema;
mod agent_loop_steering_seams;
mod agent_mcp_mid_conversation;
mod agent_mcp_refused_tools;
mod agent_mcp_tool_ceiling;
mod agent_prompt_prefix_stability;
mod agent_sessions;
mod builtin_call_dispatch;
mod builtin_registry_alignment;
mod builtin_signature_text_drift;
mod cache_conformance_fixtures;
mod compaction_policy_primitive;
mod connector_testkit_public_api;
mod environment_read_admission;
mod external_agent_errors;
mod github_stdlib_connectors;
mod host_stdio_sink;
mod host_tool_batch_overlap;
mod injection_classifier_loader;
mod mcp_call_budget;
mod namespace_handover;
mod nested_confinement;
mod orchestration_cutover;
mod tool_handler_arity;
mod tool_input_schema_spelling;
// Formerly gated by a file-level `#![cfg(feature = "otel")]`; preserved as a
// module-level gate so these tests exist only under `--features otel`.
#[cfg(feature = "otel")]
mod otel_sink_export;
mod persona_policy_public_api;
mod pool_multithread;
mod process_options_cross_platform;
mod protected_process_grants;
mod redaction_fixtures;
mod run_view_fixtures;
mod runtime_introspection;
mod sandbox_hardened;
mod session_environment_inherited_path;
mod session_environment_leak;
mod skill_activation_evidence_conformance;
mod spawn_audit;
mod stdlib_event_registration;
mod stdlib_warm;
mod thread_local_audit;
mod tool_call_abandoned_mutation;
mod tool_call_cancellation;
mod tool_calling_bootcamp;
mod tool_ref;
mod training_example;
mod trajectory_tap;
mod worker_overlap;
mod workflow_replay_byte_compat;
