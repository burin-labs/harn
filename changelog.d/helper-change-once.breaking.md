- **`HostBridge::send_worker_update` of the Rust crate `harn-vm` is removed.** It
  sent helper agent changes in an old form that no Harn client read.

  Migration: observe `AgentEvent::WorkerUpdate` through an event sink. Clients of
  `harn serve acp` read the fields under `update._meta.harn`.

  ```rust
  bridge.send_worker_update(id, name, status, metadata, audit);        // before
  agent_events::emit_event(&AgentEvent::WorkerUpdate { /* fields */ }); // after
  ```
