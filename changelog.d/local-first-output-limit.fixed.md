- **A slow model on your own computer is no longer cut off while it reads a long prompt or writes a long answer.**
  Harn stopped every stream that sent no output for 120 seconds, even when the request had a longer limit, and
  ended every request without a limit of its own after 120 seconds. A model server on this computer now has until the
  request's limit to send its first output, and that limit is 30 minutes when nobody names one. Other providers keep
  the 120 seconds. `timeout_ms`, `HARN_LLM_TIMEOUT`, a catalog `stream_timeout` and `HARN_LLM_FIRST_TOKEN_TIMEOUT`
  still win.
