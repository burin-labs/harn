- Denied paths can't be changed either. A path in `read_deny_roots` now also
  refuses writes, deletes, and moves, for confined commands on macOS and for
  Harn's own file functions.
