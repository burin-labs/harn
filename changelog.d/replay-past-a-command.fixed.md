- **A recorded run now replays past a tool call that read a setting, a random id
  or the clock.** A replay serves such a call whole, but those reads were
  recorded on their own, and the replay stopped because it never made them.
  Recordings made before this change stop there as before and have to be made
  again.
- **A replay in a copy of the workspace no longer treats the workspace's files
  as outside it when a host names the project folder in an approval request.**
  Rules and remembered decisions that name a recorded path keep holding.
