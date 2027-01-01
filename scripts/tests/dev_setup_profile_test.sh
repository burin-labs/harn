#!/usr/bin/env bash
set -euo pipefail

# This suite owns fake toolchains, not shared rust-heavy scheduling.
export HARN_CARGO_LEASE_MODE=off

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
# The collector only touches private fixture targets here; the reader suite
# separately exercises the real all-process handle census.
export HARN_TARGET_GC_HANDLE_PROBE="$repo_root/scripts/tests/fixtures/target-gc-handle-probe.sh"
tmp_root=$(mktemp -d)
ambient_bin="$tmp_root/ambient-bin"
ambient_cargo_record="$tmp_root/ambient-cargo.txt"
ambient_rustc_record="$tmp_root/ambient-rustc.txt"
export DEV_SETUP_TEST_OWNER_RECORD="$tmp_root/target-owners.txt"
fixture_system_path="$ambient_bin:/usr/bin:/bin"
mkdir -p "$ambient_bin"
cat > "$ambient_bin/cargo" <<SH
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "\$*" >> "$ambient_cargo_record"
printf 'cargo 99.0.0 (hostile ambient fixture)\n'
SH
cat > "$ambient_bin/rustc" <<SH
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "\$*" >> "$ambient_rustc_record"
printf 'rustc 99.0.0 (hostile ambient fixture)\n'
SH
chmod +x "$ambient_bin/cargo" "$ambient_bin/rustc"
cleanup() {
  local status=$?
  if [[ "$status" -ne 0 ]]; then
    local output
    for output in "$tmp_root"/*output.txt; do
      [[ -f "$output" ]] || continue
      printf '\n--- %s ---\n' "$(basename "$output")" >&2
      cat "$output" >&2
    done
  fi
  rm -rf "$tmp_root"
  exit "$status"
}
trap cleanup EXIT

# Every case below decides for itself whether a per-worktree target dir is
# configured, so neither worktree-path variable may reach a fixture from the
# ambient environment. Both are unset in CI and exported in exactly the
# developer and agent shells this suite exists to protect, which is how a case
# that assumes "no per-worktree target dir" can pass in CI and fail locally.
# Cases that want one set it explicitly.
export HARN_DEV_TARGET_WORKTREE_PATH=
export CODEX_WORKTREE_PATH=
# The front-end default, whatever the developer running the test opted into.
export HARN_RUSTC_FRONTEND_THREADS=8

make_fixture_repo() {
  local name="$1"
  local repo="$tmp_root/$name"

  mkdir -p "$repo/scripts/lib" "$repo/bin" "$repo/.github/workflows"
  printf '          ACTIONLINT_VERSION: "99.1.2"\n' > "$repo/.github/workflows/ci.yml"
  cp "$repo_root/scripts/dev_setup.sh" "$repo/scripts/dev_setup.sh"
  cp "$repo_root/scripts/sccache_rustc_wrapper.rs" "$repo/scripts/sccache_rustc_wrapper.rs"
  cp "$repo_root/scripts/cargo_target_seed.sh" "$repo/scripts/cargo_target_seed.sh"
  cp "$repo_root/scripts/lib/file_time.sh" "$repo/scripts/lib/file_time.sh"
  cp "$repo_root/scripts/lib/cargo_env.sh" "$repo/scripts/lib/cargo_env.sh"
  cp "$repo_root/scripts/lib/rustc_frontend.sh" "$repo/scripts/lib/rustc_frontend.sh"
  cp "$repo_root/scripts/rustc_frontend_wrapper.sh" "$repo/scripts/rustc_frontend_wrapper.sh"
  chmod +x "$repo/scripts/dev_setup.sh" "$repo/scripts/cargo_target_seed.sh"
  printf '[package]\nname = "setup-fixture"\nversion = "0.1.0"\n' > "$repo/Cargo.toml"
  printf 'version = 4\n\n[[package]]\nname = "setup-fixture"\nversion = "0.1.0"\n' > "$repo/Cargo.lock"
  cat > "$repo/scripts/sign_local_macos.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "${DEV_SETUP_TEST_SIGNER_RECORD:-/dev/null}"
if [[ "${1:-}" == "--verify" && "${DEV_SETUP_TEST_VERIFY_FAIL:-0}" == 1 ]]; then
  exit 42
fi
SH
  printf '#!/usr/bin/env bash\nset -euo pipefail\nexec cargo "$@"\n' \
    > "$repo/scripts/cargo_with_worktree_build_dir.sh"
  cat > "$repo/scripts/harn_bin.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf 'HARN_BIN=%s HARN_BIN_NO_BUILD=%s args=%s\n' \
  "${HARN_BIN-__unset__}" "${HARN_BIN_NO_BUILD-__unset__}" "$*" \
  >> "${DEV_SETUP_TEST_RESOLVER_RECORD:-/dev/null}"
if [[ "${1:-}" == "--record-receipt" ]]; then
  exit 0
fi
target_dir=$(sed -n 's/^[[:space:]]*target-dir = "\([^"]*\)".*/\1/p' .cargo/config.toml)
if [[ "${1:-}" == "--print" ]]; then
  printf '%s\n' "${HARN_BIN_CARGO_TIMEOUT_SECONDS-__unset__}" \
    >> "${DEV_SETUP_TEST_TIMEOUT_RECORD:-/dev/null}"
  mkdir -p "$target_dir/debug"
  printf '#!/usr/bin/env bash\n' > "$target_dir/debug/harn"
  chmod +x "$target_dir/debug/harn"
fi
printf '%s/debug/harn\n' "$target_dir"
SH
  {
    printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
    printf '%s\n' 'if [[ "${1:-}" == --record-owner ]]; then printf "%s\t%s\n" "$2" "$3" >> "$DEV_SETUP_TEST_OWNER_RECORD"; exit 0; fi'
    printf '%s\n' 'printf "%s\\n" "$PWD" >> "$DEV_SETUP_TEST_PRUNE_RECORD"'
  } > "$repo/scripts/prune_stale_targets.sh"
  chmod +x "$repo/scripts/sign_local_macos.sh" \
    "$repo/scripts/prune_stale_targets.sh" "$repo/scripts/cargo_with_worktree_build_dir.sh" \
    "$repo/scripts/harn_bin.sh"
  {
    printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
    printf '%s\n' 'if [[ "${1:-}" == "-V" || "${1:-}" == "--version" ]]; then'
    printf '%s\n' '  printf "cargo:%s\n" "$*" >> "${DEV_SETUP_TEST_CARGO_QUERY_RECORD:-/dev/null}"'
    printf '%s\n' '  printf "cargo 1.90.0 (fixture)\n"'
    printf '%s\n' '  exit 0'
    printf '%s\n' 'fi'
    printf '%s\n' 'printf "%s\\n" "$*" >> "$DEV_SETUP_TEST_CARGO_RECORD"'
    printf '%s\n' 'if [[ "${1:-}" == build ]]; then'
    printf '%s\n' '  target_dir=$(sed -n '\''s/^[[:space:]]*target-dir = "\([^\"]*\)".*/\1/p'\'' .cargo/config.toml)'
    printf '%s\n' '  mkdir -p "$target_dir/debug"'
    printf '%s\n' '  printf '\''#!/usr/bin/env bash\n'\'' > "$target_dir/debug/harn"'
    printf '%s\n' '  chmod +x "$target_dir/debug/harn"'
    printf '%s\n' 'fi'
  } > "$repo/bin/cargo"
  cat > "$repo/bin/rustc" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [[ "${1:-}" == "-vV" ]]; then
  printf 'rustc:%s\n' "$*" >> "${DEV_SETUP_TEST_RUSTC_QUERY_RECORD:-/dev/null}"
  printf 'rustc 1.90.0 (fixture)\nhost: fixture-target\n'
  exit 0
