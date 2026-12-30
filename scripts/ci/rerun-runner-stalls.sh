#!/usr/bin/env bash
# Re-runs the jobs of a failed CI run that failed for their runner, not for a test, so that nobody has to judge and
# re-run them by hand:
# - a runner stall: the hang watchdog found the runner's WindowServer frozen (the `runner` verdict in the job's test
#   outcomes, scripts/ci/test-outcomes/README.md), which a re-run on another runner passes. Only on a first attempt, so
#   a job that stalls again stays failed for a person to judge.
# - no runner: GitHub found no machine for the job and cancelled it after 15 minutes, before a single step, saying so
#   in its annotation ("The job was not acquired by Runner of type hosted even after multiple attempts"). It tested
#   nothing; up to RETRIES re-runs. A superseded run's jobs are cancelled before a step too, but without that
#   annotation.
# No test failure is ever re-run: a run with other failed jobs re-runs only these. A starved job is re-run one per pass,
# never two at once: two of the run's macOS jobs waiting side by side were starved again where one alone got a machine.
# The next pass is the one the re-run's own completion triggers.
# Usage: rerun-runner-stalls.sh <run id> <attempt> [--dry-run]   (gh's login, GH_REPO; the rerun-runner-stalls workflow)
#        rerun-runner-stalls.sh decide <jobs.json> <current attempt> <attempt> <outcomes dir> <run id> <newest run id>
#                                      <starved.json>
# `decide` prints the decision as JSON, {action: "none"|"job"|"failed", job_id, jobs, reason}, from the attempt's jobs
# (the API's `actions/runs/<id>/attempts/<n>/jobs`), the outcomes of its watched jobs (<outcomes dir>/<job>.jsonl), the
# newest CI run of the same branch and event (CI's concurrency group cancels a run in progress when another starts, so
# re-running a run that a newer one superseded would cancel the newer), and <starved.json>: for each job whose attempts
# since it last ran went without a runner, how many did ({"<job>": <count>}).
set -euo pipefail

# The jobs whose watchdog records a verdict.
WATCHED='["macos-app-acceptance", "macos-app-ui"]'
# A job that fails only because one of them did; re-run with them, never a reason not to.
FOLLOWERS='["macos-app"]'
# The job the other macOS jobs need: re-run first, since they wait for it.
FIRST=macos-app-build
# How many times a job left without a runner is re-run. Not fewer: over 460 runs a third re-run got a machine about half
# the time, and the few fourth and fifth ones tried did no worse; a futile one costs only time in the queue.
RETRIES=6
NO_RUNNER='not acquired by Runner'

