#!/usr/bin/env bash
# Shared Codex and Claude PreToolUse adapter for agent_shell_guard.harn.
#
# The policy lives in the Harn script; this only resolves an interpreter and
# forwards stdin. If no harn binary is available (fresh clone, mid-rebuild) the
# hook stays silent rather than blocking every Bash call.
set -uo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"

# The policy reads its payload from a file, not an inherited pipe. The deadline
# below may run it as an asynchronous command, and a non-interactive shell
# reassigns an async command's stdin to /dev/null — which would hand the guard an
# empty payload and silently turn every decision into a pass.
payload_file="$(mktemp "${TMPDIR:-/tmp}/agent-shell-guard.XXXXXX")"
decision_file="$(mktemp "${TMPDIR:-/tmp}/agent-shell-guard-decision.XXXXXX")"
deadline_marker="${decision_file}.deadline"
fault_file="${decision_file}.fault"
# Only the adapter owns these files. A watchdog exiting between policy
# completion and the parent's read must never unlink the decision.
adapter_pid=$$
cleanup_adapter_files() {
  local self="${BASHPID:-$(exec sh -c 'echo "$PPID"')}"
  [[ "$self" == "$adapter_pid" ]] || return 0
  rm -f "$payload_file" "$decision_file" "$deadline_marker" "$fault_file"
}
trap cleanup_adapter_files EXIT
cat >"$payload_file"

# Never build from a hook. Prefer an explicit binary, then a repository wrapper
# that promises not to build, then an existing local or installed binary.
# A cargo `debug` artifact is the wrong interpreter for a hook that runs before
# every shell call. It starts slower than a release build of the same revision,
# and it is the exact file cargo rewrites mid-build, so a resolver that reaches
# for it first makes hook latency track whatever the developer is compiling.
# Nothing requires it: the policy is a `.harn` script read from disk, so policy
# edits take effect under any interpreter, and a developer changing a builtin
# the policy depends on still has the explicit `HARN_BIN` override above.
is_debug_build() {
  case "$1" in
    */debug/harn|*/debug/harn.exe) return 0 ;;
    *) return 1 ;;
  esac
}

resolve_harn() {
  if [[ -n "${HARN_BIN:-}" && -x "${HARN_BIN}" ]]; then
    # Explicit overrides may name an older Harn without standalone execution.
    # Keep their project-aware invocation for compatibility.
    printf 'project\t%s\n' "$HARN_BIN"
    return
  fi
  local repo_root candidate debug_fallback="" hook_harn marker capability="" marker_extra="" has_marker_extra=0 capability_terminated=0
  repo_root="$(cd "$script_dir/.." && pwd -P)"
  hook_harn="${AGENT_SHELL_GUARD_HARN_BIN:-${XDG_CACHE_HOME:-${HOME:-}/.cache}/harn/hook-bin/harn}"
  marker="${hook_harn}.standalone-v1"
  if [[ -x "$hook_harn" && -f "$marker" ]]; then
    {
      if IFS= read -r capability; then
        capability_terminated=1
      fi
      if IFS= read -r marker_extra || [[ -n "$marker_extra" ]]; then
        has_marker_extra=1
      fi
    } <"$marker"
    if [[ ( "$capability" == "harn-run-standalone-v1" \
          || ( "$capability" == $'harn-run-standalone-v1\r' \
            && "$capability_terminated" -eq 1 ) ) \
        && "$has_marker_extra" -eq 0 ]]; then
      printf 'standalone\t%s\n' "$hook_harn"
      return
    fi
  fi
  if [[ -x "$repo_root/scripts/harnw" ]]; then
    printf 'project\t%s\n' "$repo_root/scripts/harnw"
    return
  fi
  if [[ -x "$repo_root/scripts/harn_bin.sh" ]]; then
    candidate="$(HARN_BIN_NO_BUILD=1 "$repo_root/scripts/harn_bin.sh" --no-build --print 2>/dev/null || true)"
    if [[ -n "$candidate" && -x "$candidate" ]]; then
      if is_debug_build "$candidate"; then
        debug_fallback="$candidate"
      else
        printf 'project\t%s\n' "$candidate"
        return
      fi
    fi
  fi
  if [[ -x "$repo_root/target/release/harn" ]]; then
    printf 'project\t%s\n' "$repo_root/target/release/harn"
    return
  fi
  candidate="$(command -v harn 2>/dev/null || true)"
  if [[ -n "$candidate" ]]; then
    if is_debug_build "$candidate"; then
      [[ -n "$debug_fallback" ]] || debug_fallback="$candidate"
    else
      printf 'project\t%s\n' "$candidate"
      return
    fi
  fi
  # No release-grade interpreter anywhere. A debug build still beats no guard.
  [[ -n "$debug_fallback" ]] && printf 'project\t%s\n' "$debug_fallback" && return
  [[ -x "$repo_root/target/debug/harn" ]] \
    && printf 'project\t%s\n' "$repo_root/target/debug/harn" \
    && return
  return 0
}

