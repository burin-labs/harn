#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)"
seed_tool="${repo_root}/scripts/cargo_target_seed.sh"
tmp_root="$(mktemp -d)"
trap 'rm -rf "${tmp_root}"' EXIT

source_target="${tmp_root}/source target"
restored_target="${tmp_root}/restored target"
occupied_target="${tmp_root}/occupied target"
storage_root="${tmp_root}/storage root"
fake_bin="${tmp_root}/fake bin"
mkdir -p \
  "${source_target}/debug/deps" \
  "${source_target}/debug/.fingerprint/harn-vm-0123456789abcdef" \
  "${restored_target}" \
  "${occupied_target}" \
  "${fake_bin}"
# The single-quoted lines are the fake command's source, not this test's vars.
# shellcheck disable=SC2016
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  '[[ "$1" == "clean" && "$2" == "--workspace" ]]' \
  'while [[ "$#" -gt 0 ]]; do' \
  '  if [[ "$1" == "--target-dir" ]]; then target_dir="$2"; shift 2; continue; fi' \
  '  shift' \
  'done' \
  '[[ -n "${target_dir:-}" ]]' \
  '[[ "$(head -n 1 "${target_dir}/CACHEDIR.TAG")" == "Signature: 8a477f597d28d172789f06886806bc55" ]]' \
  'rm -f -- "${target_dir}/debug/harn" "${target_dir}/debug/harn.d"' \
  'rm -f -- "${target_dir}/debug/deps/libharn_vm-0123456789abcdef.rlib"' \
  'rm -rf -- "${target_dir}/debug/.fingerprint/harn-vm-0123456789abcdef"' \
  > "${fake_bin}/cargo"
chmod +x "${fake_bin}/cargo"
# The seed tool replaces a compiler that is not the pinned one, so the fake
# toolchain reports the pin.
pinned="$(sed -n 's/^channel[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' "${repo_root}/rust-toolchain.toml")"
printf '#!/usr/bin/env bash\necho "rustc %s (fixture)"\n' "${pinned}" > "${fake_bin}/rustc"
chmod +x "${fake_bin}/rustc"
printf '%s\n' '#!/usr/bin/env bash' > "${source_target}/debug/harn"
chmod +x "${source_target}/debug/harn"
printf '%s\n' 'publisher worktree' > "${source_target}/debug/harn.d"
printf '%s\n' 'publisher fingerprint' \
  > "${source_target}/debug/.fingerprint/harn-vm-0123456789abcdef/invoked.timestamp"
printf '%s\n' 'publisher workspace artifact' \
  > "${source_target}/debug/deps/libharn_vm-0123456789abcdef.rlib"
printf '%s\n' 'reusable dependency artifact' > "${source_target}/debug/deps/libreusable.rlib"
printf '%s\n' 'operator-owned' > "${occupied_target}/sentinel"
printf '%s\n' '{"schema":"harn.target-owner/v1","checkout":"/publisher"}' \
  > "${source_target}/.harn-target-owner.json"

seed_env=(
  HARN_CARGO_TARGET_SEED_KEY=test-toolchain
  HARN_CARGO_TARGET_SEED_TEST_COPY=1
  PATH="${fake_bin}:${PATH}"
)
env "${seed_env[@]}" "${seed_tool}" publish "${source_target}" "${storage_root}"
seed_dir="${storage_root}/cargo-target-seed/test-toolchain"
if [[ ! -f "${seed_dir}/.harn-cargo-target-seed" \
  || ! -f "${seed_dir}/debug/deps/libreusable.rlib" \
  || -e "${seed_dir}/debug/harn" \
  || -e "${seed_dir}/debug/harn.d" \
  || -e "${seed_dir}/.harn-target-owner.json" \
  || -e "${seed_dir}/debug/deps/libharn_vm-0123456789abcdef.rlib" \
  || -e "${seed_dir}/debug/.fingerprint/harn-vm-0123456789abcdef" ]]; then
  echo "publish did not create a complete immutable Cargo target seed" >&2
  exit 1
fi
if [[ -e "${source_target}/CACHEDIR.TAG" || ! -x "${source_target}/debug/harn" \
  || ! -f "${source_target}/.harn-target-owner.json" ]]; then
  echo "publish modified the original target instead of its private clone" >&2
  exit 1
