- **Clients can ask which prompt is unanswered, and remove it by its id.**
  `session/load` and `session/resume` return `unansweredMessageId`, and
  `session/truncate` accepts `messageId` in place of `keepFirst`.
