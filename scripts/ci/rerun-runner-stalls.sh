#!/usr/bin/env bash
# Re-runs, once, the jobs of a failed CI run whose hang watchdog found the runner's WindowServer frozen (the `runner`
# verdict in their test outcomes, scripts/ci/test-outcomes/README.md): a runner problem, not a test's, which a re-run on
# another runner passes. Only a first attempt is re-run, so a job that stalls again stays failed for a person to judge,
# and no test failure is ever re-run: a run with other failed jobs re-runs only the stalled one.
# Usage: rerun-runner-stalls.sh <run id> <attempt> [--dry-run]   (gh's login, GH_REPO; the rerun-runner-stalls workflow)
#        rerun-runner-stalls.sh decide <jobs.json> <current attempt> <attempt> <outcomes dir> <run id> <newest run id>
# `decide` prints the decision as JSON, {action: "none"|"job"|"failed", job_id, jobs, reason}, from the attempt's jobs
# (the API's `actions/runs/<id>/attempts/<n>/jobs`), the outcomes of its watched jobs (<outcomes dir>/<job>.jsonl) and
# the newest CI run of the same branch and event: CI's concurrency group cancels a run in progress when another starts,
# so re-running a run that a newer one superseded would cancel the newer.
set -euo pipefail

# The jobs whose watchdog records a verdict.
WATCHED='["sapphire-acceptance", "sapphire-ui"]'
# A job that fails only because one of them did; re-run with them, never a reason not to.
FOLLOWERS='["sapphire"]'

decide() {
	local jobs=$1 current=$2 attempt=$3 outcomes=$4 run=$5 newest=$6 stalled='[]' job
	for job in $(jq -r --argjson watched "$WATCHED" '.jobs[] | select(.conclusion == "failure" and (.name | IN($watched[]))) | .name' "$jobs"); do
		if [ -f "$outcomes/$job.jsonl" ] && jq -e -s 'any(.[]; .watchdog == "runner")' "$outcomes/$job.jsonl" >/dev/null; then
			stalled=$(jq -c --arg job "$job" '. + [$job]' <<<"$stalled")
		fi
	done
	jq -c --argjson stalled "$stalled" --argjson followers "$FOLLOWERS" --argjson current "$current" --argjson attempt "$attempt" \
		--arg run "$run" --arg newest "$newest" '
		# Cancelled or timed out counts too: a job its limit killed may have hung for itself, and --failed would re-run it.
		[.jobs[] | select(.conclusion | IN("success", "skipped") | not)] as $failed
		| [$failed[] | select(.name | IN($stalled[]))] as $runner
		| [$failed[] | select((.name | IN($stalled[])) or (.name | IN($followers[])) | not) | .name] as $others
		| if $attempt != 1 then {action: "none", reason: "attempt \($attempt): only a first attempt is re-run"}
		elif ($runner | length) == 0 then {action: "none", reason: "no failed job found its runner'"'"'s WindowServer frozen"}
		elif ($others | length) == 0 then {action: "failed", jobs: ($runner | map(.name)), reason: "every failed job is a runner stall"}
		else {action: "job", job_id: $runner[0].id, jobs: [$runner[0].name],
			reason: ("a runner stall, beside failed jobs that are not: \($others | join(", "))"
				+ (if ($runner | length) > 1 then "; not re-run: \($runner[1:] | map(.name) | join(", ")) (one job at a time)" else "" end))}
		end
		| if .action != "none" and $current != $attempt
			then {action: "none", reason: "would re-run \(.jobs | join(", ")) (\(.reason)), but the run is already at attempt \($current)"}
		elif .action != "none" and $newest != $run
			then {action: "none", reason: "would re-run \(.jobs | join(", ")) (\(.reason)), but a newer run of its branch, \($newest), superseded it"}
			else . end' "$jobs"
}

if [ "${1:-}" = decide ]; then
	shift
	decide "$@"
	exit
fi

run=$1 attempt=$2 dry_run=${3:-}
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
gh api "repos/{owner}/{repo}/actions/runs/$run/attempts/$attempt/jobs?per_page=100" >"$scratch/jobs.json"
gh api "repos/{owner}/{repo}/actions/runs/$run" >"$scratch/run.json"
current=$(jq .run_attempt "$scratch/run.json")
newest=$(gh api "repos/{owner}/{repo}/actions/workflows/$(jq .workflow_id "$scratch/run.json")/runs" -X GET \
	-f branch="$(jq -r .head_branch "$scratch/run.json")" -f event="$(jq -r .event "$scratch/run.json")" -f per_page=1 --jq '.workflow_runs[0].id')
mkdir -p "$scratch/outcomes"
for job in $(jq -r --argjson watched "$WATCHED" '.jobs[] | select(.conclusion == "failure" and (.name | IN($watched[]))) | .name' "$scratch/jobs.json"); do
	if gh run download "$run" -n "test-outcomes-$job-attempt-$attempt" -D "$scratch/$job" >/dev/null 2>&1; then
		mv "$scratch/$job/outcomes.jsonl" "$scratch/outcomes/$job.jsonl"
	else
		echo "rerun-runner-stalls: $job's outcomes (test-outcomes-$job-attempt-$attempt) couldn't be downloaded; it's not re-run"
	fi
done
decision=$(decide "$scratch/jobs.json" "$current" "$attempt" "$scratch/outcomes" "$run" "$newest")
action=$(jq -r .action <<<"$decision")
summary="Run $run, attempt $attempt: $(jq -r 'if .action == "none" then "nothing re-run" else "re-ran \(.jobs | join(", "))" end + " (\(.reason))"' <<<"$decision")"
if [ "$action" != none ] && [ "$dry_run" = --dry-run ]; then summary="(dry run, nothing re-run) $summary"; fi
echo "$summary"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then echo "$summary" >>"$GITHUB_STEP_SUMMARY"; fi
[ "$dry_run" = --dry-run ] && exit 0
case $action in
job) gh run rerun "$run" --job "$(jq -r .job_id <<<"$decision")" ;;
failed) gh run rerun "$run" --failed ;;
esac
