#!/usr/bin/env bash
# Resolve the existing producer's source before checking out candidate code.
# Publication still verifies the manifest, file digests and attestations.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/lib/release_version.sh
source "$script_dir/lib/release_version.sh"
# shellcheck source=scripts/lib/release_candidate_run.sh
source "$script_dir/lib/release_candidate_run.sh"
# shellcheck source=scripts/lib/candidate_archive_contract.sh
source "$script_dir/lib/candidate_archive_contract.sh"

repository="${GITHUB_REPOSITORY:?repository required}"
run_id="${CANDIDATE_RUN_ID:-}"
expected_sha="${EXPECTED_SOURCE_SHA:?source required}"
[[ "$repository" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ && "$expected_sha" =~ ^[0-9a-f]{40}$ ]] || {
  echo '::error::Invalid repository or candidate source identity.' >&2
  exit 1
}
# The commit is the request; its newest successful candidate run is the default.
if [[ -z "$run_id" ]]; then
  run_id="$(release_candidate_run_id "$repository" "$expected_sha")" || {
    echo "::error::Could not read which run built a candidate at $expected_sha." >&2
    exit 1
  }
  [[ -n "$run_id" ]] || {
    echo "::error::No successful build run holds a candidate at $expected_sha." >&2
    exit 1
  }
fi
[[ "$run_id" =~ ^[1-9][0-9]*$ ]] || {
  echo '::error::Invalid candidate run identity.' >&2
  exit 1
}
run="$(gh api "repos/$repository/actions/runs/$run_id")"
jq -e --arg repository "$repository" --arg run_id "$run_id" --arg sha "$expected_sha" '
  (.id | tostring) == $run_id
    and .repository.full_name == $repository
    and .head_repository.full_name == $repository
    and .path == ".github/workflows/build-release-binaries.yml"
    and .status == "completed" and .conclusion == "success"
    and (.event == "merge_group" or
      ((.event == "push" or .event == "workflow_dispatch") and .head_branch == "main"))
    and .head_sha == $sha
' <<< "$run" >/dev/null || {
  echo "::error::Run $run_id is not a completed, successful release candidate build of $expected_sha." >&2
  exit 1
}
comparison="$(gh api "repos/$repository/compare/$expected_sha...main")"
jq -e --arg sha "$expected_sha" '
  (.status == "identical" or .status == "ahead") and .merge_base_commit.sha == $sha
' <<< "$comparison" >/dev/null || {
  echo "::error::Candidate $expected_sha is not contained in main." >&2
  exit 1
}
# The producer must hold a complete candidate of a stable version at this source.
cargo="$(gh api "repos/$repository/contents/Cargo.toml?ref=$expected_sha" \
  -H 'Accept: application/vnd.github.raw+json')"
version="$(release_workspace_version <<< "$cargo")"
if ! release_version_is_canonical "$version" || release_version_is_prerelease "$version"; then
  echo '::error::Promotion requires a canonical stable candidate version.' >&2
  exit 1
fi
expected="$(candidate_archive_expected_targets_json | jq -c --arg sha "$expected_sha" \
  --arg files "$RELEASE_FILES_ARTIFACT" '[.[] | "harn-" + .] + ["candidate-manifest-" + $sha, $files]')"
artifacts="$(gh api "repos/$repository/actions/runs/$run_id/artifacts?per_page=100")"
if ! release_candidate_artifacts_complete "$artifacts" "$expected" ||
  ! jq -e --argjson run_id "$run_id" --arg sha "$expected_sha" --argjson run "$run" '
    all(.artifacts[];
      .workflow_run.id == $run_id and .workflow_run.head_sha == $sha and
      .workflow_run.head_branch == "main" and
      .workflow_run.repository_id == $run.repository.id and
      .workflow_run.head_repository_id == $run.head_repository.id and
      (.workflow_run.repository_id | type == "number" and . > 0) and
      (.workflow_run.head_repository_id | type == "number" and . > 0))
  ' <<< "$artifacts" >/dev/null; then
  echo '::error::Producer lacks a complete, exact-source candidate artifact inventory.' >&2
  exit 1
fi
{
  echo "source_sha=$expected_sha"
  echo "run_id=$run_id"
} >> "${GITHUB_OUTPUT:?output required}"
