#!/usr/bin/env bash
# Checks rerun-runner-stalls.sh's decisions: a wrong re-run would hide a test failure behind a green attempt, so only a
# first attempt's runner stalls and the jobs GitHub found no runner for are re-run, never a job that failed for a reason
# of its own, and a job without a runner one at a time.
set -euo pipefail
here=$(dirname "$0")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
failures=0

# A run's jobs, from "name=conclusion" arguments, with ids 1, 2, ... in order.
jobs() {
	local id=0 pair
	for pair in "$@"; do
		id=$((id + 1))
		printf '{"id": %d, "name": "%s", "conclusion": "%s"}\n' "$id" "${pair%%=*}" "${pair#*=}"
	done | jq -s '{jobs: .}' >"$scratch/jobs.json"
}

# A watched job's outcomes: one failed scenario, and the watchdog's record with verdict $2 (none: no record).
outcomes() {
	mkdir -p "$scratch/outcomes"
	echo '{"suite": "S", "name": "N", "outcome": "failed"}' >"$scratch/outcomes/$1.jsonl"
	if [ "$2" != none ]; then
		echo '{"suite": "S", "name": "N", "outcome": "stopped", "watchdog": "'"$2"'"}' >>"$scratch/outcomes/$1.jsonl"
	fi
}

# Jobs left without a runner, from "name=count" arguments: how many of their attempts since they last ran had none.
starved() {
	local pair
	for pair in "$@"; do printf '{"%s": %d}\n' "${pair%%=*}" "${pair#*=}"; done | jq -s 'add // {}' >"$scratch/starved.json"
}

# check <case> <expected "action jobs job_id"> [current attempt] [attempt] [newest run id] (the run's id is 100)
check() {
	local actual
	actual=$("$here/rerun-runner-stalls.sh" decide "$scratch/jobs.json" "${3:-1}" "${4:-1}" "$scratch/outcomes" 100 "${5:-100}" "$scratch/starved.json" |
		jq -r '"\(.action) \(.jobs // [] | join(",")) \(.job_id // "-")"')
	if [ "$actual" != "$2" ]; then
		printf 'FAIL: %s\nexpected: %s\nactual:   %s\n' "$1" "$2" "$actual" >&2
		failures=$((failures + 1))
	fi
	rm -rf "$scratch/outcomes"
	mkdir -p "$scratch/outcomes"
	starved
}
mkdir -p "$scratch/outcomes"
starved

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a runner stall, and the check that follows it: the failed jobs are re-run" "failed macos-app-acceptance -"

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance test
check "a hang of the test's own is not re-run" "none  -"

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance none
check "a test failure without a watchdog record is not re-run" "none  -"

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
check "a job whose outcomes couldn't be downloaded is not re-run" "none  -"

jobs test=failure macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "beside another failed job, only the stalled job is re-run" "job macos-app-acceptance 3"

jobs test=success macos-app-ui=failure macos-app-acceptance=failure macos-app=failure
outcomes macos-app-ui test
outcomes macos-app-acceptance runner
check "a stall beside the other watched job failing for itself: only the stalled one" "job macos-app-acceptance 3"

jobs test=success macos-app-ui=timed_out macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a stall beside a job its time limit stopped: only the stalled one (--failed would re-run the other)" "job macos-app-acceptance 3"

jobs test=cancelled macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a stall beside a cancelled job: only the stalled one" "job macos-app-acceptance 3"

jobs test=success macos-app-ui=failure macos-app-acceptance=failure macos-app=failure
outcomes macos-app-ui runner
outcomes macos-app-acceptance runner
check "both watched jobs stalled: both re-run" "failed macos-app-ui,macos-app-acceptance -"

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a second attempt is never re-run" "none  -" 2 2

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a run someone re-ran already is not re-run again" "none  -" 2 1

jobs test=success macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
check "a run a newer run of its branch superseded is not re-run (its re-run would cancel the newer)" "none  -" 1 1 101

jobs test=success macos-app-rest=cancelled macos-app-build=cancelled macos-app=failure macos-app-ui=skipped macos-app-acceptance=skipped
starved macos-app-build=1 macos-app-rest=1
check "both macOS jobs without a runner: the build first (the UI and acceptance jobs need it), the other on the next pass" "job macos-app-build 3"

jobs test=success macos-app-build=success macos-app-rest=cancelled macos-app=failure macos-app-ui=success macos-app-acceptance=success
starved macos-app-rest=1
check "the next pass re-runs the job left without a runner, on a later attempt" "job macos-app-rest 3" 2 2

jobs test=success macos-app-build=cancelled macos-app=failure macos-app-ui=skipped macos-app-acceptance=skipped
starved macos-app-build=6
check "a job without a runner a sixth time is re-run a sixth time" "job macos-app-build 2" 6 6

jobs test=success macos-app-build=cancelled macos-app=failure macos-app-ui=skipped macos-app-acceptance=skipped
starved macos-app-build=7
check "a job without a runner a seventh time is given up" "none  -" 7 7

jobs test=success macos-app-build=cancelled macos-app-rest=cancelled macos-app=cancelled
check "a cancelled job without GitHub's no-runner word (a superseded run) is not re-run" "none  -"

jobs test=failure macos-app-build=cancelled macos-app=failure macos-app-ui=skipped macos-app-acceptance=skipped
starved macos-app-build=1
check "a job without a runner beside a test failure: only the job without a runner" "job macos-app-build 2"

jobs test=success macos-app-build=success macos-app-rest=cancelled macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
starved macos-app-rest=1
check "a stall beside a job without a runner: the stall first (it has a first attempt only), one job at a time" "job macos-app-acceptance 5"

jobs test=success macos-app-build=success macos-app-rest=cancelled macos-app-ui=success macos-app-acceptance=failure macos-app=failure
outcomes macos-app-acceptance runner
starved macos-app-rest=1
check "on a later attempt a stall stays failed, and the job without a runner is re-run" "job macos-app-rest 3" 2 2

jobs test=success macos-app-build=cancelled macos-app=failure macos-app-ui=skipped macos-app-acceptance=skipped
starved macos-app-build=1
check "a job without a runner in a run a newer run superseded is not re-run" "none  -" 1 1 101

jobs test=success macos-app-build=success macos-app-rest=cancelled macos-app-ui=failure macos-app-acceptance=failure macos-app=failure
outcomes macos-app-ui runner
outcomes macos-app-acceptance runner
starved macos-app-rest=1
reason=$("$here/rerun-runner-stalls.sh" decide "$scratch/jobs.json" 1 1 "$scratch/outcomes" 100 100 "$scratch/starved.json" | jq -r .reason)
check "two stalls beside a job without a runner: one stall now, one job at a time" "job macos-app-ui 4"
case $reason in
*"not re-run: macos-app-acceptance, whose stall stays failed for a person"*"left for the next pass: macos-app-rest"*) ;;
*)
	printf 'FAIL: the other stall is said to stay failed, not left for a pass that never re-runs a stall\nreason: %s\n' "$reason" >&2
	failures=$((failures + 1))
	;;
esac

if [ "$failures" -gt 0 ]; then
	echo "rerun-runner-stalls: $failures case(s) failed" >&2
	exit 1
fi
echo "rerun-runner-stalls: all checks passed"
