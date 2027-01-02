- **A run over its token ceiling stops and names it.** A session's `llm_tokens`
  ceiling is now checked before every model call, as its cost ceiling already
  was, and the stop reports `llm_tokens`. Before, one more call was made, and
  the error could be mistaken for a full context window and end the run as a
  failed compaction.
- **A summary refused by a spent ceiling no longer fails the run.** The
  transcript stays as it was, and the run ends naming the ceiling.