fi

env "${seed_env[@]}" "${seed_tool}" restore "${restored_target}" "${storage_root}"
if [[ ! -f "${restored_target}/debug/deps/libreusable.rlib" \
  || -e "${restored_target}/debug/harn" \
  || -e "${restored_target}/debug/harn.d" \
  || -e "${restored_target}/.harn-target-owner.json" \
  || -e "${restored_target}/debug/deps/libharn_vm-0123456789abcdef.rlib" \
  || -e "${restored_target}/debug/.fingerprint/harn-vm-0123456789abcdef" ]]; then
  echo "restore did not project the seed into the empty target" >&2
  exit 1
fi
# A restored tree must carry this tree's age, not the seed's. The copy
# reproduces the seed's timestamps exactly, so before this was stamped a target
# restored seconds ago reported an mtime from whenever the seed was published
# and the target-cache GC retired it as a cold cache before its first build.
# Backdate the seed itself so the restore has an old age to inherit, then read
# the restored tree's age back.
touch -t 202001010000 \
  "${seed_dir}" "${seed_dir}/debug" "${seed_dir}/debug/deps/libreusable.rlib"
stamped_target="${tmp_root}/stamped target"
mkdir -p "${stamped_target}"
env "${seed_env[@]}" "${seed_tool}" restore "${stamped_target}" "${storage_root}" >/dev/null
restore_epoch="$(date +%s)"
for stamped in "${stamped_target}" "${stamped_target}/debug"; do
  stamped_epoch="$(stat -c %Y "${stamped}" 2>/dev/null || stat -f %m "${stamped}" 2>/dev/null)"
  if [[ -z "${stamped_epoch}" ]] || (( restore_epoch - stamped_epoch > 600 )); then
    echo "a just-restored tree reported the seed's age at ${stamped}: ${stamped_epoch:-unreadable}" >&2
    exit 1
  fi
done
# The control that keeps the fix honest. Stamping the artifacts too would be an
# easy way to pass the assertion above and would destroy the reuse the seed
# exists for, because Cargo decides freshness by comparing these mtimes against
# source files. Only the directories the GC reads may move.
artifact_epoch="$(
  stat -c %Y "${stamped_target}/debug/deps/libreusable.rlib" 2>/dev/null \
    || stat -f %m "${stamped_target}/debug/deps/libreusable.rlib" 2>/dev/null
)"
if [[ -z "${artifact_epoch}" ]] || (( restore_epoch - artifact_epoch < 600 )); then
  echo "the restore touched a seed artifact, which invalidates Cargo's freshness reuse" >&2
  exit 1
fi

printf '%s\n' 'lane-local mutation' > "${restored_target}/debug/deps/libreusable.rlib"
if ! grep -Fxq 'reusable dependency artifact' "${seed_dir}/debug/deps/libreusable.rlib"; then
  echo "a restored lane mutated the immutable seed" >&2
  exit 1
fi

occupied_output="$(
  env "${seed_env[@]}" "${seed_tool}" restore "${occupied_target}" "${storage_root}"
)"
if ! grep -Fq 'target is already populated' <<< "${occupied_output}" \
  || ! grep -Fxq 'operator-owned' "${occupied_target}/sentinel"; then
  echo "restore overwrote an existing target directory" >&2
  exit 1
fi

env "${seed_env[@]}" "${seed_tool}" publish "${restored_target}" "${storage_root}" >/dev/null
if [[ "$(find "${storage_root}/cargo-target-seed" -mindepth 1 -maxdepth 1 -type d ! -name '.publish-*' | wc -l | tr -d ' ')" != "1" ]]; then
  echo "idempotent publish created a parallel seed" >&2
  exit 1
fi

