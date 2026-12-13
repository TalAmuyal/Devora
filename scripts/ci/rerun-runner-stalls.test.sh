#!/usr/bin/env bash
# Checks rerun-runner-stalls.sh's decisions: a wrong re-run would hide a test failure behind a green attempt, so only a
# first attempt's runner stalls are re-run, and never a job that failed for a reason of its own.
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

# check <case> <expected "action jobs job_id"> [current attempt] [attempt] [newest run id] (the run's id is 100)
check() {
	local actual
	actual=$("$here/rerun-runner-stalls.sh" decide "$scratch/jobs.json" "${3:-1}" "${4:-1}" "$scratch/outcomes" 100 "${5:-100}" |
		jq -r '"\(.action) \(.jobs // [] | join(",")) \(.job_id // "-")"')
	if [ "$actual" != "$2" ]; then
		printf 'FAIL: %s\nexpected: %s\nactual:   %s\n' "$1" "$2" "$actual" >&2
		failures=$((failures + 1))
	fi
	rm -rf "$scratch/outcomes"
	mkdir -p "$scratch/outcomes"
}
mkdir -p "$scratch/outcomes"

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a runner stall, and the check that follows it: the failed jobs are re-run" "failed sapphire-acceptance -"

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance test
check "a hang of the test's own is not re-run" "none  -"

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance none
check "a test failure without a watchdog record is not re-run" "none  -"

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
check "a job whose outcomes couldn't be downloaded is not re-run" "none  -"

jobs test=failure sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "beside another failed job, only the stalled job is re-run" "job sapphire-acceptance 3"

jobs test=success sapphire-ui=failure sapphire-acceptance=failure sapphire=failure
outcomes sapphire-ui test
outcomes sapphire-acceptance runner
check "a stall beside the other watched job failing for itself: only the stalled one" "job sapphire-acceptance 3"

jobs test=success sapphire-ui=timed_out sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a stall beside a job its time limit stopped: only the stalled one (--failed would re-run the other)" "job sapphire-acceptance 3"

jobs test=cancelled sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a stall beside a cancelled job: only the stalled one" "job sapphire-acceptance 3"

jobs test=success sapphire-ui=failure sapphire-acceptance=failure sapphire=failure
outcomes sapphire-ui runner
outcomes sapphire-acceptance runner
check "both watched jobs stalled: both re-run" "failed sapphire-ui,sapphire-acceptance -"

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a second attempt is never re-run" "none  -" 2 2

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a run someone re-ran already is not re-run again" "none  -" 2 1

jobs test=success sapphire-ui=success sapphire-acceptance=failure sapphire=failure
outcomes sapphire-acceptance runner
check "a run a newer run of its branch superseded is not re-run (its re-run would cancel the newer)" "none  -" 1 1 101

if [ "$failures" -gt 0 ]; then
	echo "rerun-runner-stalls: $failures case(s) failed" >&2
	exit 1
fi
echo "rerun-runner-stalls: all checks passed"
