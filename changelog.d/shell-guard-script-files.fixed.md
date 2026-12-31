- **The agent shell guard no longer refuses ordinary Git commands as stash
  writes because the same call runs a script file or writes to a variable
  path.** `cd repo; bash build.sh > "$OUT/log"; git status` is allowed. The
  guard now also refuses a heredoc that contains a stash write when the call
  runs it with a shell, which it missed before.