fi
if [[ "$*" == *sccache_rustc_wrapper.rs* ]]; then
  output=""
  while [[ "$#" -gt 0 ]]; do
    if [[ "$1" == "-o" ]]; then
      output="$2"
      break
    fi
    shift
  done
  [[ -n "$output" ]] || exit 65
  printf '#!/usr/bin/env bash\nexit 0\n' > "$output"
  chmod +x "$output"
  exit 0
fi
echo "unexpected fixture rustc invocation: $*" >&2
exit 64
SH
  printf '#!/usr/bin/env bash\nset -euo pipefail\nexit 0\n' > "$repo/bin/git"
  cat > "$repo/bin/go" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >> "${DEV_SETUP_TEST_GO_RECORD:-/dev/null}"
SH
  chmod +x "$repo/bin/cargo" "$repo/bin/rustc" "$repo/bin/git" "$repo/bin/go"
  printf '%s\n' "$repo"
}

add_available_cargo_tools() {
  local repo="$1"

  for tool in cargo-nextest sccache; do
    printf '#!/usr/bin/env bash\nset -euo pipefail\nexit 0\n' > "$repo/bin/$tool"
    chmod +x "$repo/bin/$tool"
  done
}

cargo_record_contains_build() {
  grep -Eq '^build([[:space:]]|$)' "$1"
}

assert_no_cargo_build() {
  if cargo_record_contains_build "$1"; then
    echo "Cargo build escaped the canonical resolver" >&2
    return 1
  fi
}

run_setup() {
  local repo="$1"
  local profile="$2"
  local output="$3"
  local cargo_record="$4"

  mkdir -p "$tmp_root/tmp-$profile"
  HARN_DEV_SETUP_STORAGE_ROOT='' \
  HARN_DEV_TARGET_DIR='' \
  HARN_DEV_BUILD_DIR='' \
  PATH="$repo/bin:$fixture_system_path" \
    HOME="$tmp_root/home-$profile" \
    XDG_CACHE_HOME="$tmp_root/cache-$profile" \
    TMPDIR="$tmp_root/tmp-$profile" \
    HARN_DEV_SETUP_PROFILE="$profile" \
    HARN_DEV_SETUP_FORCE=1 \
    HARN_BIN_CARGO_TIMEOUT_SECONDS="${SETUP_TEST_CARGO_TIMEOUT_SECONDS:-}" \
    HARN_CARGO_TARGET_SEED_KEY='' \
    HARN_CARGO_TARGET_SEED_TEST_COPY=1 \
    HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-$profile" \
    HARN_DEV_TARGET_WORKTREE_PATH="${SETUP_TEST_WORKTREE_PATH:-$repo}" \
    DEV_SETUP_TEST_CARGO_RECORD="$cargo_record" \
    DEV_SETUP_TEST_RESOLVER_RECORD="$tmp_root/resolver-$profile.txt" \
    DEV_SETUP_TEST_TIMEOUT_RECORD="$tmp_root/timeout-$profile.txt" \
    DEV_SETUP_TEST_PRUNE_RECORD="$tmp_root/prune-$profile.txt" \
    DEV_SETUP_TEST_SIGNER_RECORD="$tmp_root/signer-$profile.txt" \
    "$repo/scripts/dev_setup.sh" > "$output" 2>&1
}

rust_repo=$(make_fixture_repo rust)
add_available_cargo_tools "$rust_repo"
seed_effect_record="$tmp_root/seed-effect-cargo.txt"
seed_cargo_query_record="$tmp_root/seed-query-cargo.txt"
seed_rustc_query_record="$tmp_root/seed-query-rustc.txt"
seed_key_without_ambient="$(
  cd "$rust_repo"
  HARN_CARGO_TARGET_SEED_KEY='' \
    DEV_SETUP_TEST_CARGO_RECORD="$seed_effect_record" \
    DEV_SETUP_TEST_CARGO_QUERY_RECORD="$seed_cargo_query_record" \
    DEV_SETUP_TEST_RUSTC_QUERY_RECORD="$seed_rustc_query_record" \
    PATH="$rust_repo/bin:/usr/bin:/bin" \
    ./scripts/cargo_target_seed.sh key
)"
seed_key_with_ambient="$(
  cd "$rust_repo"
  HARN_CARGO_TARGET_SEED_KEY='' \
    DEV_SETUP_TEST_CARGO_RECORD="$seed_effect_record" \
    DEV_SETUP_TEST_CARGO_QUERY_RECORD="$seed_cargo_query_record" \
    DEV_SETUP_TEST_RUSTC_QUERY_RECORD="$seed_rustc_query_record" \
    PATH="$rust_repo/bin:$fixture_system_path" \
    ./scripts/cargo_target_seed.sh key
)"
if [[ "$(grep -Fxc 'cargo:-V' "$seed_cargo_query_record")" -ne 2 \
  || "$(grep -Fxc 'rustc:-vV' "$seed_rustc_query_record")" -ne 2 \
  || "$seed_key_without_ambient" != "$seed_key_with_ambient" \
  || -s "$seed_effect_record" \
  || -e "$ambient_cargo_record" \
  || -e "$ambient_rustc_record" ]]; then
  echo "fixture toolchain identity did not use exactly the fixture tools" >&2
  exit 1
fi
rm -f "$seed_effect_record"
rust_cargo="$tmp_root/rust-cargo.txt"
run_setup "$rust_repo" rust "$tmp_root/rust-output.txt" "$rust_cargo"

build_effect_record="$tmp_root/build-effect-cargo.txt"
(
  cd "$rust_repo"
  DEV_SETUP_TEST_CARGO_RECORD="$build_effect_record" \
    PATH="$rust_repo/bin:$fixture_system_path" cargo build
)
if assert_no_cargo_build "$build_effect_record" 2>/dev/null; then
  echo "direct Cargo build rejection negative control did not fire" >&2
  exit 1
