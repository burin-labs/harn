#!/usr/bin/env bash
# Execute promote-release.yml's real plan steps against fixture build runs. A
# dispatch names a commit. It publishes only a stable version that commit declares,
# with no release, above the latest published one, whose full CI passed and whose
# candidate is one settled, successful run attempt. Every other request is refused rather than passed as a
# no-op, and an older commit may publish.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
workflow="${RELEASE_PROMOTION_WORKFLOW:-$root/.github/workflows/promote-release.yml}"
# shellcheck source=scripts/lib/sha256.sh
source "$root/scripts/lib/sha256.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

step_script() {
  awk -v id="        id: $1" '$0 == id {found=1} found && /        run: \|/{body=1;next} body && /^  [^ ]/{exit} body && /^ *#/ && !/^          /{exit} body && /^      - /{exit} body{print substr($0,11)}' "$workflow"
}
step_script plan > "$tmp/plan.sh"
step_script producer > "$tmp/producer.sh"
grep -Fq 'release_require_promotable_version' "$tmp/plan.sh" \
  || fail "could not extract the plan step from $workflow"
grep -Fq 'release_write_producer_identity' "$tmp/producer.sh" \
  || fail "could not extract the producer step from $workflow"

repo="$tmp/repo"
mkdir -p "$repo/scripts/lib" "$tmp/bin"
cp "$root/scripts/lib/release_version.sh" "$root/scripts/lib/release_candidate_run.sh" \
  "$root/scripts/lib/green_checkpoint.sh" "$root/scripts/lib/release-candidate-state.mjs" \
  "$root/scripts/lib/github-actions-records.mjs" "$repo/scripts/lib/"
cp "$root/scripts/release_contract.env" "$repo/scripts/"
git -C "$repo" init -b main --quiet
git -C "$repo" config user.name "Release Promotion Test"
git -C "$repo" config user.email "release-promotion-test@example.com"
git -C "$repo" config commit.gpgsign false
printf '# Changelog\n\n## v0.10.141\n\n- Earlier.\n' > "$repo/CHANGELOG.md"

# gh stub: FAKE_TAG_SHA is the commit the tag points at (unset: no tag),
# FAKE_RELEASE=1 means the release exists, FAKE_LATEST is the latest published tag
# (default v0.10.141). FAKE_RUN_* describe candidate run 9001, whose only file is
# the manifest unless FAKE_MANIFEST=absent. FAKE_GREEN is how green relates to the head (default identical;
# absent: no green branch), and every call is appended to $GH_CALLS.
cat > "$tmp/bin/gh" <<'EOF'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$GH_CALLS"
# shellcheck source=scripts/lib/sha256.sh
source "$FAKE_LIB/sha256.sh"
case "$2" in
  */git/matching-refs/heads/green)
    if [[ "${FAKE_GREEN:-identical}" == absent ]]; then echo '[]'
    else printf '[{"ref":"refs/heads/green","object":{"sha":"%040d"}}]\n' 0; fi
    exit 0 ;;
  */compare/*\?per_page=1) printf '{"status":"%s"}\n' "${FAKE_GREEN:-identical}"; exit 0 ;;
  */releases/latest)
    [[ "${FAKE_LATEST_FAIL:-0}" != 1 ]] || exit 1
    printf '%s\n' "${FAKE_LATEST:-v0.10.141}"; exit 0 ;;
esac
case "$1 $2" in
  "api "*/actions/runs/9001/artifacts\?*)
    jq -n --arg source "$HEAD_SHA" \
      '{schemaVersion:"burin-labs.candidate_manifest.v1",repository:"burin-labs/harn",sourceCommit:$source,
        runId:"9001",runAttempt:"1",artifacts:[]}' > "$GH_CALLS.dir/candidate-manifest.json"
    [[ -f "$GH_CALLS.dir/manifest.zip" ]] || (cd "$GH_CALLS.dir" && zip -q -X manifest.zip candidate-manifest.json)
    jq -n --arg sha "$HEAD_SHA" --arg digest "sha256:$(sha256_file_hex "$GH_CALLS.dir/manifest.zip")" \
      --argjson size "$(wc -c < "$GH_CALLS.dir/manifest.zip")" --arg manifest "${FAKE_MANIFEST:-present}" '
      (if $manifest == "present" then [{id:78,name:("candidate-manifest-"+$sha),expired:false,
        size_in_bytes:$size,digest:$digest,workflow_run:{id:9001,head_sha:$sha}}] else [] end) as $artifacts |
      {total_count:($artifacts|length),artifacts:$artifacts}' ;;
  "api "*/actions/artifacts/78/zip) cat "$GH_CALLS.dir/manifest.zip" ;;
  "api "*/git/matching-refs/tags/*)
    [[ "${FAKE_TAG_LOOKUP_FAIL:-0}" != 1 ]] || exit 1
    if [[ -n "${FAKE_TAG_SHA:-}" ]]; then printf '[{"ref":"refs/tags/%s"}]\n' "${2##*/}"; else echo '[]'; fi ;;
  "api "*/commits/*) [[ -n "${FAKE_TAG_SHA:-}" ]] || exit 1; printf '%s\n' "$FAKE_TAG_SHA" ;;
  "api "*/actions/runs/9001|"api "*/actions/runs/9001/attempts/*)
    jq -n --arg sha "${FAKE_RUN_SHA:-$HEAD_SHA}" --arg status "${FAKE_RUN_STATUS:-completed}" \
      --arg conclusion "${FAKE_RUN_CONCLUSION-success}" --argjson attempt "${FAKE_RUN_ATTEMPT:-1}" \
      '{id:9001,head_sha:$sha,run_attempt:$attempt,event:"push",head_branch:"main",
        path:".github/workflows/build-release-binaries.yml",repository:{full_name:"burin-labs/harn"},
        head_repository:{full_name:"burin-labs/harn"},status:$status,
        conclusion:(if $conclusion == "" then null else $conclusion end)}' ;;
  "api "*/releases\?per_page=50) [[ "${FAKE_RELEASE:-0}" == 1 ]] && echo true || echo false ;;
  *) exit 2 ;;
