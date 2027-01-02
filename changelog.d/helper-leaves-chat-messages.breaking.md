- **Queued messages in `harn_vm::bridge` keep the session they were sent to.**
  `QueuedUserMessage` and `QueuedReminder` have a new field `session_id`, and
  `HostBridge::take_queued_transcript_injections` takes the sessions of the
  helper agent that asks as a fourth argument.

  Migration: set the field to `None` for a message to the chat, and pass `&[]`
  unless a helper agent asks.

  ```rust
  bridge.take_queued_transcript_injections(true, false, false).await;      // before
  bridge.take_queued_transcript_injections(true, false, false, &[]).await; // after
  ```