fi
if ! cargo_record_contains_build "$build_effect_record"; then
  echo "fixture Cargo did not preserve a real build as an observable effect" >&2
  exit 1
fi

if ! assert_no_cargo_build "$rust_cargo"; then
  cat "$rust_cargo" >&2
  exit 1
fi
if [[ "$(grep -Fxc 'HARN_BIN= HARN_BIN_NO_BUILD=0 args=--print' \
      "$tmp_root/resolver-rust.txt")" -ne 1 ]]; then
  echo "rust setup did not clear inherited resolver policy before recording freshness" >&2
  cat "$tmp_root/resolver-rust.txt" >&2
  exit 1
fi
if ! grep -Fxq 'HARN_BIN= HARN_BIN_NO_BUILD=0 args=--record-receipt' \
  "$tmp_root/resolver-rust.txt"; then
  echo "rust setup did not refresh the receipt after local signing" >&2
  cat "$tmp_root/resolver-rust.txt" >&2
  exit 1
fi
rust_target_dir="$tmp_root/cache-rust/harn/dev-setup/harn-target/$(basename "$tmp_root")-rust"
rust_harn_bin="$rust_target_dir/debug/harn"
if [[ ! -x "$rust_harn_bin" ]]; then
  echo "rust setup did not leave an executable production Harn binary" >&2
  exit 1
fi
if ! grep -Fxq "$rust_harn_bin" "$tmp_root/signer-rust.txt" \
  || ! grep -Fxq -- "--verify $rust_harn_bin" "$tmp_root/signer-rust.txt"; then
  echo "rust setup did not sign and finally verify the resolved executable" >&2
  exit 1
fi
publication_resolver_record="$tmp_root/resolver-rust-publication.txt"
publication_harn_bin="$(
  cd "$rust_repo"
  HARN_BIN='' HARN_BIN_NO_BUILD=1 \
    DEV_SETUP_TEST_RESOLVER_RECORD="$publication_resolver_record" \
    ./scripts/harn_bin.sh --print
)"
if [[ "$publication_harn_bin" != "$rust_harn_bin" ]]; then
  echo "publication-shaped no-build resolution did not reuse setup's exact binary" >&2
  exit 1
fi
if ! grep -Fxq 'HARN_BIN= HARN_BIN_NO_BUILD=1 args=--print' "$publication_resolver_record"; then
  echo "publication-shaped proof did not keep no-build resolution explicit" >&2
  exit 1
fi
rust_seed_dir="$tmp_root/cache-rust/harn/dev-setup/cargo-target-seed/$seed_key_without_ambient"
if [[ ! -f "$rust_seed_dir/.harn-cargo-target-seed" \
  || ! -x "$rust_seed_dir/debug/harn" ]]; then
  echo "rust setup did not publish its completed canonical target as a reusable seed" >&2
  exit 1
fi
if grep -Fq 'install ' "$rust_cargo"; then
  echo "rust setup installed an optional tool" >&2
  exit 1
fi
if [[ -e "$rust_repo/node_modules" || -e "$rust_repo/crates/harn-cli/portal/node_modules" ]]; then
  echo "rust setup installed frontend dependencies" >&2
  exit 1
fi

if [[ "$(cat "$tmp_root/timeout-rust.txt")" != "3600" ]]; then
  echo "cold setup did not give the canonical build its one-hour budget" >&2
  exit 1
fi
SETUP_TEST_CARGO_TIMEOUT_SECONDS=42 \
  run_setup "$rust_repo" rust "$tmp_root/rust-explicit-budget-output.txt" "$rust_cargo"
if [[ "$(tail -n 1 "$tmp_root/timeout-rust.txt")" != "42" ]]; then
  echo "setup replaced an explicit canonical build budget" >&2
  exit 1
fi

# A successful stat invocation is not necessarily a timestamp: GNU stat accepts
# BSD's `-f` as a different operation and prints a filesystem report. Exercise
# that ambiguous-success shape on every platform so setup validates output
# before using it in arithmetic.
{
  printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
  printf '%s\n' 'if [[ "${1:-}" == "-c" ]]; then'
  printf '%s\n' '  printf '\''File: ambiguous stat output\n'\'''
  printf '%s\n' '  exit 0'
  printf '%s\n' 'fi'
  printf '%s\n' 'printf '\''1\n'\'''
} > "$rust_repo/bin/stat"
chmod +x "$rust_repo/bin/stat"

# A valid stamp is useful only while its concrete production artifact remains
# executable. Re-running setup should be free when it is present and should
# rebuild when the binary was removed or replaced by a non-executable file.
cached_cargo="$tmp_root/rust-cached-cargo.txt"
PATH="$rust_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-rust" \
  XDG_CACHE_HOME="$tmp_root/cache-rust" \
  TMPDIR="$tmp_root/tmp-rust" \
  HARN_DEV_SETUP_PROFILE=rust \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-rust" \
  HARN_DEV_TARGET_WORKTREE_PATH="$rust_repo" \
  DEV_SETUP_TEST_CARGO_RECORD="$cached_cargo" \
  DEV_SETUP_TEST_PRUNE_RECORD="$tmp_root/prune-rust.txt" \
  "$rust_repo/scripts/dev_setup.sh" > "$tmp_root/rust-cached-output.txt" 2>&1
if [[ -s "$cached_cargo" ]]; then
  echo "idempotent rust setup rebuilt an existing canonical Harn binary" >&2
  cat "$cached_cargo" >&2
  exit 1
fi

chmod -x "$rust_harn_bin"
missing_artifact_cargo="$tmp_root/rust-missing-artifact-cargo.txt"
PATH="$rust_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-rust" \
  XDG_CACHE_HOME="$tmp_root/cache-rust" \
  TMPDIR="$tmp_root/tmp-rust" \
  HARN_DEV_SETUP_PROFILE=rust \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-rust" \
  HARN_DEV_TARGET_WORKTREE_PATH="$rust_repo" \
  DEV_SETUP_TEST_CARGO_RECORD="$missing_artifact_cargo" \
  DEV_SETUP_TEST_RESOLVER_RECORD="$tmp_root/resolver-rust-missing.txt" \
  DEV_SETUP_TEST_PRUNE_RECORD="$tmp_root/prune-rust.txt" \
  "$rust_repo/scripts/dev_setup.sh" > "$tmp_root/rust-missing-artifact-output.txt" 2>&1
if { [[ -f "$missing_artifact_cargo" ]] \
    && grep -Eq '^build([[:space:]]|$)' "$missing_artifact_cargo"; } \
  || [[ ! -x "$rust_harn_bin" ]]; then
  echo "rust setup did not restore a missing binary through the canonical resolver" >&2
  exit 1
