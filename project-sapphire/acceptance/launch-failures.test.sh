#!/usr/bin/env bash
# Checks what the harness does with a launch that fails (support/app.ts's `launch`), with a stand-in for the app
# (fixtures/launch-failures/stand-in-app.sh) and a 2-second launch budget: the launch fails naming the wait that failed,
# whether its budget ran out or something threw; its evidence is written and announced at once; its app is stopped, even
# one that ignores SIGTERM; the progress lists the failure; three in a row stop the run, and one whose app waited on
# WindowServer all along stops it at once, for the runner; a stopped run skips the scenarios left, and keeps its verdict.
# And with a teardown's quit that never ends: its evidence is written and announced, and its app stopped.
# Stand-ins on PATH (fixtures/launch-failures/stand-ins): `screencapture`, so the stop's evidence never captures the
# screen, and `sample`, which gives a CI runner's sample of a launch waiting on WindowServer for the "windowserver" run.
# Usage: run from project-sapphire, with its node modules installed (`mise run test-hang-watchdog`).
set -uo pipefail
fixtures=acceptance/fixtures/launch-failures
scratch=$(mktemp -d)
failures_dir=test-results/failures
cleanup() {
	rm -rf "$scratch"
	find "$failures_dir" \( -name '*Stand-in_*.launch.txt' -o -name '*Stand-in_*.quit.txt' \) -delete 2>/dev/null
}
trap cleanup EXIT
cleanup
mkdir -p "$scratch"
failures=0
fail() {
	printf 'FAIL: %s\n' "$1" >&2
	failures=$((failures + 1))
}

# Runs the fixture's scenarios tagged $1; its output is in $scratch/$1.out, its progress in $scratch/$1.progress, the
# watchdog's report in $scratch/$1.txt and its verdict in $scratch/$1.json.
run() {
	local tag="$1"
	: >"$scratch/$tag.pids"
	{
		PATH="$PWD/$fixtures/stand-ins:$PATH" STAND_IN_SAMPLE="$tag" GITHUB_ACTIONS=true ACCEPTANCE_LAUNCH_BUDGET_SECONDS=2 ACCEPTANCE_HANG_REPORT="$scratch/$tag.txt" SAPPHIRE_APP="$scratch/no-app" \
			STAND_IN_PIDS="$scratch/$tag.pids" STAND_IN_LOG_DIR="$scratch" \
			node --import tsx ./node_modules/.bin/cucumber-js "$fixtures/launch-failures.feature" --tags "@$tag" \
			--import "$fixtures/launch-failures.steps.ts" \
			--format progress --format "../acceptance/hang-watchdog-formatter.ts:$scratch/$tag.progress" >"$scratch/$tag.out" 2>&1
	} 2>/dev/null
}

# Every stand-in the run launched is gone once it ends.
stopped() {
	local tag="$1" pid
	[ -s "$scratch/$tag.pids" ] || { fail "$tag: no stand-in was launched: $(cat "$scratch/$tag.out")"; return; }
	while read -r pid; do
		if kill -0 "$pid" 2>/dev/null; then
			fail "$tag: the stand-in $pid outlived its launch"
			kill -9 "$pid" 2>/dev/null
		fi
	done <"$scratch/$tag.pids"
}

# Something thrown (the bridge's port has nothing listening): the launch names the wait it was on.
if run closed-port; then
	fail "closed-port: the launch passed"
fi
grep -qF "acceptance: Stand-in whose bridge can't be reached: The app's launch failed waiting for the launch to settle, within its 2 s budget:" "$scratch/closed-port.out" ||
	fail "closed-port: no line at once names the scenario and the wait: $(cat "$scratch/closed-port.out")"
evidence=$(find "$failures_dir" -name '*Stand-in_whose_bridge_can_t_be_reached.launch.txt' | head -1)
if [ -z "$evidence" ]; then
	fail "closed-port: no evidence file"
else
	grep -qxF "Devora test harness on port 9" "$evidence" || fail "closed-port: the evidence lacks the app's stderr: $(cat "$evidence")"
	grep -qxF "the stand-in's last log line" "$evidence" || fail "closed-port: the evidence lacks the end of the app's log: $(cat "$evidence")"
	grep -qF "Analysis of sampling" "$evidence" || fail "closed-port: the evidence lacks the app's threads: $(cat "$evidence")"
fi
grep -qE "^[0-9T:.Z-]+    failed: Error: The app's launch failed waiting for the launch to settle" "$scratch/closed-port.progress" ||
	fail "closed-port: the progress doesn't list the failure: $(cat "$scratch/closed-port.progress")"
stopped closed-port

# A launch that never starts its bridge, three times: each fails at its budget, and the third stops the run.
if run silent; then
	fail "silent: the run passed"
fi
for which in first second third; do
	grep -qF "acceptance: Stand-in that never starts its bridge, $which: The app's launch failed waiting for its test bridge's port on stderr, within its 2 s budget: Timed out after 2 s" "$scratch/silent.out" ||
		fail "silent: the $which launch's failure wasn't named: $(cat "$scratch/silent.out")"
