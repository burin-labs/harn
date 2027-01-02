- **`harn_vm::process_sandbox::ProcessSandboxGrants` has a new field
  `tcp_loopback_withheld`.** It is `true` when the policy grants local
  connections and the host admits only the managed network proxy.

  Migration: set the field to `false` where you build the struct yourself, or
  end the literal with `..Default::default()`.
