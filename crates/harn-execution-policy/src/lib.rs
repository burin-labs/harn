//! Pure execution authority and tool semantics shared by native runtimes.

mod autonomy;
mod capability;
mod capability_lattice;
pub mod known_paths;
pub mod session_inputs;
mod stage;
pub mod tool_annotations;

pub use autonomy::AutonomyTier;
pub use capability::{
    default_read_deny_home_paths, install_owned_scratch_resolver, CapabilityPolicy, ClosedFolder,
    DeniedPattern, LoopbackEnforcement, OwnedScratchResolver, ProcessNetworkProxy,
    ProcessSandboxPolicy, ProcessSandboxPreset, SandboxProfile, ToolArgConstraint,
    UnixSocketEnforcement,
};
pub use capability_lattice::{operation_is_covered, policy_allows_capability};
pub use stage::{StageDecl, StageExit};
