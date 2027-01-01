- Cleaning up Harn's state removes only files Harn wrote, and nothing through
  a linked folder. This covers old packages, staged edits, file snapshots,
  workspace checkpoints, run records, flight recordings, and the file-based
  model cache.
- `harn install` stops when `.harn` or a package folder in it is a link, and
  names the link.
- `harn install` removes from `.harn/packages` only links and unchanged copies
  that an older release installed. It leaves anything else there and says that
  Harn no longer uses the folder.