fi
if [[ "$(grep -Fxc 'HARN_BIN= HARN_BIN_NO_BUILD=0 args=--print' \
      "$tmp_root/resolver-rust-missing.txt")" -ne 1 ]]; then
  echo "rust setup did not give missing-artifact recovery to one canonical resolver call" >&2
  exit 1
fi

bootstrap_repo=$(make_fixture_repo bootstrap)
add_available_cargo_tools "$bootstrap_repo"
bootstrap_cargo="$tmp_root/bootstrap-cargo.txt"
run_setup "$bootstrap_repo" bootstrap "$tmp_root/bootstrap-output.txt" "$bootstrap_cargo"
if [[ -s "$bootstrap_cargo" ]]; then
  echo "bootstrap setup invoked Cargo instead of deferring compilation" >&2
  exit 1
fi
if ! grep -Fq 'deferring compilation to the final task lane' "$tmp_root/bootstrap-output.txt"; then
  echo "bootstrap setup did not report its deferred build" >&2
  exit 1
fi
bootstrap_target_dir="$tmp_root/cache-bootstrap/harn/dev-setup/harn-target/$(basename "$tmp_root")-bootstrap"
if ! grep -Fxq "target-dir = \"$bootstrap_target_dir\" # harn-dev-setup-managed" \
  "$bootstrap_repo/.cargo/config.toml"; then
  echo "bootstrap setup did not configure a durable private target directory" >&2
  exit 1
fi
# Bootstrap sweeps the shared target root like every other profile. It used to
# be excluded to protect the interactive wait, but bootstrap is the profile that
# configures a worktree and the compiling profiles it deferred to are ones a
# worktree never runs, so excluding it switched the collector off in practice.
# The interval is stamped beside the shared cache instead, which is what makes
# the sweep affordable here: one worktree per interval pays it, not each one.
# See the reachability cases at the end of this suite.
if [[ ! -s "$tmp_root/prune-bootstrap.txt" ]]; then
  echo "bootstrap setup did not sweep the shared target root" >&2
  exit 1
fi
if [[ ! -s "$tmp_root/prune-rust.txt" ]]; then
  echo "rust setup did not reclaim stale target directories" >&2
  exit 1
fi

no_sccache_repo=$(make_fixture_repo no-sccache)
run_setup "$no_sccache_repo" bootstrap "$tmp_root/no-sccache-output.txt" "$tmp_root/no-sccache-cargo.txt"
if grep -Eq 'rustc-wrapper|SCCACHE_BASEDIRS' "$no_sccache_repo/.cargo/config.toml"; then
  echo "bootstrap setup configured sccache when it was unavailable" >&2
  exit 1
fi

rust_storage_root="$tmp_root/cache-rust/harn/dev-setup"
rust_target_dir="$rust_storage_root/harn-target/$(basename "$tmp_root")-rust"
if ! grep -Fxq "target-dir = \"$rust_target_dir\" # harn-dev-setup-managed" "$rust_repo/.cargo/config.toml"; then
  echo "rust setup did not use the durable per-worktree target directory" >&2
  exit 1
fi
if ! grep -Fxq \
  'SCCACHE_BASEDIRS = { value = ".", relative = true, force = true } # harn-dev-setup-managed' \
  "$rust_repo/.cargo/config.toml"; then
  echo "rust setup did not normalize sccache paths across worktrees" >&2
  exit 1
fi
rust_wrapper=$(sed -n 's/^[[:space:]]*rustc-wrapper = "\([^"]*\)".*/\1/p' \
  "$rust_repo/.cargo/config.toml")
if [[ ! -x "$rust_wrapper" \
  || "$rust_wrapper" != "$rust_storage_root"/sccache-wrapper/fixture-target-*/harn-sccache-wrapper ]]; then
  echo "rust setup did not install the native cross-platform sccache wrapper" >&2
  exit 1
fi
if grep -Eq '^[[:space:]]*build-dir[[:space:]]*=' "$rust_repo/.cargo/config.toml"; then
  echo "rust setup shared Cargo build scratch across worktrees" >&2
  exit 1
fi
awk -v build_dir="$rust_storage_root/cargo-build-shared" '
  /^\[env\][[:space:]]*$/ {
    printf "build-dir = \"%s\" # harn-dev-setup-managed\n", build_dir
  }
  { print }
' "$rust_repo/.cargo/config.toml" > "$rust_repo/.cargo/config.toml.tmp"
mv "$rust_repo/.cargo/config.toml.tmp" "$rust_repo/.cargo/config.toml"
run_setup "$rust_repo" rust "$tmp_root/rust-migration-output.txt" "$rust_cargo"
if grep -Eq '^[[:space:]]*build-dir[[:space:]]*=' "$rust_repo/.cargo/config.toml"; then
  echo "rust setup did not remove the legacy shared build directory" >&2
  exit 1
fi
if ! grep -Fxq "target-dir = \"$rust_target_dir\" # harn-dev-setup-managed" "$rust_repo/.cargo/config.toml"; then
  echo "shared-build migration did not preserve the per-worktree target directory" >&2
  exit 1
fi
# The parallel rustc front end is on through this checkout's workspace wrapper,
# written once across repeated setups.
frontend_line_re='^rustc-workspace-wrapper = ".*/rustc-frontend/[0-9]+-[0-9]+/rustc_frontend_wrapper\.sh" # harn-dev-setup-managed$'
if [[ "$(grep -Ec "$frontend_line_re" "$rust_repo/.cargo/config.toml")" != 1 ]] \
  || [[ "$(grep -Ec '^[[:space:]]*rustc-workspace-wrapper[[:space:]]*=' "$rust_repo/.cargo/config.toml")" != 1 ]]; then
  echo "rust setup did not configure the parallel rustc front end exactly once" >&2
  cat "$rust_repo/.cargo/config.toml" >&2
  exit 1
fi
HARN_RUSTC_FRONTEND_THREADS=1 run_setup "$rust_repo" rust "$tmp_root/rust-serial-output.txt" "$rust_cargo"
if grep -Eq '^[[:space:]]*rustc-workspace-wrapper[[:space:]]*=' "$rust_repo/.cargo/config.toml"; then
  echo "HARN_RUSTC_FRONTEND_THREADS=1 left the parallel front end configured" >&2
  exit 1
fi
# Native Windows Cargo cannot launch the shell wrapper, so setup there skips it.
OS=Windows_NT run_setup "$rust_repo" rust "$tmp_root/rust-windows-output.txt" "$rust_cargo"
if grep -Eq '^[[:space:]]*rustc-workspace-wrapper[[:space:]]*=' "$rust_repo/.cargo/config.toml"; then
  echo "setup configured the shell wrapper on Windows" >&2
  exit 1