# The cache-tag signature is a byte prefix; a trailing newline is optional.
printf '%s' 'Signature: 8a477f597d28d172789f06886806bc55' > "${source_target}/CACHEDIR.TAG"
valid_output="$(
  env "${seed_env[@]}" HARN_CARGO_TARGET_SEED_KEY=valid-toolchain \
    "${seed_tool}" publish "${source_target}" "${storage_root}" 2>&1
)"
if ! grep -Fq 'Published Cargo target seed' <<< "${valid_output}" \
  || [[ ! -f "${storage_root}/cargo-target-seed/valid-toolchain/.harn-cargo-target-seed" ]] \
  || [[ "$(cat "${source_target}/CACHEDIR.TAG")" != 'Signature: 8a477f597d28d172789f06886806bc55' ]]; then
  echo "publish rejected or modified a valid cache signature without a newline" >&2
  exit 1
fi

printf '%s\n' 'malformed-marker' > "${source_target}/CACHEDIR.TAG"
malformed_output="$(
  env "${seed_env[@]}" HARN_CARGO_TARGET_SEED_KEY=malformed-toolchain \
    "${seed_tool}" publish "${source_target}" "${storage_root}" 2>&1
)"
if ! grep -Fq 'workspace artifacts could not be removed safely' <<< "${malformed_output}" \
  || [[ -e "${storage_root}/cargo-target-seed/malformed-toolchain" ]] \
  || ! grep -Fxq 'malformed-marker' "${source_target}/CACHEDIR.TAG"; then
  echo "publish replaced a malformed existing cache marker" >&2
  exit 1
fi

rm -- "${source_target}/CACHEDIR.TAG"
external_tag="${tmp_root}/external cache marker"
printf '%s\n' 'Signature: 8a477f597d28d172789f06886806bc55' > "${external_tag}"
ln -s "${external_tag}" "${source_target}/CACHEDIR.TAG"
linked_output="$(
  env "${seed_env[@]}" HARN_CARGO_TARGET_SEED_KEY=linked-toolchain \
    "${seed_tool}" publish "${source_target}" "${storage_root}" 2>&1
)"
if ! grep -Fq 'workspace artifacts could not be removed safely' <<< "${linked_output}" \
  || [[ -e "${storage_root}/cargo-target-seed/linked-toolchain" ]] \
  || [[ ! -L "${source_target}/CACHEDIR.TAG" ]] \
  || ! grep -Fxq 'Signature: 8a477f597d28d172789f06886806bc55' "${external_tag}"; then
  echo "publish trusted or changed a linked cache marker" >&2
  exit 1
fi

oversized_output="$(
  HARN_CARGO_TARGET_SEED_KEY=oversized-toolchain \
  HARN_CARGO_TARGET_SEED_TEST_COPY=1 \
  HARN_CARGO_TARGET_SEED_MAX_KIB=1 \
    "${seed_tool}" publish "${source_target}" "${storage_root}"
)"
if ! grep -Fq 'exceeds the 1 KiB ceiling' <<< "${oversized_output}" \
  || [[ -e "${storage_root}/cargo-target-seed/oversized-toolchain" ]]; then
  echo "publish retained an oversized Cargo target seed" >&2
  exit 1
fi

unavailable_bin="${tmp_root}/unavailable bin"
mkdir -p "${unavailable_bin}"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'echo "simulated reflink error" >&2' \
  'exit 1' \
  > "${unavailable_bin}/cp"
chmod +x "${unavailable_bin}/cp"
unavailable_output="$(
  HARN_CARGO_TARGET_SEED_KEY=unavailable-toolchain \
  PATH="${unavailable_bin}:${fake_bin}:${PATH}" \
    "${seed_tool}" publish "${source_target}" "${storage_root}" 2>&1
)"
if [[ "$(wc -l <<< "${unavailable_output}" | tr -d ' ')" != "1" ]] \
  || ! grep -Fq 'copy-on-write clones are unavailable' <<< "${unavailable_output}" \
  || grep -Fq 'simulated reflink error' <<< "${unavailable_output}" \
  || [[ -e "${storage_root}/cargo-target-seed/unavailable-toolchain" ]] \
  || find "${storage_root}/cargo-target-seed" -maxdepth 1 -name '.harn-cargo-seed-stage-*' -print -quit | grep -q .; then
  echo "unavailable copy-on-write support did not take the quiet cold-build fallback" >&2
  exit 1
fi

