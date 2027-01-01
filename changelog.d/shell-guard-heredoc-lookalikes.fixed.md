- **The agent shell guard no longer refuses a command as a stash write because
  a heredoc line begins with the heredoc's end word.** `EXIT=1` inside
  `<<'E'` used to end the heredoc for the guard, which then read the rest of the
  text as commands. Git commands after `cd "$REPO"`, or beside
  `git diff --name-only | xargs wc -l`, are allowed too. When the guard cannot
  read a command that names neither a stash nor an alias, it says so instead of
  reporting a stash. It also starts Git less often, so a decision is faster.