fi
# A checkout configured by the earlier build-wide form loses its managed
# rustflags and RUSTC_BOOTSTRAP lines, which reached every dependency.
awk '{ print }
  /^\[build\][[:space:]]*$/ { print "rustflags = [\"-Zthreads=8\"] # harn-dev-setup-managed" }
  END { print "\n[env]"; print "RUSTC_BOOTSTRAP = { value = \"1\", force = true } # harn-dev-setup-managed" }' \
  "$rust_repo/.cargo/config.toml" > "$rust_repo/.cargo/config.toml.tmp"
mv "$rust_repo/.cargo/config.toml.tmp" "$rust_repo/.cargo/config.toml"
[[ "$(grep -Ec '^(rustflags|RUSTC_BOOTSTRAP) = ' "$rust_repo/.cargo/config.toml")" == 2 ]]
run_setup "$rust_repo" rust "$tmp_root/rust-migrate-output.txt" "$rust_cargo"
if grep -Eq '^[[:space:]]*(rustflags|RUSTC_BOOTSTRAP)[[:space:]]*=' "$rust_repo/.cargo/config.toml" \
  || ! grep -Eq "$frontend_line_re" "$rust_repo/.cargo/config.toml"; then
  echo "setup did not migrate the build-wide front-end lines to the workspace wrapper" >&2
  cat "$rust_repo/.cargo/config.toml" >&2
  exit 1
fi
# A user-owned workspace wrapper stays the only one: a duplicate key would make
# Cargo reject the whole config.
awk '{ print } /^\[build\][[:space:]]*$/ { print "rustc-workspace-wrapper = \"clippy-driver\"" }' \
  "$rust_repo/.cargo/config.toml" > "$rust_repo/.cargo/config.toml.tmp"
mv "$rust_repo/.cargo/config.toml.tmp" "$rust_repo/.cargo/config.toml"
grep -Fxq 'rustc-workspace-wrapper = "clippy-driver"' "$rust_repo/.cargo/config.toml"
run_setup "$rust_repo" rust "$tmp_root/rust-user-wrapper-output.txt" "$rust_cargo"
if [[ "$(grep -Ec '^[[:space:]]*rustc-workspace-wrapper[[:space:]]*=' "$rust_repo/.cargo/config.toml")" != 1 ]]; then
  echo "rust setup wrote a front-end line beside a user-owned workspace wrapper" >&2
  cat "$rust_repo/.cargo/config.toml" >&2
  exit 1
fi
prune_output="$(
  HARN_DEV_SETUP_STORAGE_ROOT="$rust_storage_root" \
    HARN_TARGET_GC_ROOTS="$tmp_root/no-repos" \
    "$repo_root/scripts/prune_stale_targets.sh"
)"
if ! grep -Fq "roots=$rust_storage_root/harn-target" <<< "$prune_output"; then
  echo "stale-target pruning did not use the setup storage root" >&2
  exit 1
fi
if [[ ! -d "$rust_target_dir" ]]; then
  echo "stale-target pruning removed a recently active target" >&2
  exit 1
fi
default_prune_output="$(
  HOME="$tmp_root/home-prune-default" \
    XDG_CACHE_HOME="$tmp_root/cache-rust" \
    TMPDIR="$tmp_root/tmp-rust" \
    HARN_TARGET_GC_ROOTS="$tmp_root/no-repos" \
    "$repo_root/scripts/prune_stale_targets.sh"
)"
if ! grep -Fq "roots=$rust_storage_root/harn-target" <<< "$default_prune_output"; then
  echo "default stale-target pruning did not discover the Rust setup cache root" >&2
  exit 1
fi
if [[ ! -d "$rust_target_dir" ]]; then
  echo "default stale-target pruning removed a recently active target" >&2
  exit 1
fi

add_available_cargo_tools "$rust_repo"
printf '{"private":true}\n' > "$rust_repo/package.json"
printf '{"name":"setup-fixture","lockfileVersion":3,"requires":true,"packages":{"":{"name":"setup-fixture"}}}\n' \
  > "$rust_repo/package-lock.json"
{
  printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
  printf '%s\n' 'printf "%s\n" "$*" >> "$DEV_SETUP_TEST_NPM_RECORD"'
  printf '%s\n' 'if [[ "${1:-}" == ci ]]; then mkdir -p node_modules; fi'
} > "$rust_repo/bin/npm"
chmod +x "$rust_repo/bin/npm"
mkdir -p "$tmp_root/tmp-profile-switch"
HARN_DEV_SETUP_STORAGE_ROOT='' \
HARN_DEV_TARGET_DIR='' \
HARN_DEV_BUILD_DIR='' \
PATH="$rust_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-profile-switch" \
  TMPDIR="$tmp_root/tmp-profile-switch" \
  HARN_DEV_SETUP_PROFILE=full \
  HARN_DEV_SETUP_STORAGE_ROOT="$tmp_root/full-storage-root" \
  HARN_DEV_SETUP_FORCE=1 \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-profile-switch" \
  DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/profile-switch-cargo.txt" \
  DEV_SETUP_TEST_NPM_RECORD="$tmp_root/profile-switch-npm.txt" \
  "$rust_repo/scripts/dev_setup.sh" > "$tmp_root/profile-switch-output.txt" 2>&1
if ! grep -Fxq 'ci --no-audit --fund=false' "$tmp_root/profile-switch-npm.txt"; then
  echo "full setup did not install Node dependencies from the lockfile" >&2
  cat "$tmp_root/profile-switch-npm.txt" >&2
  exit 1
fi
profile_switch_target="$tmp_root/full-storage-root/harn-target/$(basename "$tmp_root")-rust"
if ! grep -Fxq \
  "target-dir = \"$profile_switch_target\" # harn-dev-setup-managed" \
  "$rust_repo/.cargo/config.toml"; then
  echo "plain full setup did not derive this checkout's private target directory" >&2
  exit 1
fi
if grep -Eq '^[[:space:]]*build-dir[[:space:]]*=' "$rust_repo/.cargo/config.toml"; then
  echo "profile switch left a generated build directory in Cargo config" >&2
  exit 1
fi

# Bootstrap and full are phases of one setup lifecycle, not competing storage
# policies. With no explicit path or storage override, full setup must derive
# the current checkout and preserve bootstrap's durable target exactly.
bootstrap_full_cargo="$tmp_root/bootstrap-full-cargo.txt"
HARN_DEV_SETUP_STORAGE_ROOT='' \
HARN_DEV_TARGET_DIR='' \
HARN_DEV_BUILD_DIR='' \
HARN_DEV_TARGET_WORKTREE_PATH='' \
CODEX_WORKTREE_PATH='' \
PATH="$bootstrap_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-bootstrap" \
  XDG_CACHE_HOME="$tmp_root/cache-bootstrap" \
  TMPDIR="$tmp_root/tmp-bootstrap" \
  HARN_DEV_SETUP_PROFILE=full \
  HARN_DEV_SETUP_FORCE=1 \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-bootstrap-full" \
  DEV_SETUP_TEST_CARGO_RECORD="$bootstrap_full_cargo" \
  DEV_SETUP_TEST_GO_RECORD="$tmp_root/bootstrap-full-go.txt" \
  "$bootstrap_repo/scripts/dev_setup.sh" > "$tmp_root/bootstrap-full-output.txt" 2>&1
