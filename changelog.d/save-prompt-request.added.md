- **`session/save_prompt` saves a prompt without starting its turn.** A client
  that has to prepare something first can store the message under its
  `messageId` at once. The `session/prompt` with the same id continues it.
