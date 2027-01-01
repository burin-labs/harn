- `make setup` no longer fills a new worktree's build folder with Harn's own
  compiled code from another worktree. The shared seed is now cleaned by the
  pinned Cargo, as the build is, and a seed that still holds workspace packages
  is refused.