if ! grep -Fxq 'install actionlint.kjanat.dev/cmd/actionlint@v99.1.2' "$tmp_root/bootstrap-full-go.txt"; then
  echo "full setup did not install the version pinned by the fixture workflow" >&2
  exit 1
fi
if ! grep -Fxq \
  "target-dir = \"$bootstrap_target_dir\" # harn-dev-setup-managed" \
  "$bootstrap_repo/.cargo/config.toml"; then
  echo "full setup discarded bootstrap's durable private target directory" >&2
  exit 1
fi

override_repo=$(make_fixture_repo build-dir-override)
add_available_cargo_tools "$override_repo"
mkdir -p "$tmp_root/tmp-build-dir-override"
PATH="$override_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-build-dir-override" \
  TMPDIR="$tmp_root/tmp-build-dir-override" \
  HARN_DEV_SETUP_PROFILE=full \
  HARN_DEV_SETUP_FORCE=1 \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-build-dir-override" \
  HARN_DEV_BUILD_DIR="$tmp_root/operator-build-dir" \
  DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/build-dir-override-cargo.txt" \
  "$override_repo/scripts/dev_setup.sh" > "$tmp_root/build-dir-override-output.txt" 2>&1
if ! grep -Fxq \
  "build-dir = \"$tmp_root/operator-build-dir\" # harn-dev-setup-managed" \
  "$override_repo/.cargo/config.toml"; then
  echo "setup did not preserve the explicit Cargo build-dir override" >&2
  exit 1
fi

user_repo=$(make_fixture_repo user-config)
mkdir -p "$user_repo/.cargo"
user_target_dir="$tmp_root/team/harn-target/release"
user_build_dir="$tmp_root/team/cargo-build-shared"
user_sccache_base="$tmp_root/team/source"
printf '%s\n' \
  '[build]' \
  "target-dir = \"$user_target_dir\"" \
  "build-dir = \"$user_build_dir\"" \
  '[env]' \
  "SCCACHE_BASEDIRS = \"$user_sccache_base\"" \
  > "$user_repo/.cargo/config.toml"
add_available_cargo_tools "$user_repo"
mkdir -p "$tmp_root/tmp-user-config"
HARN_DEV_SETUP_STORAGE_ROOT='' \
HARN_DEV_TARGET_DIR='' \
HARN_DEV_BUILD_DIR='' \
PATH="$user_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-user-config" \
  TMPDIR="$tmp_root/tmp-user-config" \
  HARN_DEV_SETUP_PROFILE=full \
  HARN_DEV_SETUP_FORCE=1 \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-user-config" \
  DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/user-config-cargo.txt" \
  "$user_repo/scripts/dev_setup.sh" > "$tmp_root/user-config-output.txt" 2>&1
if ! grep -Fxq "target-dir = \"$user_target_dir\"" "$user_repo/.cargo/config.toml"; then
  echo "setup rewrote a user-owned target directory" >&2
  exit 1
fi
if ! grep -Fxq "build-dir = \"$user_build_dir\"" "$user_repo/.cargo/config.toml"; then
  echo "setup rewrote a user-owned build directory" >&2
  exit 1
fi
if ! grep -Fxq "SCCACHE_BASEDIRS = \"$user_sccache_base\"" "$user_repo/.cargo/config.toml"; then
  echo "setup rewrote a user-owned sccache base directory" >&2
  exit 1
fi
if ! grep -Fq 'Preserved user-owned Cargo target dir' "$tmp_root/user-config-output.txt"; then
  echo "setup did not report that the user-owned target remains authoritative" >&2
  exit 1
fi

legacy_repo=$(make_fixture_repo legacy-config)
mkdir -p "$legacy_repo/.cargo"
printf '%s\n' '[build]' 'target-dir = "/tmp/harn-target/legacy"' 'build-dir = "/tmp/cargo-build-shared"' > "$legacy_repo/.cargo/config.toml"
add_available_cargo_tools "$legacy_repo"
mkdir -p "$tmp_root/tmp-legacy-config"
HARN_DEV_SETUP_STORAGE_ROOT='' \
HARN_DEV_TARGET_DIR='' \
HARN_DEV_BUILD_DIR='' \
PATH="$legacy_repo/bin:$fixture_system_path" \
  HOME="$tmp_root/home-legacy-config" \
  TMPDIR="$tmp_root/tmp-legacy-config" \
  HARN_DEV_SETUP_PROFILE=full \
  HARN_DEV_SETUP_FORCE=1 \
  HARN_DEV_SETUP_STATE_DIR="$tmp_root/state-legacy-config" \
  DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/legacy-config-cargo.txt" \
  "$legacy_repo/scripts/dev_setup.sh" > "$tmp_root/legacy-config-output.txt" 2>&1
legacy_target_dir="$tmp_root/home-legacy-config/.cache/harn/dev-setup/harn-target/$(basename "$tmp_root")-legacy-config"
if ! grep -Fxq \
  "target-dir = \"$legacy_target_dir\" # harn-dev-setup-managed" \
  "$legacy_repo/.cargo/config.toml"; then
  echo "setup did not migrate a legacy generated target to the durable worktree target" >&2
  exit 1
fi
if grep -Eq '^[[:space:]]*build-dir[[:space:]]*=' "$legacy_repo/.cargo/config.toml"; then
  echo "setup did not remove a legacy generated build directory" >&2
  exit 1
fi

full_repo=$(make_fixture_repo full)
full_cargo="$tmp_root/full-cargo.txt"
tool_target="$tmp_root/durable-cargo-install"
HARN_DEV_SETUP_TOOL_TARGET_DIR="$tool_target" \
  run_setup "$full_repo" full "$tmp_root/full-output.txt" "$full_cargo"

if ! grep -Fxq "install --target-dir $tool_target cargo-nextest --locked" "$full_cargo"; then
  echo "full setup did not route cargo-nextest through the durable tool target" >&2
  exit 1
fi
if ! grep -Fxq "install --target-dir $tool_target sccache --locked" "$full_cargo"; then
  echo "full setup did not route sccache through the durable tool target" >&2
  exit 1
fi

invalid_repo=$(make_fixture_repo invalid)
invalid_cargo="$tmp_root/invalid-cargo.txt"
if run_setup "$invalid_repo" unsupported "$tmp_root/invalid-output.txt" "$invalid_cargo"; then
  echo "invalid setup profile unexpectedly succeeded" >&2
  exit 1
fi
if [[ -s "$invalid_cargo" ]]; then
  echo "invalid setup profile started dependency work" >&2
  exit 1
