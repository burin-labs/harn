- `session/truncate` takes `beforeMessageId`: the history is cut back to before
  that user message, answered or not. An unknown id is refused, and so is a
  request that arrives while a turn runs.
