- The debugger stops inside `fn main(harness: Harness)` programs: at
  breakpoints, in the functions `main` calls, and at the start when the launch
  sets `stopOnEntry`.
- A stop shows the line that runs next, no longer the one before it, and a
  breakpoint's condition, hit count, and log message take effect there.
- A breakpoint on a line without code, in a file that does not compile, or on a
  function the program does not have is reported as unverified, with the reason.
- Breakpoints stop in imported files, also when the folder was opened through a
  link. A loop or a function written on one line stops in every round or call.