fi
if ! grep -Fq "HARN_DEV_SETUP_PROFILE must be 'full', 'rust', or 'bootstrap'" "$tmp_root/invalid-output.txt"; then
  echo "invalid setup profile did not explain the accepted values" >&2
  exit 1
fi

# A worktree path naming some other checkout must not decide this checkout's
# target dir: an agent session exporting its primary checkout path, or a value
# inherited from a parent shell, would otherwise hand two worktrees the same
# mutable target dir.
foreign_repo=$(make_fixture_repo foreign)
mismatch_repo=$(make_fixture_repo mismatch)
mismatch_cargo="$tmp_root/mismatch-cargo.txt"
SETUP_TEST_WORKTREE_PATH="$foreign_repo" \
  run_setup "$mismatch_repo" rust "$tmp_root/mismatch-output.txt" "$mismatch_cargo"

mismatch_storage_root="$tmp_root/cache-rust/harn/dev-setup"
foreign_target_dir="$mismatch_storage_root/harn-target/$(basename "$tmp_root")-foreign"
mismatch_target_dir="$mismatch_storage_root/harn-target/$(basename "$tmp_root")-mismatch"

if grep -Fq "target-dir = \"$foreign_target_dir\"" "$mismatch_repo/.cargo/config.toml"; then
  echo "setup adopted a target dir belonging to another checkout" >&2
  exit 1
fi
if ! grep -Fxq "target-dir = \"$mismatch_target_dir\" # harn-dev-setup-managed" "$mismatch_repo/.cargo/config.toml"; then
  echo "setup did not fall back to this checkout's own target directory" >&2
  exit 1
fi
if ! grep -Fq "does not name this checkout" "$tmp_root/mismatch-output.txt"; then
  echo "setup did not warn that the configured worktree path was ignored" >&2
  exit 1
fi
if [[ -e "$ambient_cargo_record" || -e "$ambient_rustc_record" ]]; then
  echo "a dev-setup fixture resolved a hostile ambient Rust tool" >&2
  [[ ! -e "$ambient_cargo_record" ]] || cat "$ambient_cargo_record" >&2
  [[ ! -e "$ambient_rustc_record" ]] || cat "$ambient_rustc_record" >&2
  exit 1
fi
mv "$rust_repo/bin/rustc" "$rust_repo/bin/rustc.fixture-owned"
(
  cd "$rust_repo"
  HARN_CARGO_TARGET_SEED_KEY='' \
    DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/negative-control-cargo.txt" \
    PATH="$rust_repo/bin:$fixture_system_path" \
    ./scripts/cargo_target_seed.sh key >/dev/null
)
if [[ "$(grep -Fxc -- '-vV' "$ambient_rustc_record")" -ne 1 \
  || -e "$ambient_cargo_record" ]]; then
  echo "hostile ambient rustc negative control did not fire" >&2
  exit 1
fi
mv "$rust_repo/bin/rustc.fixture-owned" "$rust_repo/bin/rustc"
rm -f "$ambient_rustc_record"
mv "$rust_repo/bin/cargo" "$rust_repo/bin/cargo.fixture-owned"
(
  cd "$rust_repo"
  HARN_CARGO_TARGET_SEED_KEY='' \
    DEV_SETUP_TEST_CARGO_RECORD="$tmp_root/negative-control-cargo.txt" \
    PATH="$rust_repo/bin:$fixture_system_path" \
    ./scripts/cargo_target_seed.sh key >/dev/null
)
if [[ "$(grep -Fxc -- '-V' "$ambient_cargo_record")" -ne 1 \
  || -e "$ambient_rustc_record" ]]; then
  echo "hostile ambient Cargo negative control did not fire" >&2
  exit 1
fi

# Reachability of the shared-cache GC.
#
# The sweep, its eviction rules and its liveness probe were all correct and
# covered by prune_stale_targets_test.sh; what was missing was any path that
# reached them. Bootstrap was excluded, and bootstrap is the profile that
# configures a worktree, so a machine carrying 80 worktrees had run setup in 37
# of them and held no GC stamp at all.
#
# These cases pin the reachability contract itself, so a later change that
# reintroduces a per-profile exclusion or a per-worktree stamp fails here rather
# than silently switching the collector off again.
prune_reachability_root="$tmp_root/prune-reachability"
prune_shared_storage="$prune_reachability_root/storage"
prune_invocations="$prune_reachability_root/invocations.txt"
mkdir -p "$prune_shared_storage"

# A stub sweep, so these cases measure whether setup reaches the collector and
# what it hands it. Whether the collector then evicts the right entries is
# prune_stale_targets_test.sh's question, and is asserted against the real
# script below.
install_recording_pruner() {
  local repo="$1"
  {
    printf '%s\n' '#!/usr/bin/env bash' 'set -euo pipefail'
    printf '%s\n' 'if [[ "${1:-}" == --record-owner ]]; then printf "%s\t%s\n" "$2" "$3" >> "$DEV_SETUP_TEST_OWNER_RECORD"; exit 0; fi'
    printf '%s\n' 'printf "%s protect=%s\n" "$PWD" "${HARN_TARGET_GC_PROTECT-__unset__}" \'
    printf '%s\n' '  >> "$DEV_SETUP_TEST_PRUNE_RECORD"'
    printf '%s\n' '[[ "${DEV_SETUP_TEST_PRUNE_FAIL:-0}" == "1" ]] && exit 1'
    printf '%s\n' 'exit 0'
  } > "$repo/scripts/prune_stale_targets.sh"
  chmod +x "$repo/scripts/prune_stale_targets.sh"
}

# One setup run, with the stamp interval left live so it can actually decide.
run_setup_for_prune() {
  local repo="$1" profile="$2" state="$3" output="$4"

  mkdir -p "$tmp_root/tmp-prune-$profile" "$state"
  HARN_DEV_TARGET_DIR='' \
  HARN_DEV_BUILD_DIR='' \
  PATH="$repo/bin:$fixture_system_path" \
    HOME="$prune_reachability_root/home" \
    TMPDIR="$tmp_root/tmp-prune-$profile" \
    HARN_DEV_SETUP_STORAGE_ROOT="$prune_shared_storage" \
    HARN_DEV_SETUP_PROFILE="$profile" \
    HARN_DEV_SETUP_FORCE=0 \
    HARN_CARGO_TARGET_SEED_KEY='' \
    HARN_CARGO_TARGET_SEED_TEST_COPY=1 \
    HARN_DEV_SETUP_STATE_DIR="$state" \
    HARN_DEV_TARGET_WORKTREE_PATH="$repo" \
    DEV_SETUP_TEST_CARGO_RECORD="$prune_reachability_root/cargo-$profile.txt" \
    DEV_SETUP_TEST_RESOLVER_RECORD="$prune_reachability_root/resolver-$profile.txt" \
    DEV_SETUP_TEST_PRUNE_RECORD="$prune_invocations" \
    "$repo/scripts/dev_setup.sh" > "$output" 2>&1
}