esac
EOF
chmod +x "$tmp/bin/gh"

commit_version() {
  printf '[workspace]\nmembers = []\n\n[workspace.package]\nversion = "%s"\n' "$1" > "$repo/Cargo.toml"
  git -C "$repo" add -A
  git -C "$repo" commit --quiet --allow-empty -m "$2"
}

# run_step <step> <name> [env...]; the step's exit status is saved in <name>.status.
run_step() {
  local step=$1 name=$2
  shift 2
  : > "$tmp/$name.outputs"
  : > "$tmp/$name.calls"
  mkdir -p "$tmp/$name.calls.dir"
  local status=0
  (
    cd "$repo"
    env PATH="$tmp/bin:$PATH" GITHUB_REPOSITORY=burin-labs/harn GH_CALLS="$tmp/$name.calls" \
      GH_TOKEN=fixture-read FAKE_LIB="$root/scripts/lib" GREEN_WAIT_SECONDS=0 GREEN_POLL_SECONDS=0 \
      HEAD_SHA="$(git rev-parse HEAD)" SOURCE_SHA="$(git rev-parse HEAD)" CANDIDATE_RUN_ID=9001 \
      GITHUB_OUTPUT="$tmp/$name.outputs" "$@" bash -eu "$tmp/$step.sh" > "$tmp/$name.log" 2>&1
  ) || status=$?
  echo "$status" > "$tmp/$name.status"
}
plan() { run_step plan "$@"; }
producer() { run_step producer "$@"; }

output() {
  sed -n "s/^$2=//p" "$tmp/$1.outputs"
}

commit_version 0.10.142-dev "Start 0.10.142 development"
# A prerelease is refused by name, never passed as a no-op.
plan development
[[ "$(cat "$tmp/development.status")" != 0 && -z "$(output development tag)" ]] \
  || fail "a development source passed: $(cat "$tmp/development.log")"
grep -Fq 'not a stable release version' "$tmp/development.log" \
  || fail "the development refusal does not say why: $(cat "$tmp/development.log")"

commit_version 0.10.142 "Declare the next version"
head_sha="$(git -C "$repo" rev-parse HEAD)"
plan candidate
[[ "$(cat "$tmp/candidate.status")" == 0 && "$(output candidate tag)" == v0.10.142 ]] \
  || fail "the requested commit was not promoted: $(cat "$tmp/candidate.log") calls: $(cat "$tmp/candidate.calls")"
[[ "$(output candidate tag)" == v0.10.142 && "$(output candidate version)" == 0.10.142 &&
   "$(output candidate major_minor)" == 0.10 ]] \
  || fail "wrong release identity: $(cat "$tmp/candidate.outputs")"
grep -Fq 'matching-refs/heads/green' "$tmp/candidate.calls" || fail "the plan skipped the green check"
for green in ahead diverged absent bogus; do
  plan "green_$green" "FAKE_GREEN=$green"
  [[ "$(cat "$tmp/green_$green.status")" != 0 && -z "$(output "green_$green" tag)" ]] \
    || fail "a commit green does not contain ($green) was promoted"
done

# Falsifier: a dispatch for a commit declaring a published version is refused,
# whichever commit asks and wherever the tag points, and so is a lower one.
plan rerun "FAKE_TAG_SHA=$head_sha" FAKE_RELEASE=1 FAKE_LATEST=v0.10.142
[[ "$(cat "$tmp/rerun.status")" != 0 && -z "$(output rerun tag)" ]] \
  || fail "a published version was promoted again: $(cat "$tmp/rerun.log")"
grep -Fq 'v0.10.142 is already published' "$tmp/rerun.log" \
  || fail "the published refusal does not say why: $(cat "$tmp/rerun.log")"
! grep -Fq 'matching-refs/heads/green' "$tmp/rerun.calls" || fail "a published version waited on green"
plan published_elsewhere FAKE_TAG_SHA=1111111111111111111111111111111111111111 FAKE_RELEASE=1
[[ "$(cat "$tmp/published_elsewhere.status")" != 0 ]] \
  || fail "a version published from another commit was promoted"
