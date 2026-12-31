#!/usr/bin/env bash
# Run the actual planner against named API observations. No
# candidate is built, published, dispatched or retired by this fixture.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT
mkdir -p "$fixture/bin" "$fixture/workspace"
printf '[workspace.package]\nversion = "1.2.4"\n' > "$fixture/workspace/Cargo.toml"
export RETIRE_SOURCE_SHA=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
export RETIRE_PRODUCER_RUN=3 RETIRE_RELEASE_PR=2 RETIRE_SOURCE_CI_RUN=11
export GITHUB_REPOSITORY=example/harn GH_TOKEN=fixture
export FIXTURE_ROOT="$fixture" HARN_RELEASE_ROOT="$fixture/workspace" PUBLISHED_TAG=v1.2.3
export PATH="$fixture/bin:$PATH"
source "$root/scripts/lib/full_suite_jobs.sh"
FULL_SUITE_JOBS="$(printf '%s\n' "${RELEASE_FULL_SUITE_JOBS[@]}")"
export FULL_SUITE_JOBS

cat > "$fixture/bin/git" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$*" in
  'status --porcelain --untracked-files=normal'|'fetch --quiet origin main') exit 0 ;;
  'show origin/main:Cargo.toml') printf '[workspace.package]\nversion = "1.2.4"\n'; exit 0 ;;
  'rev-parse HEAD') printf '%s\n' "$RETIRE_SOURCE_SHA"; exit 0 ;;
  'ls-remote --refs origin refs/heads/main '* )
    printf '%040d\trefs/heads/main\n' 1
    printf '%s\trefs/heads/release-attempt/v1.2.4/%s\n' "$RETIRE_SOURCE_SHA" "$RETIRE_SOURCE_SHA"
    [[ "${MUTATION:-}" != conflicting_attempt ]] || printf '%040d\trefs/heads/release-attempt/v1.2.4/%040d\n' 2 2
    [[ "${MUTATION:-}" != misnamed_attempt ]] || printf '%040d\trefs/heads/release-attempt/v1.2.4/%040d\n' 2 3
    case "${MUTATION:-}" in
      closed_attempt|merged_closed_attempt|foreign_closed_attempt)
        printf '%s\trefs/heads/release-attempt/v1.2.4/%s\n' "$(printf 'c%.0s' {1..40})" "$(printf 'c%.0s' {1..40})" ;;
    esac
    exit 0 ;;
esac
[[ "$*" == 'ls-remote --tags origin' ]] || exit 2
[[ "${MUTATION:-}" != tags_unreadable ]] || exit 1
[[ "${MUTATION:-}" == known_tag_absent ]] || printf '%040d\trefs/tags/v1.2.3\n' 1
if [[ "${MUTATION:-}" == tag_present || (-e "$FIXTURE_ROOT/prepared" && "${ALLOW_OPEN:-}" != 1) ]]; then
  printf '%040d\trefs/tags/v1.2.4\n' 2
fi
exit 0
EOF
cat > "$fixture/bin/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
if [[ "$1 $2" == 'release view' ]]; then
  printf '%s\n' '{"tagName":"v1.2.3","isDraft":false,"isPrerelease":false,"publishedAt":"2026-10-03T00:00:00Z"}'
  exit 0
fi
if [[ "$1 $2" == 'pr list' ]]; then exit 0; fi
if [[ "$1 $2" == 'pr create' ]]; then
  while [[ "$1" != --body-file ]]; do shift; done
  cp "$2" "$FIXTURE_ROOT/opened-body"
  printf 'https://github.com/example/harn/pull/12\n'
  exit 0
