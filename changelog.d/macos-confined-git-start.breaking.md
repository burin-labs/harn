- **Two `harn_vm::process_sandbox` functions take a third argument.**
  `std_command_for_with_env_state` and `tokio_command_for_with_env_state` need
  the `DEVELOPER_DIR` that the caller sets on the command afterwards, because
  it selects the Git that macOS starts.

  Migration: pass `None` if you set no `DEVELOPER_DIR`.

  ```rust
  std_command_for_with_env_state(program, &args)?;       // before
  std_command_for_with_env_state(program, &args, None)?; // after
  ```
