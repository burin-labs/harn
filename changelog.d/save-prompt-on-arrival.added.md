- **`session/prompt` can save a prompt when it arrives.** With
  `saveOnArrival: true` and a `messageId`, Harn writes the prompt to the
  session's history before it prepares the turn. The agent loop then continues
  that message instead of adding a second one.