prune_worktree_a="$(make_fixture_repo prune-reach-a)"
prune_worktree_b="$(make_fixture_repo prune-reach-b)"
install_recording_pruner "$prune_worktree_a"
install_recording_pruner "$prune_worktree_b"
add_available_cargo_tools "$prune_worktree_a"
add_available_cargo_tools "$prune_worktree_b"

# 1. Bootstrap reaches the collector. This is the case that was silently off:
#    the profile every worktree runs was the one profile excluded.
run_setup_for_prune "$prune_worktree_a" bootstrap \
  "$prune_reachability_root/state-a" \
  "$prune_reachability_root/bootstrap-output.txt"
if [[ ! -s "$prune_invocations" ]]; then
  echo "bootstrap setup did not reach the shared-cache GC" >&2
  cat "$prune_reachability_root/bootstrap-output.txt" >&2
  exit 1
fi

# 2. The invoking worktree's own target dir is handed over as protected. Setup
#    restores a Cargo target seed, and a restored seed carries the seed's
#    timestamps, so without this the sweep can retire the tree the caller is
#    about to build into.
prune_protect="$(sed -n '1s/.*protect=//p' "$prune_invocations")"
if [[ -z "$prune_protect" || "$prune_protect" == "__unset__" ]]; then
  echo "setup ran the GC without naming its own entry as protected" >&2
  cat "$prune_invocations" >&2
  exit 1
fi
# Entries are named <parent>-<leaf>, so the protected name ends with this
# worktree's leaf.
if [[ "$(basename "$prune_protect")" != *"-$(basename "$prune_worktree_a")" ]]; then
  echo "protected entry does not name the invoking worktree: $prune_protect" >&2
  exit 1
fi

# 3. The interval is machine-wide, not per-worktree. A second worktree with its
#    own state dir, sharing the storage root, must not sweep again. A
#    per-worktree stamp is what made the sweep expensive enough to exclude from
#    bootstrap in the first place.
if [[ ! -f "$prune_shared_storage/prune-stale-targets.stamp" ]]; then
  echo "GC stamp was not written beside the cache it guards" >&2
  exit 1
fi
run_setup_for_prune "$prune_worktree_b" bootstrap \
  "$prune_reachability_root/state-b" \
  "$prune_reachability_root/second-output.txt"
if [[ "$(wc -l < "$prune_invocations")" -ne 1 ]]; then
  echo "a second worktree swept again; the GC interval is not machine-wide" >&2
  cat "$prune_invocations" >&2
  exit 1
fi
if ! grep -Fq 'harn-target GC recently checked.' \
  "$prune_reachability_root/second-output.txt"; then
  echo "second worktree did not report skipping the recent sweep" >&2
  cat "$prune_reachability_root/second-output.txt" >&2
  exit 1
fi

# A failed collection must not bank a 24-hour success. The negative control
# first proves the stub ran and failed; a fresh setup then reaches it again.
touch -t 202001010000 "$prune_shared_storage/prune-stale-targets.stamp"
DEV_SETUP_TEST_PRUNE_FAIL=1 run_setup_for_prune "$prune_worktree_a" bootstrap \
  "$prune_reachability_root/state-a" \
  "$prune_reachability_root/failed-output.txt"
if [[ -f "$prune_shared_storage/prune-stale-targets.stamp" ]] \
  || ! grep -Fq 'harn-target GC failed; the next setup will retry.' \
    "$prune_reachability_root/failed-output.txt"; then
  echo "failed GC attempt was treated as a recent successful sweep" >&2
  cat "$prune_reachability_root/failed-output.txt" >&2
  exit 1
fi
run_setup_for_prune "$prune_worktree_b" bootstrap \
  "$prune_reachability_root/state-b" \
  "$prune_reachability_root/retry-output.txt"
if [[ "$(wc -l < "$prune_invocations")" -ne 3 ]] \
  || [[ ! -f "$prune_shared_storage/prune-stale-targets.stamp" ]]; then
  echo "next setup did not retry the failed GC attempt" >&2
  cat "$prune_invocations" >&2
  exit 1
fi

# 4. The real sweep honours the protected entry. Negative control first: with
#    no protection, an orphan-shaped cold entry is collected, so the assertion
#    below cannot pass vacuously.
prune_guard_storage="$prune_reachability_root/guard-storage"
prune_guard_entry="$prune_guard_storage/harn-target/projects-caller"
mkdir -p "$prune_guard_entry" "$prune_reachability_root/no-repos"
touch -t 202001010000 "$prune_guard_entry"
# Captured rather than piped into `grep -q`: grep exits on its first match and
# SIGPIPEs the sweep, which under `pipefail` reads as the sweep having failed.
unguarded_output="$(
  HARN_DEV_SETUP_STORAGE_ROOT="$prune_guard_storage" \
    HARN_TARGET_GC_ROOTS="$prune_reachability_root/no-repos" \
    HARN_TARGET_GC_MIN_AGE_SECS=1 \
    "$repo_root/scripts/prune_stale_targets.sh" --dry-run
)"
if ! grep -Fq 'would remove orphan: projects-caller' <<< "$unguarded_output"; then
  echo "negative control failed: an unprotected cold orphan was not collected" >&2
  printf '%s\n' "$unguarded_output" >&2
  exit 1
fi
guard_output="$(
  HARN_DEV_SETUP_STORAGE_ROOT="$prune_guard_storage" \
    HARN_TARGET_GC_ROOTS="$prune_reachability_root/no-repos" \
    HARN_TARGET_GC_MIN_AGE_SECS=1 \
    HARN_TARGET_GC_PROTECT="/some/worktree/path/projects-caller" \
    "$repo_root/scripts/prune_stale_targets.sh"
)"
if ! grep -Fq "keep (caller protected entry): projects-caller" <<< "$guard_output"; then
  echo "the sweep did not report keeping the caller's own entry" >&2
  printf '%s\n' "$guard_output" >&2
  exit 1
fi
if [[ ! -d "$prune_guard_entry" ]]; then
  echo "the sweep removed the caller's own entry" >&2
  printf '%s\n' "$guard_output" >&2
  exit 1
fi

if DEV_SETUP_TEST_VERIFY_FAIL=1 run_setup "$rust_repo" rust "$tmp_root/invalid-signature-output.txt" "$rust_cargo"; then
  echo "rust setup accepted a failed final signature verification" >&2
  exit 1
fi

if ! grep -Fxq "$(printf '%s\t%s' "$rust_target_dir" "$rust_repo")" "$DEV_SETUP_TEST_OWNER_RECORD"; then
  echo "setup did not register the configured target's checkout" >&2
  exit 1
fi

echo "dev_setup_profile_test: ok"