fi
if [[ "$1 $2" == 'pr edit' ]]; then exit 0; fi
[[ "$1" == api ]] || exit 2
# Main CI retries a first-attempt failure once, so the persistent failure is attempt 2.
CI_ATTEMPT=2; [[ "${MUTATION:-}" != ci_first_attempt_failure ]] || CI_ATTEMPT=1
export CI_ATTEMPT
for arg in "$@"; do [[ "$arg" != repos/* ]] || endpoint="$arg"; done
case "${endpoint:?}" in
  */pulls\?state=closed\&head=example:release/v1.2.4\&*)
    jq -n --arg mutation "${MUTATION:-}" '
      [[{number:1,state:"closed",merged_at:null,base:{ref:"main",repo:{full_name:"example/harn"}},
        head:{sha:("c"*40),ref:"release/v1.2.4",repo:{full_name:"example/harn"}}}] |
       if $mutation == "merged_closed_attempt" then .[0].merged_at="2026-10-04"
       elif $mutation == "foreign_closed_attempt" then .[0].head.repo.full_name="foreign/harn"
       else . end]' ;;
  */pulls/2)
    source="$RETIRE_SOURCE_SHA"; [[ "${MUTATION:-}" != wrong_pr_merge ]] || source=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
    jq -n --arg source "$source" --arg head "$RETIRE_SOURCE_SHA" '
      {number:2,state:"closed",merged:true,merged_at:"2026-10-04",merge_commit_sha:$source,
       base:{ref:"main",repo:{full_name:"example/harn"}},head:{sha:$head,repo:{full_name:"example/harn"}}}' ;;
  */git/matching-refs/heads/green) jq -n --arg source "$RETIRE_SOURCE_SHA" '[{ref:"refs/heads/green",object:{sha:$source}}]' ;;
  */compare/*\?per_page=1) echo '{"status":"identical"}' ;;
  */compare/*) jq -n --arg source "$RETIRE_SOURCE_SHA" '{status:"ahead",merge_base_commit:{sha:$source}}' ;;
  */contents/Cargo.toml\?*)
    [[ "${MUTATION:-}" != source_version_mismatch ]] || { printf '[workspace.package]\nversion = "1.2.5"\n'; exit 0; }
    printf '[workspace.package]\nversion = "1.2.4"\n' ;;
  */actions/runs/3)
    sha="$RETIRE_SOURCE_SHA"; [[ "${MUTATION:-}" != producer_wrong_source ]] || sha=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
    conclusion=failure
    case "${MUTATION:-}" in
      producer_success|ci_success_missing_family) conclusion=success ;;
      producer_cancelled) conclusion=cancelled ;;
      producer_pending) conclusion=null ;;
    esac
    jq -n --arg sha "$sha" --arg conclusion "$conclusion" '{id:3,repository:{id:1,full_name:"example/harn"},head_repository:{id:1,full_name:"example/harn"},
      path:".github/workflows/build-release-binaries.yml",event:"workflow_dispatch",head_branch:"main",display_title:"Build release binaries [source-candidate]",status:"completed",conclusion:$conclusion,head_sha:$sha,run_attempt:1} |
      if $conclusion == "null" then .status="in_progress" | .conclusion=null else . end |
      if $ENV.MUTATION == "producer_warm_run" then .display_title="Build release binaries [warm]" else . end' ;;
  */actions/runs/11)
    jq -n --arg sha "$RETIRE_SOURCE_SHA" --arg mutation "${MUTATION:-}" '
      {id:11,repository:{full_name:"example/harn"},head_repository:{full_name:"example/harn"},
       path:".github/workflows/ci.yml",event:"push",head_branch:"main",status:"completed",
       conclusion:"failure",head_sha:$sha,run_attempt:($ENV.CI_ATTEMPT|tonumber)} |
      if $mutation == "ci_success" or $mutation == "ci_success_producer_failed" or
        $mutation == "ci_success_missing_family" then .conclusion="success"
      elif $mutation == "ci_cancelled" then .conclusion="cancelled"
      elif $mutation == "ci_wrong_source" then .head_sha=("b"*40)
      elif $mutation == "ci_foreign_workflow" then .path=".github/workflows/foreign.yml"
      elif $mutation == "ci_foreign_repo" then .head_repository.full_name="foreign/harn"
      elif $mutation == "ci_pending" then .status="in_progress" | .conclusion=null
      elif $mutation == "ci_pr_event" then .event="pull_request"
      else . end' ;;
  */actions/runs/3/jobs\?*|*/actions/runs/11/jobs\?*)
    id="${endpoint#*/actions/runs/}"; id="${id%%/*}"
    jq -n --argjson id "$id" --arg mutation "${MUTATION:-}" '
      [{total_count:2,jobs:[{id:($id*100),run_id:$id,run_attempt:(if $id == 11 then ($ENV.CI_ATTEMPT|tonumber) else 1 end),name:"Owning check",
        status:"completed",conclusion:"failure"},{id:($id*100+1),run_id:$id,run_attempt:(if $id == 11 then ($ENV.CI_ATTEMPT|tonumber) else 1 end),
        name:"Derived verdict",status:"completed",conclusion:"failure"}]}] |
      if $mutation == "empty_jobs" then .[0]={total_count:0,jobs:[]}
      elif $mutation == "partial_jobs" then .[0].total_count=3
      elif $mutation == "pending_jobs" then .[0].jobs[0].status="queued" | .[0].jobs[0].conclusion=null
      elif $mutation == "zero_failures" then .[0].jobs[].conclusion="success"
      elif $mutation == "foreign_job_run" then .[0].jobs[0].run_id=99
      elif $mutation == "replaced_job_attempt" then .[0].jobs[0].run_attempt=3
      elif $mutation == "duplicate_jobs" then .[0].jobs[1].id=.[0].jobs[0].id
      elif $mutation == "aggregate_only_failure" then .[0].jobs[0].name="CI status" | .[0].jobs[1].name="Release candidate verdict"
      elif $id == 11 and ($mutation == "ci_success" or $mutation == "ci_success_producer_failed" or
        $mutation == "ci_success_missing_family") then
        ($ENV.FULL_SUITE_JOBS | split("\n") | map(select(length > 0))) as $names |
        [{total_count:($names|length),jobs:[$names | to_entries[] | {id:(1100+.key),run_id:11,run_attempt:($ENV.CI_ATTEMPT|tonumber),
          name:.value,status:"completed",conclusion:"success"}]}] |
        if $mutation == "ci_success_missing_family" then
          .[0].jobs |= map(if .name == "Windows cross-compile check" then .conclusion="skipped" else . end)
        else . end
      else . end' ;;
  */releases\?*)
    [[ "${MUTATION:-}" != release_unreadable ]] || exit 1
    [[ "${MUTATION:-}" != empty_releases ]] || { printf '[[]]\n'; exit 0; }
    jq -n '[ [{id:1,tag_name:"v1.2.3",draft:false,prerelease:false,published_at:"2026-10-03"}] ]' |
      if [[ "${MUTATION:-}" == release_present ]]; then
        jq '.[0] += [{id:2,tag_name:"v1.2.4",draft:true}]'
      else cat; fi ;;
  */actions/workflows/*/runs\?*)
    path="${endpoint#*/actions/workflows/}"; path="${path%%/*}"
    if [[ "$endpoint" == *'?per_page=1' ]]; then
      [[ "${MUTATION:-}" != empty_publishers ]] || { printf '{"total_count":0,"workflow_runs":[]}\n'; exit 0; }
      jq -n --arg path "$path" '{total_count:10000,workflow_runs:[{id:1,repository:{full_name:"example/harn"},path:(".github/workflows/"+$path),status:"completed"}]}'
      exit 0
    fi
    status="${endpoint#*status=}"; status="${status%%&*}"; count=0
    [[ "${MUTATION:-}" != live_publisher ]] || count=1
    [[ "${MUTATION:-}" != partial_publishers ]] || count=2
    [[ "${MUTATION:-}" != empty_publishers ]] || { printf '[{"total_count":0,"workflow_runs":[]}]\n'; exit 0; }
    jq -n --arg path "$path" --arg status "$status" --argjson count "$count" '
      [{total_count:$count,workflow_runs:(if $count == 0 then [] else [{id:1,repository:{full_name:"example/harn"},
       path:(".github/workflows/"+$path),status:$status,conclusion:null}] end)}]' ;;
  *) echo "unexpected endpoint" >&2; exit 2 ;;
esac
EOF
chmod +x "$fixture/bin/gh" "$fixture/bin/git"
export GITHUB_OUTPUT="$fixture/output"
plan() { bash "$root/scripts/plan_development_bump.sh"; }
# A source that can never promote retires whatever its producer concluded.
for accepted in '' producer_success producer_cancelled ci_success_missing_family closed_attempt; do
  : > "$GITHUB_OUTPUT"
  MUTATION="$accepted" plan > "$fixture/producer-valid-$accepted.log" 2>&1 || {
    cat "$fixture/producer-valid-$accepted.log" >&2; echo "FAIL: unpromotable source refused: ${accepted:-default}" >&2; exit 1;
  }
  grep -Fxq required=true "$GITHUB_OUTPUT"
  grep -Fxq version=1.2.5 "$GITHUB_OUTPUT"
  grep -Fxq reason=failed_unpublished_identity_retired "$GITHUB_OUTPUT"
  grep -Fxq published_tag=v1.2.3 "$GITHUB_OUTPUT"
done
grep -Fq '"reason":"source_ci_failed"' "$fixture/producer-valid-producer_success.log"
grep -Fq '"reason":"source_ci_not_full_suite"' "$fixture/producer-valid-ci_success_missing_family.log"
grep -Fq '"missing_full_suite_jobs":["Windows cross-compile check"]' "$fixture/producer-valid-ci_success_missing_family.log"
# A promotable source (green full suite, with any producer outcome) and every
# unmeasured observation refuse.
for mutation in ci_success ci_success_producer_failed ci_cancelled ci_first_attempt_failure producer_pending \
  producer_warm_run producer_wrong_source ci_wrong_source ci_foreign_workflow \
  ci_foreign_repo ci_pending ci_pr_event empty_jobs partial_jobs pending_jobs zero_failures \
  foreign_job_run replaced_job_attempt duplicate_jobs aggregate_only_failure \
  tags_unreadable known_tag_absent tag_present conflicting_attempt misnamed_attempt merged_closed_attempt foreign_closed_attempt release_unreadable empty_releases \
  release_present live_publisher partial_publishers empty_publishers wrong_pr_merge source_version_mismatch; do
  : > "$GITHUB_OUTPUT"
  if MUTATION="$mutation" plan > "$fixture/producer-$mutation.log" 2>&1; then
    echo "FAIL: producer retirement accepted $mutation" >&2; exit 1
  fi
  [[ ! -s "$GITHUB_OUTPUT" ]] || { echo "FAIL: producer emitted authority for $mutation" >&2; exit 1; }
done
# Every request field is required together; a partial request has no authority.
for field in RETIRE_SOURCE_SHA RETIRE_PRODUCER_RUN RETIRE_RELEASE_PR RETIRE_SOURCE_CI_RUN; do
  : > "$GITHUB_OUTPUT"
  if (export "$field="; plan) > "$fixture/partial-$field.log" 2>&1; then
    echo "FAIL: retirement request without $field authorized" >&2; exit 1
  fi
  grep -Fq 'incomplete unpublished retirement request' "$fixture/partial-$field.log" || {
    echo "FAIL: missing $field refused for another reason" >&2; exit 1;
  }
  [[ ! -s "$GITHUB_OUTPUT" ]] || { echo "FAIL: partial request without $field emitted authority" >&2; exit 1; }
done

# Reach the actual opener, then change authoritative publication state during
# preparation. Its second read must refuse before signing a branch or opening
# a PR. The mocks never execute a compiler or contact a service.
cat > "$fixture/bin/harn" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
case "$*" in
  *'/release_metadata.harn -- current '*) sed -n 's/^version = "\([^"]*\)"/\1/p' "$HARN_RELEASE_ROOT/Cargo.toml" ;;
  *'/release_metadata.harn -- development-target '*) printf '1.2.5\n' ;;
  *'/release_metadata.harn -- retire '*)
    printf '[workspace.package]\nversion = "1.2.5"\n' > "$HARN_RELEASE_ROOT/Cargo.toml"
    touch "$FIXTURE_ROOT/prepared" ;;
  *'/sync_protocol_fixture_runtime_versions.harn '*|*'/sync_grammar_fitness_receipt.harn'|'dump-protocol-artifacts') ;;
  *'/bump-driver/publish_branch_commit.harn') touch "$FIXTURE_ROOT/branch_published" ;;
  *) touch "$FIXTURE_ROOT/unexpected_mutation"; exit 2 ;;
esac
EOF
cat > "$fixture/bin/cargo" <<'EOF'
#!/usr/bin/env bash
[[ "$*" == 'metadata --format-version=1' || "$*" == 'metadata --format-version=1 --locked' ]]
EOF
chmod +x "$fixture/bin/harn" "$fixture/bin/cargo"
if HARN_BIN="$fixture/bin/harn" EXPECTED_DEVELOPMENT_VERSION=1.2.5 RELEASE_PUBLISHED_VERSION=v1.2.3 \
  bash "$root/scripts/open_development_bump.sh" > "$fixture/action-boundary.log" 2>&1; then
  echo 'FAIL: opener accepted publication that appeared during preparation' >&2; exit 1
fi
[[ -e "$fixture/prepared" && ! -e "$fixture/unexpected_mutation" ]] || {
  cat "$fixture/action-boundary.log" >&2; echo 'FAIL: did not reach safe action-boundary refusal' >&2; exit 1;
}
rm "$fixture/prepared"
printf '[workspace.package]\nversion = "1.2.4"\n' > "$fixture/workspace/Cargo.toml"
ALLOW_OPEN=1 HARN_BIN="$fixture/bin/harn" EXPECTED_DEVELOPMENT_VERSION=1.2.5 RELEASE_PUBLISHED_VERSION=v1.2.3 \
  bash "$root/scripts/open_development_bump.sh" > "$fixture/producer-open.log" 2>&1
[[ -e "$fixture/branch_published" && -s "$fixture/opened-body" ]]
grep -Fq 'Source aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa can never promote: main CI 11' "$fixture/opened-body"
grep -Fxq pr_url=https://github.com/example/harn/pull/12 "$GITHUB_OUTPUT"
echo 'Unpublished retirement: unpromotable sources advance through the actual planner; promotable sources and false authorities refuse; the actual opener rechecks publication after preparation.'