resolved_harn="$(resolve_harn)"
IFS=$'\t' read -r harn_mode harn_runner <<<"$resolved_harn"
# No interpreter means no policy, and the command is allowed so the very setup
# that installs the interpreter stays runnable. Say so on stderr: an allow
# nobody can see is the same silence this adapter was fixed to stop emitting,
# and an operator whose guard is off should learn it from the guard rather than
# from whatever it failed to stop.
if [[ -z "$harn_runner" || ! -x "$harn_runner" ]]; then
  printf '%s\n' "agent shell guard is OFF: no usable policy interpreter at ${harn_runner:-<none found>}; every command is allowed until one is installed" >&2
  exit 0
fi

# The policy uses core data functions, stdin/stdout, and Harn's deterministic
# command and syntax parsers. Those are the only non-core builtins allowed here; the
# model kill switch blocks real provider calls. Standalone mode makes the
# policy independent of ambient project handlers, packages, skills, and cache
# authority; the parser remains an explicit host grant.
guard_command=(
  env HARN_LLM_CALLS_DISABLED=1
  "$harn_runner" run
)
[[ "$harn_mode" == "standalone" ]] && guard_command+=(--standalone)
# Standalone rules need explicit grants for case folding and assignment-name
# iteration as well as the command parser.
guard_command+=("--allow=bytes_from_string,command_risk_scan,hostlib_ast_search,lowercase,range")

