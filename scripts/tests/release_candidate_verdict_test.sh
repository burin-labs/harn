#!/usr/bin/env bash
# Execute build-release-binaries.yml's real `Release candidate verdict` step.
# Promotion reads this verdict as the run's conclusion, so a candidate passes
# only when every required job succeeded.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
workflow="$root/.github/workflows/build-release-binaries.yml"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }
awk '/      - name: Require every candidate job to pass/{found=1} found && /        run: \|/{body=1;next} body && /^  [^ ]/{exit} body && /^      - /{exit} body{print substr($0,11)}' \
  "$workflow" > "$tmp/verdict.sh"
[[ -s "$tmp/verdict.sh" ]] || fail 'could not extract the aggregate verdict'

verdict() {
  env SETUP_RESULT="${3:-success}" BUILD_MODE="$1" RESULTS="$2" \
    bash "$tmp/verdict.sh" > "$tmp/result.log" 2>&1
}
with_result() {
  jq -c --arg job "$2" --arg result "$3" \
    'if $result == "missing" then del(.[$job]) else .[$job].result = $result end' <<< "$1"
}

required=(setup source-security source-ci prepare_cli_aot build collect_candidate_manifest
  release-residual-audit release-smoke native-qualification)
# The verdict can judge only jobs it waits for, so its `needs` is this list.
needs="$(awk '/^  candidate-verdict:/{found=1} found && /^    needs:/{print; exit}' "$workflow" \
  | sed 's/.*\[//; s/\].*//; s/,//g')"
[[ "$needs" == "${required[*]}" ]] || fail "the verdict waits for '$needs', not '${required[*]}'"

results="$(printf '%s\n' "${required[@]}" \
  | jq -Rn '[inputs | {(.):{result:"success"}}] | add | .setup.outputs.should_build_binaries = "true"')"
verdict candidate "$results" || fail "a fully successful candidate was refused: $(cat "$tmp/result.log")"
for job in "${required[@]}"; do
  for result in failure cancelled skipped missing; do
    if verdict candidate "$(with_result "$results" "$job" "$result")"; then
      fail "a candidate passed with $job $result"
    fi
    grep -Fq 'A candidate job did not succeed' "$tmp/result.log" \
      || fail "$job $result was refused for another reason: $(cat "$tmp/result.log")"
  done
done
for result in failure cancelled skipped ''; do
  for mode in candidate none; do
    if env SETUP_RESULT="$result" BUILD_MODE="$mode" RESULTS="$results" \
      bash "$tmp/verdict.sh" > "$tmp/result.log" 2>&1; then
      fail "a $mode run passed with setup ${result:-missing}"
    fi
  done
done

# Outside a candidate, a selected build must still succeed; candidate-only jobs
# are skipped there.
build_results='{"setup":{"result":"success","outputs":{"should_build_binaries":"true"}},"source-security":{"result":"skipped"},"source-ci":{"result":"success"},"prepare_cli_aot":{"result":"success"},"build":{"result":"success"}}'
for mode in benchmark warm none; do
  verdict "$mode" "$build_results" || fail "a successful $mode build was refused: $(cat "$tmp/result.log")"
  for job in source-ci prepare_cli_aot build; do
    for result in failure cancelled skipped missing; do
      if verdict "$mode" "$(with_result "$build_results" "$job" "$result")"; then
        fail "accepted selected $mode with $result $job"
      fi
      grep -Fq 'A selected release build did not succeed' "$tmp/result.log" \
        || fail "$mode $job $result was refused for another reason: $(cat "$tmp/result.log")"
    done
  done
  for selection in 'del(.setup.outputs.should_build_binaries)' '.setup.outputs.should_build_binaries = "invalid"'; do
    if verdict "$mode" "$(jq -c "$selection" <<< "$build_results")"; then
      fail "accepted unmeasured $mode selection: $selection"
    fi
  done
done
# Pull requests, merge groups and unselected warms build nothing.
unselected="$(jq -c '.setup.outputs.should_build_binaries = "false" |
  .["source-ci"].result = "skipped" | .prepare_cli_aot.result = "skipped" | .build.result = "skipped"' <<< "$build_results")"
for mode in warm none; do
  verdict "$mode" "$unselected" || fail "an unselected $mode run was refused: $(cat "$tmp/result.log")"
done
echo 'release_candidate_verdict_test: ok'
