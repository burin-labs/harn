- **A prompt can be saved to a chat that isn't open.** An embedding host calls
  `harn_vm::save_prompt_unopened` with the session, a message id, and the
  prompt's content blocks. The `session/prompt` with the same id continues the
  message, and saving it twice leaves one. The call returns the message's
  `historySourceEventId`.