done
grep -qF "acceptance: 3 launches of the app failed in a row, the latest for Stand-in that never starts its bridge, third:" "$scratch/silent.out" ||
	fail "silent: the run wasn't stopped after three: $(cat "$scratch/silent.out")"
head -1 "$scratch/silent.txt" 2>/dev/null | grep -qF "# 3 launches of the app failed in a row" ||
	fail "silent: the report doesn't start with the reason: $(head -3 "$scratch/silent.txt" 2>&1)"
launched=$(wc -l <"$scratch/silent.pids" | tr -d ' ')
[ "$launched" -eq 3 ] || fail "silent: $launched stand-ins were launched, not 3: none may be launched once the run is being stopped"
jq -e '.name == "Stand-in that never starts its bridge, third" and .verdict == "test"' "$scratch/silent.json" >/dev/null ||
	fail "silent: the verdict wasn't kept, naming the third: $(cat "$scratch/silent.json" 2>&1)"
grep -qF "4 scenarios (3 failed, 1 skipped)" "$scratch/silent.out" ||
	fail "silent: the scenario left wasn't skipped: $(cat "$scratch/silent.out")"
if grep -qF "::warning" "$scratch/silent.out"; then
	fail "silent: a launch failure of the app's own was annotated as the runner's"
fi
stopped silent

# A launch whose app waited on WindowServer in every sample: the runner's WindowServer stopped answering, so the first
# such launch stops the run, with the runner's verdict, said on the CI run's page too; the scenarios left are skipped,
# and the run ends by itself once the evidence is written.
if run windowserver; then
	fail "windowserver: the run passed"
fi
grep -qF "acceptance: runner problem, not the test: WindowServer stopped answering (the app's launch for Stand-in waiting on WindowServer waited on it in every sample); stopping the run." "$scratch/windowserver.out" ||
	fail "windowserver: the run wasn't stopped at the first launch, for the runner: $(cat "$scratch/windowserver.out")"
grep -qF "::warning title=Runner problem::acceptance: runner problem, not the test:" "$scratch/windowserver.out" ||
	fail "windowserver: no annotation: $(cat "$scratch/windowserver.out")"
jq -e '.name == "Stand-in waiting on WindowServer" and .verdict == "runner"' "$scratch/windowserver.json" >/dev/null ||
	fail "windowserver: the verdict doesn't name the scenario as the runner's: $(cat "$scratch/windowserver.json" 2>&1)"
grep -qxF "## Verdict: runner" "$scratch/windowserver.txt" ||
	fail "windowserver: the report's evidence wasn't written before the run ended: $(cat "$scratch/windowserver.txt" 2>&1)"
grep -qF "3 scenarios (1 failed, 2 skipped)" "$scratch/windowserver.out" ||
	fail "windowserver: the scenarios left weren't skipped: $(cat "$scratch/windowserver.out")"
if grep -qF "no progress for" "$scratch/windowserver.out"; then
	fail "windowserver: the run didn't end by itself"
fi
launched=$(wc -l <"$scratch/windowserver.pids" | tr -d ' ')
[ "$launched" -eq 1 ] || fail "windowserver: $launched stand-ins were launched, not 1"
stopped windowserver

# A teardown's quit that the app takes and never finishes: it fails with its evidence, and the app is stopped.
if run stuck-quit; then
	fail "stuck-quit: the shutdown passed"
fi
grep -qF "acceptance: Stand-in that never quits: The app did not exit within 10000ms; its evidence:" "$scratch/stuck-quit.out" ||
	fail "stuck-quit: no line at once names the scenario and the wait: $(cat "$scratch/stuck-quit.out")"
evidence=$(find "$failures_dir" -name '*Stand-in_that_never_quits.quit.txt' | head -1)
if [ -z "$evidence" ]; then
	fail "stuck-quit: no evidence file"
else
	grep -qxF "the stand-in's last log line" "$evidence" || fail "stuck-quit: the evidence lacks the end of the app's log: $(cat "$evidence")"
	grep -qE "^ *$(cat "$scratch/stuck-quit.pids") .*sleep 1$" "$evidence" || fail "stuck-quit: the evidence lacks the app's child process: $(cat "$evidence")"
	grep -qF "Analysis of sampling" "$evidence" || fail "stuck-quit: the evidence lacks the app's threads: $(cat "$evidence")"
fi
stopped stuck-quit

# scripts/bundle-smoke.ts launches through support/app.ts outside Cucumber, where registering a hook throws.
node --import tsx -e "await import('./acceptance/support/app.ts')" >"$scratch/import.out" 2>&1 ||
	fail "support/app.ts can't be imported outside Cucumber, as scripts/bundle-smoke.ts does: $(cat "$scratch/import.out")"

if [ "$failures" -gt 0 ]; then
	echo "launch-failures: $failures check(s) failed" >&2
	exit 1
fi
echo "launch-failures: all checks passed"