decide() {
	local jobs=$1 current=$2 attempt=$3 outcomes=$4 run=$5 newest=$6 starved=$7 stalled='[]' job
	for job in $(jq -r --argjson watched "$WATCHED" '.jobs[] | select(.conclusion == "failure" and (.name | IN($watched[]))) | .name' "$jobs"); do
		if [ -f "$outcomes/$job.jsonl" ] && jq -e -s 'any(.[]; .watchdog == "runner")' "$outcomes/$job.jsonl" >/dev/null; then
			stalled=$(jq -c --arg job "$job" '. + [$job]' <<<"$stalled")
		fi
	done
	jq -c --argjson stalled "$stalled" --argjson followers "$FOLLOWERS" --argjson current "$current" --argjson attempt "$attempt" \
		--arg run "$run" --arg newest "$newest" --slurpfile starved "$starved" --arg first "$FIRST" --argjson retries "$RETRIES" '
		$starved[0] as $count
		# Cancelled or timed out counts too: a job its limit killed may have hung for itself, and --failed would re-run it.
		| [.jobs[] | select(.conclusion | IN("success", "skipped") | not)] as $failed
		| (if $attempt == 1 then $stalled else [] end) as $stalls
		| [$failed[] | select(.name | IN($stalls[]))] as $runner
		| [$failed[] | select(.conclusion == "cancelled" and ($count[.name] // 0) > 0)] as $unrun
		| [$unrun[] | select($count[.name] <= $retries)] as $retry
		| [$unrun[] | select($count[.name] > $retries) | .name] as $spent
		| [$failed[] | select((.name | IN($stalls[])) or (.name | IN($followers[])) or (.name | IN($retry | map(.name)[])) | not) | .name] as $others
		# A stall first: it has a first attempt only. A stall and a build without a runner never meet, since a stalled job
		# ran after the build.
		| ($runner + [$retry[] | select(.name == $first)] + [$retry[] | select(.name != $first)]) as $queue
		| [$queue[1:][] | select(.name | IN($stalls[])) | .name] as $stay
		| [$queue[1:][] | select(.name | IN($stalls[]) | not) | .name] as $next
		| (if ($spent | length) > 0 then "; given up: \($spent | join(", ")) (no runner \($retries + 1) times)" else "" end) as $given_up
		| def why($job): if ($job.name | IN($stalls[])) then "a runner stall"
			else "no runner, \($count[$job.name]) time\(if $count[$job.name] > 1 then "s" else "" end)" end;
		if ($queue | length) == 0 then
			{action: "none", reason: ((if $attempt == 1 then "no failed job stalled on its runner or went without one"
				else "attempt \($attempt): no failed job went without a runner (a stall is re-run on a first attempt only)" end) + $given_up)}
		elif ($retry | length) == 0 and ($others | length) == 0 then {action: "failed", jobs: ($runner | map(.name)), reason: "every failed job is a runner stall"}
		else {action: "job", job_id: $queue[0].id, jobs: [$queue[0].name],
			reason: (why($queue[0])
				+ (if ($others | length) > 0 then ", beside failed jobs that are not: \($others | join(", "))" else "" end)
				+ (if ($stay | length) > 0 then "; not re-run: \($stay | join(", ")), whose stall stays failed for a person (one job at a time, and a stall is re-run on a first attempt only)" else "" end)
				+ (if ($next | length) > 0 then "; left for the next pass: \($next | join(", ")) (one job at a time)" else "" end)
				+ $given_up)}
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
attempt_jobs() {
	[ -f "$scratch/jobs-$1.json" ] || gh api "repos/{owner}/{repo}/actions/runs/$run/attempts/$1/jobs?per_page=100" >"$scratch/jobs-$1.json"
	echo "$scratch/jobs-$1.json"
}
jobs=$(attempt_jobs "$attempt")
gh api "repos/{owner}/{repo}/actions/runs/$run" >"$scratch/run.json"
current=$(jq .run_attempt "$scratch/run.json")
newest=$(gh api "repos/{owner}/{repo}/actions/workflows/$(jq .workflow_id "$scratch/run.json")/runs" -X GET \
	-f branch="$(jq -r .head_branch "$scratch/run.json")" -f event="$(jq -r .event "$scratch/run.json")" -f per_page=1 --jq '.workflow_runs[0].id')
mkdir -p "$scratch/outcomes"
for job in $(jq -r --argjson watched "$WATCHED" '.jobs[] | select(.conclusion == "failure" and (.name | IN($watched[]))) | .name' "$jobs"); do
	if gh run download "$run" -n "test-outcomes-$job-attempt-$attempt" -D "$scratch/$job" >/dev/null 2>&1; then
		mv "$scratch/$job/outcomes.jsonl" "$scratch/outcomes/$job.jsonl"
	else
		echo "rerun-runner-stalls: $job's outcomes (test-outcomes-$job-attempt-$attempt) couldn't be downloaded; it's not re-run"
	fi
done
# A cancelled job's attempts without a runner, back to the one where it last ran. A job not re-run in an attempt is
# copied into it without its runner (null) or its annotation, so the walk passes over copies to the attempt that ran it;
# a job GitHub found no machine for has the runner "", and the annotation says why.
echo '{}' >"$scratch/starved.json"
for job in $(jq -r '.jobs[] | select(.conclusion == "cancelled" and (.steps | length) == 0) | .name' "$jobs"); do
	count=0
	for ((k = attempt; k >= 1; k--)); do
		instance=$(jq -c --arg job "$job" '.jobs[] | select(.name == $job)' "$(attempt_jobs "$k")")
		[ -n "$instance" ] || break
		runner=$(jq -r '.runner_name' <<<"$instance")
		[ "$runner" = null ] && continue
		[ -z "$runner" ] || break
		annotated=$(gh api "repos/{owner}/{repo}/check-runs/$(jq .id <<<"$instance")/annotations" \
			--jq "any(.[]; .message | contains(\"$NO_RUNNER\"))")
		[ "$annotated" = true ] || break
		count=$((count + 1))
	done
	if [ "$count" -gt 0 ]; then
		jq --arg job "$job" --argjson count "$count" '. + {($job): $count}' "$scratch/starved.json" >"$scratch/starved.next"
		mv "$scratch/starved.next" "$scratch/starved.json"
	fi
done
decision=$(decide "$jobs" "$current" "$attempt" "$scratch/outcomes" "$run" "$newest" "$scratch/starved.json")
action=$(jq -r .action <<<"$decision")
summary="Run $run, attempt $attempt: $(jq -r 'if .action == "none" then "nothing re-run" else "re-ran \(.jobs | join(", "))" end + " (\(.reason))"' <<<"$decision")"
if [ "$action" != none ]; then
	# Whether the re-run waits beside another run's macOS jobs, for the tally to tell a contended retry from a lone one.
	busy=$(for status in queued in_progress; do
		gh api "repos/{owner}/{repo}/actions/runs?status=$status&per_page=100" --jq ".workflow_runs[] | select(.id != $run) | .id"
	done | while read -r other; do
		gh api "repos/{owner}/{repo}/actions/runs/$other/jobs?filter=latest&per_page=100" --jq \
			'if any(.jobs[]; (.status | IN("queued", "in_progress")) and any(.labels[]; startswith("macos") or startswith("xcode"))) then "x" else empty end' |
			grep -q x && echo "$other"
	done | paste -sd, - | sed 's/,/, /g' || true)
	[ -n "$busy" ] && summary="$summary; other runs had macOS jobs queued or running meanwhile: $busy"
fi
if [ "$action" != none ] && [ "$dry_run" = --dry-run ]; then summary="(dry run, nothing re-run) $summary"; fi
echo "$summary"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then echo "$summary" >>"$GITHUB_STEP_SUMMARY"; fi
[ "$dry_run" = --dry-run ] && exit 0
case $action in
job) gh run rerun "$run" --job "$(jq -r .job_id <<<"$decision")" ;;
failed) gh run rerun "$run" --failed ;;
esac