# Cargo succeeds without removing anything when the target has another
# version's layout. Workspace packages that survive must never reach another
# checkout: its older source files would make them look up to date.
rm -f -- "${source_target}/CACHEDIR.TAG"
idle_bin="${tmp_root}/idle bin"
mkdir -p "${idle_bin}"
printf '%s\n' '#!/usr/bin/env bash' 'exit 0' > "${idle_bin}/cargo"
cp "${fake_bin}/rustc" "${idle_bin}/rustc"
chmod +x "${idle_bin}/cargo"
idle_env=(
  HARN_CARGO_TARGET_SEED_KEY=idle-toolchain
  HARN_CARGO_TARGET_SEED_TEST_COPY=1
  PATH="${idle_bin}:${PATH}"
)
for survivor in .fingerprint/harn-vm-0123456789abcdef build/harn-vm-0123456789abcdef build/harn-vm; do
  planted="${tmp_root}/planted target"
  rm -rf -- "${planted}"
  mkdir -p "${planted}/debug/deps" "${planted}/debug/${survivor}"
  printf '%s\n' 'reusable dependency artifact' > "${planted}/debug/deps/libreusable.rlib"
  planted_output="$(env "${idle_env[@]}" "${seed_tool}" publish "${planted}" "${storage_root}" 2>&1)"
  if [[ -e "${storage_root}/cargo-target-seed/idle-toolchain" ]] \
    || ! grep -Fq 'Cargo left workspace packages in the seed: harn-vm' <<< "${planted_output}"; then
    echo "publish kept a workspace package: ${survivor}" >&2
    exit 1
  fi
done
# An older seed may already hold one.
mkdir -p "${storage_root}/cargo-target-seed"
mv "${planted}" "${storage_root}/cargo-target-seed/idle-toolchain"
printf '%s\n' idle-toolchain > "${storage_root}/cargo-target-seed/idle-toolchain/.harn-cargo-target-seed"
env "${idle_env[@]}" "${seed_tool}" restore "${tmp_root}/idle target" "${storage_root}" >/dev/null 2>&1
if [[ -e "${tmp_root}/idle target" ]]; then
  echo "restore handed out a seed that holds a workspace package" >&2
  exit 1
fi
# Control: the same idle Cargo is fine when only a dependency has build state.
mkdir -p "${tmp_root}/clean target/debug/.fingerprint/reusable-0123456789abcdef"
env "${idle_env[@]}" HARN_CARGO_TARGET_SEED_KEY=clean-toolchain \
  "${seed_tool}" publish "${tmp_root}/clean target" "${storage_root}" >/dev/null
if [[ ! -d "${storage_root}/cargo-target-seed/clean-toolchain/debug/.fingerprint/reusable-0123456789abcdef" ]]; then
  echo "publish refused a target that holds only dependencies" >&2
  exit 1
fi

# Builds replace a newer rustc on PATH with the pinned toolchain, so the seed
# has to use that toolchain's Cargo too.
shadow_bin="${tmp_root}/shadow bin"
mkdir -p "${shadow_bin}"
cp "${idle_bin}/cargo" "${shadow_bin}/cargo"
printf '%s\n' '#!/usr/bin/env bash' 'echo "rustc 9.99.0 (fixture)"' > "${shadow_bin}/rustc"
printf '#!/usr/bin/env bash\nprintf "%%s\\n" "%s"\n' "${fake_bin}/rustc" > "${shadow_bin}/rustup"
chmod +x "${shadow_bin}/rustc" "${shadow_bin}/rustup"
env -u RUSTC -u RUSTUP_TOOLCHAIN \
  HARN_CARGO_TARGET_SEED_KEY=shadow-toolchain \
  HARN_CARGO_TARGET_SEED_TEST_COPY=1 \
  PATH="${shadow_bin}:${PATH}" \
  "${seed_tool}" publish "${source_target}" "${storage_root}" >/dev/null 2>&1
if [[ ! -f "${storage_root}/cargo-target-seed/shadow-toolchain/.harn-cargo-target-seed" \
  || -e "${storage_root}/cargo-target-seed/shadow-toolchain/debug/.fingerprint/harn-vm-0123456789abcdef" ]]; then
  echo "the seed was not cleaned by the pinned Cargo" >&2
  exit 1
fi

echo "cargo_target_seed_test: ok"
