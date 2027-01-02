- Saving metadata keeps entries another process saved. Writers of the same
  `entries.json` take turns with a lock file beside it, and a save fails after
  three seconds if the file never becomes free.