# The policy's git child processes run inside the interpreter's sandbox, which by
# default reads only the interpreter's own working directory tree. A
# `git -C <repo>` aimed above or beside that directory then cannot read its own
# working directory and exits 128, so the verdict used to depend on where the
# caller stood. Grant read access to the repository of the caller's directory
# and of every absolute path the command names. The grant is read-only and covers
# what git must open to read alias configuration. An explicit HARN_BIN override
# may name an older Harn without the flag and keeps its pinned argument list.
guard_repository_root_of() {
  local directory="$1" depth=0
  [[ -d "$directory" ]] || return 1
  directory="$(cd "$directory" 2>/dev/null && pwd -P)" || return 1
  while ((depth < 12)); do
    if [[ -e "$directory/.git" ]]; then
      printf '%s\n' "$directory"
      return 0
    fi
    [[ "$directory" == "/" ]] && return 1
    directory="${directory%/*}"
    directory="${directory:-/}"
    ((depth += 1))
  done
  return 1
}
# A linked worktree keeps its git directory, and the common directory it shares,
# outside its own tree; git reads both when it reads configuration.
guard_git_directories_of() {
  local root="$1" gitdir="" common=""
  [[ -f "$root/.git" ]] || return 0
  IFS= read -r gitdir <"$root/.git" || true
  gitdir="${gitdir#gitdir: }"
  # A relative pointer is relative to the worktree, not to the caller.
  [[ "$gitdir" == /* ]] || gitdir="$root/$gitdir"
  [[ -d "$gitdir" ]] || return 0
  gitdir="$(cd "$gitdir" && pwd -P)"
  printf '%s\n' "$gitdir"
  if [[ -f "$gitdir/commondir" ]]; then
    IFS= read -r common <"$gitdir/commondir" || true
    # A relative commondir is relative to the git directory that names it.
    [[ "$common" == /* ]] || common="$gitdir/$common"
    [[ -n "$common" && -d "$common" ]] && (cd "$common" && pwd -P)
  fi
  return 0
}
# Absolute paths a command names, spaces kept. The payload is cut at every
# character that cannot occur in an unquoted path or that quotes one, which leaves
# each quoted or bare run as one segment; a path with spaces is then the longest
# run of words from a leading `/` that names an existing directory. Quoting is
# thereby honoured without a second shell grammar, which only the policy owns.
guard_absolute_paths_in() {
  local segment candidate index count j
  local -a words
  while IFS= read -r segment; do
    [[ "$segment" == *"/"* ]] || continue
    read -r -a words <<<"$segment"
    count=${#words[@]}
    for ((index = 0; index < count; index++)); do
      [[ "${words[index]}" == /* ]] || continue
      candidate=""
      for ((j = index; j < count && j < index + 12; j++)); do
        candidate="${candidate:+$candidate }${words[j]}"
        printf '%s\n' "$candidate"
      done
    done
  done < <(sed 's/\\\\ / /g' "$1" | tr -c '[:alnum:]/._@+~ -' '\n')
}
# Only git's own children read a repository, so a payload without the word needs no
# grant. A command that hides the word is refused when git cannot read, never allowed.
guard_names_git=0
LC_ALL=C grep -q git "$payload_file" && guard_names_git=1
if [[ "$guard_names_git" == 1 ]] \
  && [[ "$harn_mode" == "standalone" || "$harn_runner" != "${HARN_BIN:-}" ]]; then
  guard_read_roots="$(guard_repository_root_of "$PWD" || pwd -P)"
  while IFS= read -r guard_token; do
    guard_candidate="$(guard_repository_root_of "$guard_token" || true)"
    [[ -n "$guard_candidate" ]] && guard_read_roots+=$'\n'"$guard_candidate"
  done < <(guard_absolute_paths_in "$payload_file" | sort -u)
  while IFS= read -r guard_root; do
    [[ -n "$guard_root" ]] && guard_read_roots+=$'\n'"$(guard_git_directories_of "$guard_root")"
  done < <(printf '%s\n' "$guard_read_roots" | sort -u)
  while IFS= read -r guard_root; do
    [[ -n "$guard_root" ]] && guard_command+=(--sandbox-read-root "$guard_root")
  done < <(printf '%s\n' "$guard_read_roots" | sort -u)
fi
guard_command+=("$script_dir/agent_shell_guard.harn")

guard_repo_root="$(cd "$script_dir/.." && pwd -P)"

# The Make targets this repository declares. A build tool that is not universal
# (`swift`, unlike `cargo`) may only be redirected to a target that exists, and
# the guard cannot read the filesystem to find out. Read the phony and rule
# declarations of the root Makefile: a name at the start of a line followed by
# `:`, excluding `:=` assignments and the dot-prefixed directives.
guard_make_targets=""
if [[ -f "$guard_repo_root/Makefile" ]]; then
  guard_make_targets="$(
    sed -n 's/^\([A-Za-z0-9][A-Za-z0-9._+-]*\)[[:space:]]*:[^=].*$/\1/p;s/^\([A-Za-z0-9][A-Za-z0-9._+-]*\)[[:space:]]*:$/\1/p' \
      "$guard_repo_root/Makefile" 2>/dev/null | sort -u | tr '\n' ' '
  )"
fi
export HARN_EXT_SHELL_GUARD_MAKE_TARGETS="$guard_make_targets"
export HARN_EXT_SHELL_GUARD_MAKE_TARGETS_CHECKED=1

# The commands built into the `git` of the hook's own PATH. Asked here because the
# first process the interpreter starts under its sandbox costs far more than git
# does. Always set, so an inherited value never reaches the policy; when empty, the
# policy applies its own rule for a trusted git. Like that rule, this runs no git
# while PATH has an empty or relative entry, which could name the command's own.
guard_git_builtins=""
if [[ "$guard_names_git" == 1 && ":$PATH:" != *::* && ! ":$PATH" =~ :[^/] ]]; then
  guard_git_builtins="$(git --list-cmds=builtins 2>/dev/null)" || guard_git_builtins=""
fi
export HARN_EXT_SHELL_GUARD_GIT_BUILTINS="$guard_git_builtins"

# A PreToolUse hook holds the agent's shell call open for as long as it runs, so
# the harness timeout is the wrong backstop: by the time it fires the agent has
# already paid the entire budget and still has no verdict. Bound the policy
# here, well inside the hook budget. A timeout is an unknown policy decision,
# so deny the command; a crashed or unavailable interpreter remains fail-open
# to keep a broken local installation recoverable.
deadline_seconds="${AGENT_SHELL_GUARD_DEADLINE_SECONDS:-5}"
kill_grace_seconds="${AGENT_SHELL_GUARD_KILL_GRACE_SECONDS:-1}"

run_with_deadline() {
  # Use one bash 3.2-compatible watchdog on every platform. GNU `timeout`
  # stops monitoring after the direct child accepts TERM, so a descendant that
  # ignores TERM can retain the hook pipes and escape `--kill-after`.
  local policy_pid watchdog_pid status=0
  # Job control gives the policy its own process group even on stock macOS,
  # where `setsid` is unavailable. The watchdog can then reach descendants
  # after the interpreter exits or reparents them.
  set -m
  "$@" <"$payload_file" &
  policy_pid=$!
  (
    trap - EXIT
    sleep "$deadline_seconds"
    : >"$deadline_marker"
    kill -TERM -- "-$policy_pid" 2>/dev/null || true
    sleep "$kill_grace_seconds"
    kill -KILL -- "-$policy_pid" 2>/dev/null || true
  ) &
  watchdog_pid=$!
  set +m
  wait "$policy_pid" || status=$?
  if [[ -f "$deadline_marker" ]]; then
    # TERM can end the interpreter while a TERM-ignoring descendant still owns
    # the hook pipes. Let the watchdog finish its KILL phase before returning.
    wait "$watchdog_pid" 2>/dev/null || true
    status=124
  else
    kill -TERM -- "-$watchdog_pid" 2>/dev/null || true
    wait "$watchdog_pid" 2>/dev/null || true
  fi
  rm -f "$deadline_marker"
  return "$status"
}

guard_status=0
if [[ "${AGENT_SHELL_GUARD_DEBUG:-0}" == "1" ]]; then
  run_with_deadline "${guard_command[@]}" >"$decision_file" 2> >(tee "$fault_file" >&2) \
    || guard_status=$?
else
  run_with_deadline "${guard_command[@]}" >"$decision_file" 2>"$fault_file" \
    || guard_status=$?
fi

# What the policy said as it failed, flattened to one JSON-safe line. The
# reason is the difference between "the guard is off" and "the guard faulted
# and here is why", and the second is the only one an operator can act on.
# Keep the head, not the tail: an interpreter prints the thrown message first
# and the source excerpt after it, so trimming from the end preserves the
# reason and drops the listing.
guard_fault_reason() {
  local text=""
  [[ -s "$fault_file" ]] || return 0
  text="$(tr -d '\000-\010\013\014\016-\037' <"$fault_file" | tr '\n\r\t' '   ' \
    | sed 's/[\\"]/ /g' | tr -s ' ' | head -c 400)"
  printf '%s' "$text"
}

# 124 is the conventional deadline status; 137 and 143 are SIGKILL and SIGTERM.
# All mean the same thing here: the deny-class policy did not produce a
# trustworthy verdict, so the adapter fails closed. 127 is the shell's
# command-not-found status, which a project wrapper such as `harnw` also uses
# when it resolves no runtime: the missing-interpreter case above, found one
# level down, so it fails open the same audible way.
if [[ "$guard_status" == "0" ]]; then
  cat "$decision_file"
elif [[ "$guard_status" == "127" ]]; then
  printf '%s\n' "agent shell guard is OFF: ${harn_runner} found no policy runtime; every command is allowed until one is installed" >&2
elif [[ "$guard_status" == "124" || "$guard_status" == "137" || "$guard_status" == "143" ]]; then
  printf '%s\n' '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Repository command policy timed out before producing a verdict; retry when host load subsides."}}'
  if [[ "${AGENT_SHELL_GUARD_DEBUG:-0}" == "1" ]]; then
    echo "agent-shell-guard: policy exceeded ${deadline_seconds}s; failing closed" >&2
  fi
else
  # The policy ran and faulted. Every other status used to fall through to an
  # empty verdict, which the host reads as an allow, so one throw anywhere in
  # the evaluation switched every rule off at once and said nothing. The
  # in-process suite cannot catch that: it calls the evaluator directly and
  # never runs under this host's builtin restrictions, so a rule reaching for
  # a denied builtin threw on every command with the whole suite green.
  #
  # An interpreter that is missing or not executable is a different case and
  # is still allowed, deliberately, so a fresh clone or a mid-rebuild tree
  # stays usable. That one is settled above, before the policy runs or as
  # status 127 from a runner wrapper, so reaching here means the interpreter
  # existed and the evaluation failed.
  printf '%s%s%s\n' \
    '{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"deny","permissionDecisionReason":"Repository command policy faulted before producing a verdict, so no rule was applied: ' \
    "$(guard_fault_reason)" \
    '"}}'
  if [[ "${AGENT_SHELL_GUARD_DEBUG:-0}" == "1" ]]; then
    echo "agent-shell-guard: policy exited ${guard_status}; failing closed" >&2
  fi
fi
exit 0
