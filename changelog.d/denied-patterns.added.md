- `process_sandbox.read_deny_patterns` denies files by pattern and
  `process_sandbox.closed_folders` denies a folder except for named entries, for
  confined commands on macOS and for Harn's own file functions. Commands get
  their own record folder when a host closes the run's record places to them.
