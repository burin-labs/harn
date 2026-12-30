- Replace `eventsource-stream`, which has no fix for RUSTSEC-2026-0733, with
  Harn's own event stream parser. A response that starts with a UTF-8 byte order
  mark no longer crashes the task reading it, and `sse_connect` keeps the last
  event ID across a reconnect until the server sends a new one.
- Move the Linux Secret Service keyring to zbus 6.10.0, which fixes
  RUSTSEC-2026-0740: one D-Bus message could exhaust memory or end the
  connection.
