- **An empty `prompt` with a `messageId` now continues a saved message.**
  `session/prompt` with an empty `prompt` list and a `messageId` answers the
  unanswered message stored under that id, with the content it was saved with.
  It is an error when nothing unanswered has that id. Before, it started a turn
  without a new message.

  Migration: to start a turn without a new message, leave out the `messageId`.

  ```json
  {"sessionId": "s1", "messageId": "m1", "prompt": []}   // before
  {"sessionId": "s1", "prompt": []}                      // after
  ```
