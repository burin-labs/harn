- Writing a whole file to a path that is itself a symbolic link now fails and
  names the real file, also with `--no-sandbox`. Before, the link was replaced by
  an ordinary file and the real one stayed unchanged. Scripts that write to such
  a link need the real path; `/dev/stdout` and the like still work.
- The code index no longer saves its snapshot through a linked folder.
