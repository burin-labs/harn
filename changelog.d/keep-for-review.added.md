- A tool can call `harness.workspace.keep_for_review({path, written})` to tell
  its host that a file is about to change (`written: false`) or that the change
  is done (`written: true`), so the host can offer to take it back.
