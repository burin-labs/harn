- On macOS, `git` commands that Harn runs in its sandbox start the selected
  developer Git directly. Before, each one repeated Xcode's tool lookup, which
  often took more than a second. A Git that comes first on `PATH`, or is named
  by its path, still runs as is. Git hooks and aliases no longer inherit the
  `SDKROOT`, `CPATH`, `LIBRARY_PATH`, and `MANPATH` that Apple's `/usr/bin/git`
  sets; set them yourself if a hook needs them.
