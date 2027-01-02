- **Two structs of the Rust crates have new public fields.**
  `ProcessSandboxPolicy` in `harn-execution-policy` has `read_deny_patterns` and
  `closed_folders`, and `SandboxViolation` in `harn-vm` has `denied`. Stored
  policies load as before.

  Migration: take the remaining fields of a policy from its default, and give a
  violation its `denied` field.

  ```rust
  ProcessSandboxPolicy { read_deny_roots: roots, /* every other field */ }    // before
  ProcessSandboxPolicy { read_deny_roots: roots, ..Default::default() }       // after
  SandboxViolation { attempted, roots, access, read_only }                    // before
  SandboxViolation { attempted, roots, access, read_only, denied: None }      // after
  ```
