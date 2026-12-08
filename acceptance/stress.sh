#!/usr/bin/env bash
# Runs an acceptance command <times> times under load and prints the tally: Sapphire's stress-acceptance and Ember's stress-e2e.
# Usage: stress.sh <name> <times> <log-dir> -- <command...>
# The command runs on the efficiency cores only (taskpolicy -c background), as do the apps the harnesses spawn as its children,
# which reproduces a CI runner's contention. Every run counts: nothing retries. A run that matched no scenario is an error,
# since it would pass while testing nothing.
# Each harness deletes its failure captures (test-results/failures/, under the project this runs in) when a run starts, so
# after a failed run they're moved to <log-dir>/run-<n>-<start>-failures/, named after this stress run's start as well, so
# a later stress run, which writes the same run-<n>.log, never mixes with them.
set -euo pipefail
name="$1" times="$2" logs="$3"
shift 3
[ "$1" = -- ] && shift
mkdir -p "$logs"
start=$(date +%Y%m%d-%H%M%S)
passed=0
failed=""
for run in $(seq "$times"); do
	log="$logs/run-$run.log"
	if taskpolicy -c background "$@" >"$log" 2>&1; then
		if grep -Eq '^(\[[a-z-]+\] )?0 scenarios' "$log"; then
			echo "stress: no scenario matches \"$name\" (see $log)" >&2
			exit 2
		fi
		passed=$((passed + 1))
		echo "run $run of $times: passed"
	else
		failed="$failed $run"
		kept=""
		if [ -d test-results/failures ]; then
			kept="$logs/run-$run-$start-failures"
			mv test-results/failures "$kept"
		fi
		echo "run $run of $times: failed${kept:+ (its failure captures: $kept)}"
	fi
done
echo "$passed of $times passed under load (\"$name\")"
if [ -n "$failed" ]; then
	echo "Failed runs:$failed; their logs are in $logs/run-<n>.log"
	exit 1
fi