plan lower FAKE_LATEST=v0.10.150
[[ "$(cat "$tmp/lower.status")" != 0 && -z "$(output lower tag)" ]] \
  || fail "a version below the latest release was promoted"
grep -Fq 'not above the latest published release v0.10.150' "$tmp/lower.log" \
  || fail "the lower refusal does not say why: $(cat "$tmp/lower.log")"
plan latest_unread FAKE_LATEST_FAIL=1
[[ "$(cat "$tmp/latest_unread.status")" != 0 ]] || fail "an unread latest release admitted a version"

# The producer step records the one settled attempt and manifest that publication
# must reproduce, and refuses a run that is anything but complete and successful.
producer identity
[[ "$(cat "$tmp/identity.status")" == 0 && "$(output identity expected_attempt)" == 1 &&
   "$(output identity expected_manifest_id)" == 78 &&
   "$(output identity expected_manifest_digest)" == "sha256:$(sha256_file_hex "$tmp/identity.calls.dir/manifest.zip")" ]] \
  || fail "the exact candidate was not recorded: $(cat "$tmp/identity.log")"
producer_refuses() {
  producer "$@"
  [[ "$(cat "$tmp/$1.status")" != 0 && ! -s "$tmp/$1.outputs" ]] || fail "$1 recorded a candidate to publish"
}
for conclusion in failure cancelled timed_out skipped; do
  producer_refuses "run_$conclusion" "FAKE_RUN_CONCLUSION=$conclusion"
done
producer_refuses run_in_progress FAKE_RUN_STATUS=in_progress FAKE_RUN_CONCLUSION=
producer_refuses run_rerun FAKE_RUN_ATTEMPT=2
producer_refuses run_other_source FAKE_RUN_SHA=1111111111111111111111111111111111111111
producer_refuses manifest_absent FAKE_MANIFEST=absent

# A tag at this commit with no release yet is a promotion that stopped before
# publishing; it is promoted again.
plan resume "FAKE_TAG_SHA=$head_sha"
[[ "$(output resume tag)" == v0.10.142 ]] || fail "a tag without a release was not resumed: $(cat "$tmp/resume.log") calls: $(cat "$tmp/resume.calls")"

# Negative control: the tag already names another commit.
plan conflict FAKE_TAG_SHA=1111111111111111111111111111111111111111
[[ "$(cat "$tmp/conflict.status")" != 0 ]] || fail "a tag at another commit was not refused"
grep -Fq "not the candidate commit $head_sha" "$tmp/conflict.log" \
  || fail "the tag conflict does not name the candidate: $(cat "$tmp/conflict.log")"

# A failed tag lookup is not an absent tag.
plan tag_lookup_failed FAKE_TAG_LOOKUP_FAIL=1
[[ "$(cat "$tmp/tag_lookup_failed.status")" != 0 ]] || fail "a failed tag lookup read as no tag"

# Main moved on, and the requested commit stays releasable. Historical candidates
# need not contain today's publication helpers: the controller owns those, and the
# candidate supplies only its version. An older commit may not skip any proof.
git clone --quiet --no-hardlinks "$repo" "$tmp/old-source"
rm -rf "$tmp/old-source/scripts"
commit_version 0.10.143 "Hand-declare a later version"
older=(SOURCE_DIRECTORY="$tmp/old-source" HEAD_SHA="$head_sha")
plan older_commit "${older[@]}"
[[ "$(cat "$tmp/older_commit.status")" == 0 && "$(output older_commit tag)" == v0.10.142 ]] \
  || fail "an older commit's unpublished version was refused: $(cat "$tmp/older_commit.log")"
plan older_commit_red "${older[@]}" FAKE_GREEN=ahead
[[ "$(cat "$tmp/older_commit_red.status")" != 0 ]] || fail "an older commit skipped the green check"
plan older_commit_lower "${older[@]}" FAKE_LATEST=v0.10.143
[[ "$(cat "$tmp/older_commit_lower.status")" != 0 ]] \
  || fail "an older commit published below the latest release"

# Main retired the version on purpose: its changelog records that, and promotion
# does not resurrect it. The record's absence is read, not assumed.
printf '# Changelog\n\n## v0.10.142 (never published)\n\n- Retired.\n\n## v0.10.141\n\n- Earlier.\n' > "$repo/CHANGELOG.md"
plan retired "${older[@]}"
[[ "$(cat "$tmp/retired.status")" != 0 && -z "$(output retired tag)" ]] \
  || fail "a retired version was resurrected: $(cat "$tmp/retired.log")"
grep -Fq 'retired as never published' "$tmp/retired.log" || fail 'retirement was not the refusal reason'
rm "$repo/CHANGELOG.md"
plan changelog_unread "${older[@]}"
[[ "$(cat "$tmp/changelog_unread.status")" != 0 ]] || fail "an unread changelog passed as not retired"

echo "release_promotion_plan_test: ok"
