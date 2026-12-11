#!/usr/bin/env bash
# Runs an acceptance command <times> times under load and prints the tally: Sapphire's stress-acceptance and Ember's stress-e2e.
# Usage: stress.sh [--band <low>-<high>] <name> <times> <log-dir> -- <command...>
# Each run holds the whole Mac's CPU use within the band (default 85-95 %: load_band.py tops up what other work leaves)
# and runs the command, with the apps the harnesses spawn as its children, at utility QoS: measured, that comes near a CI
# runner's pace. Not background QoS, which confines them to the efficiency cores, where other work on the Mac starves them
# until runs fail for how busy the Mac happened to be. Each run's line gives the CPU use it saw (median and highest), and
# marks a median outside the band, so a run on a Mac busier or quieter than asked shows as such.
# Every run counts: nothing retries. A run that matched no scenario is an error, since it would pass while testing nothing.
# Each harness deletes its failure captures (test-results/failures/, under the project this runs in) when a run starts, so
# after a failed run they're moved to <log-dir>/run-<n>-<start>-failures/, named after this stress run's start as well, so
# a later stress run, which writes the same run-<n>.log, never mixes with them.
set -euo pipefail
band=85-95
if [ "$1" = --band ]; then
	band="$2"
	shift 2
fi
low="${band%-*}" high="${band#*-}"
name="$1" times="$2" logs="$3"
shift 3
[ "$1" = -- ] && shift
here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$logs"
start=$(date +%Y%m%d-%H%M%S)
passed=0
failed=""
for run in $(seq "$times"); do
	log="$logs/run-$run.log" load="$logs/run-$run-$start.load"
	outcome=passed
	if mise exec python@3.13 -- python -I "$here/load_band.py" --low "$low" --high "$high" --log "$load" -- \
		taskpolicy -c utility "$@" >"$log" 2>&1; then
		if grep -Eq '^(\[[a-z-]+\] )?0 scenarios' "$log"; then
			echo "stress: no scenario matches \"$name\" (see $log)" >&2
			exit 2
		fi
		passed=$((passed + 1))
	else
		outcome=failed
		failed="$failed $run"
		if [ -d test-results/failures ]; then
			mv test-results/failures "$logs/run-$run-$start-failures"
			outcome="failed (its failure captures: $logs/run-$run-$start-failures)"
		fi
	fi
	cpu=$(awk '{print $2}' "$load" 2>/dev/null | sort -n | awk -v low="$low" -v high="$high" '{a[NR] = $1} END {
		if (!NR) exit; median = a[int((NR + 1) / 2)]
		printf "CPU median %d %%, max %d %%%s", median, a[NR], (median < low || median > high) ? " (median outside the band)" : ""}')
	echo "run $run of $times: $outcome${cpu:+; $cpu}"
done
echo "$passed of $times passed under load, band $band % (\"$name\")"
if [ -n "$failed" ]; then
	echo "Failed runs:$failed; their logs are in $logs/run-<n>.log"
	exit 1
fi
