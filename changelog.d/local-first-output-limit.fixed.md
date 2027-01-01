- **A slow model on your own computer is no longer cut off while it reads a long prompt.** Harn stopped every
  stream that sent no output for 120 seconds, even when the request had a longer limit. A model server on this
  computer now has until the whole-request limit. Other providers keep the 120 seconds, and
  `HARN_LLM_FIRST_TOKEN_TIMEOUT` still overrides both.
