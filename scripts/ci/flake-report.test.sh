#!/usr/bin/env bash
# Checks flake-report.jq on made-up outcomes: master and pull-request counts kept apart, a failure that passed on
# re-run flagged, skipped tests not counted as runs, tests that never failed left out, tests that needed their own retry
# listed apart whether they passed or not, runs a hang watchdog stopped listed apart by its verdict, the --test filter,
# and jobs not run told apart by why.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
failures=0
expect() {
	if [ "$3" != "$2" ]; then
		printf 'FAIL: %s\n--- expected:\n%s\n--- actual:\n%s\n' "$1" "$2" "$3" >&2
		failures=$((failures + 1))
	fi
}
listed='[
	{"databaseId": 1, "event": "push", "url": "https://ci/1", "createdAt": "2026-11-01T00:00:00Z"},
	{"databaseId": 2, "event": "push", "url": "https://ci/2", "createdAt": "2026-11-02T00:00:00Z"},
	{"databaseId": 3, "event": "pull_request", "url": "https://ci/3", "createdAt": "2026-11-03T00:00:00Z"},
	{"databaseId": 4, "event": "pull_request", "url": "https://ci/4", "createdAt": "2026-11-04T00:00:00Z"}]'
outcome() { printf '{"job":"%s","suite":"%s","name":"%s","outcome":"%s","duration":%s,"run_id":"%s","run_attempt":%s,"event":"%s"}\n' "$@"; }
retried() { printf '{"job":"%s","suite":"%s","name":"%s","outcome":"%s","duration":%s,"run_id":"%s","run_attempt":%s,"event":"%s","retries":%s}\n' "$@"; }
outcomes=$(
	outcome macos-app-ui Health "real check" failed 12 1 1 push
	outcome macos-app-ui Health "real check" passed 8 2 1 push
	outcome macos-app-ui Health "real check" passed 9 3 1 pull_request
	outcome macos-app-ui Settings "multiline save" failed 54 4 1 pull_request
	outcome macos-app-ui Settings "multiline save" passed 50 4 2 pull_request
	outcome macos-app-ui Settings "multiline save" passed 49 3 1 pull_request
	outcome macos-app-rest "StoreTests" "always skipped" skipped null 1 1 push
	outcome macos-app-rest "StoreTests" "always passes" passed 0.25 1 1 push
	retried macos-app-ui KeyRouting "shift-shift" passed 20 1 1 push 0
	retried macos-app-ui KeyRouting "shift-shift" passed 21 2 1 push 1
	retried macos-app-ui KeyRouting "shift-shift" passed 22 3 1 pull_request 2
	retried macos-app-ui KeyRouting "shift-shift" passed 20 4 1 pull_request 0
)
report() { jq -r -s --argjson listed "$listed" --arg filter "$1" -f "$here/flake-report.jq" <<<"$outcomes"; }

expect "the report" "$(printf '%s\n' \
	'Over the last 4 CI runs (2 on master, 2 on pull requests), 5 tests recorded:' \
	'' \
	'0/0 master, 1/2 PR  macos-app-ui: Settings / multiline save' \
	'    failed, then passed on re-run, in 1 run(s)' \
	'    last failed: 2026-11-04T00:00:00Z https://ci/4' \
	'    duration: median 50s, slowest 54s' \
	'1/2 master, 0/1 PR  macos-app-ui: Health / real check' \
	'    last failed: 2026-11-01T00:00:00Z https://ci/1' \
	'    duration: median 9s, slowest 12s' \
	'' \
	'Tests that needed their own retry (an XCUITest'"'"'s "… retry: …" attachment), passing or not:' \
	'1/2 master, 1/2 PR  macos-app-ui: KeyRouting / shift-shift' \
	'    3 retries; last: 2026-11-03T00:00:00Z https://ci/3')" "$(report "")"

expect "the --test filter" "$(printf '%s\n' \
	'Over the last 4 CI runs (2 on master, 2 on pull requests), 2 tests recorded:' \
	'' \
	'No test failed.' \
	'' \
	'All matching tests:' \
	'  macos-app-rest: StoreTests / always passes: failed 0/1 master, 0/0 PR; median 0.3s, slowest 0.3s' \
	'  macos-app-rest: StoreTests / always skipped: failed 0/0 master, 0/0 PR; median -, slowest -')" "$(report "StoreTests")"

not_run() { printf '{"run":"%s","job":"%s","label":"%s","url":"https://ci/%s","reason":"%s"}\n' "$@"; }
# A run the watchdog stopped: a runner freeze's failure isn't the test's; a hang of the test's own still is. The test the
# stop cancelled is skipped (xcresult.sh), so not a run.
stopped() { printf '{"job":"macos-app-ui","suite":"Settings","name":"multiline save","outcome":"stopped","duration":null,"run_id":"%s","run_attempt":1,"event":"%s","watchdog":"%s"}\n' "$@"; }
watched=$(
	outcome macos-app-ui Settings "multiline save" failed 300 1 1 push
	stopped 1 push runner
	outcome macos-app-ui GlobalPause "toolbar hold" skipped null 1 1 push
	outcome macos-app-ui Settings "multiline save" passed 50 2 1 push
	outcome macos-app-ui Settings "multiline save" failed 300 3 1 pull_request
	stopped 3 pull_request test
)
expect "runs the watchdog stopped" "$(printf '%s\n' \
	'Over the last 4 CI runs (2 on master, 2 on pull requests), 2 tests recorded:' \
	'' \
	'0/2 master, 1/1 PR  macos-app-ui: Settings / multiline save' \
	'    last failed: 2026-11-03T00:00:00Z https://ci/3' \
	'    duration: median 50s, slowest 300s' \
	'' \
	'Runs a hang watchdog stopped at a test ("runner": the runner'"'"'s WindowServer had frozen, so the test'"'"'s failure there isn'"'"'t counted above):' \
	'1 runner, 1 test  macos-app-ui: Settings / multiline save' \
	'    runner: 2026-11-01T00:00:00Z https://ci/1' \
	'    test: 2026-11-03T00:00:00Z https://ci/3')" \
	"$(jq -r -s --argjson listed "$listed" --arg filter "" -f "$here/flake-report.jq" <<<"$watched")"

# An acceptance scenario the watchdog stopped has no other record (a run stopped for a hang writes no Cucumber results): its own
# hang is a failure, a runner freeze isn't.
acceptance_hangs=$(
	printf '{"job":"macos-app-acceptance","suite":"Agent chat","name":"A turn is stopped","outcome":"stopped","duration":null,"run_id":"%s","run_attempt":1,"event":"push","watchdog":"%s"}\n' 1 runner 2 test
)
expect "an acceptance hang of its own fails, a runner freeze doesn't" "1/2 master, 0/0 PR  macos-app-acceptance: Agent chat / A turn is stopped" \
	"$(jq -r -s --argjson listed "$listed" --arg filter "" -f "$here/flake-report.jq" <<<"$acceptance_hangs" | sed -n 3p)"

# A runner freeze in one attempt hides no failure of the test's own in the re-run.
rerun_failed=$(
	outcome macos-app-ui Settings "multiline save" failed 300 1 1 push
	stopped 1 push runner
	printf '{"job":"macos-app-ui","suite":"Settings","name":"multiline save","outcome":"failed","duration":40,"run_id":"1","run_attempt":2,"event":"push"}\n'
)
expect "a re-run's own failure after a runner freeze counts" "1/1 master, 0/0 PR  macos-app-ui: Settings / multiline save" \
	"$(jq -r -s --argjson listed "$listed" --arg filter "" -f "$here/flake-report.jq" <<<"$rerun_failed" | sed -n 3p)"

expect "jobs not run, by why" "$(printf '%s\n' \
	'Jobs GitHub found no runner for (capacity, not tests):' \
	'  macos-app-build on xcode-27: 2 time(s), last https://ci/3' \
	'  macos-app-ui on xcode-27: 1 time(s), last https://ci/1' \
	'Jobs a newer run of the same branch replaced before they started: 1' \
	'Jobs cancelled before they started, for another reason:' \
	'  macos-app on xcode-27: (no annotation) https://ci/4')" "$(
	{
		not_run 3 macos-app-build xcode-27 3 'The job was not acquired by Runner of type hosted even after multiple attempts'
		not_run 1 macos-app-build xcode-27 1 'The job was not acquired by Runner of type hosted even after multiple attempts'
		not_run 1 macos-app-ui xcode-27 1 'The job was not acquired by Runner of type hosted even after multiple attempts'
		not_run 2 macos-app-build xcode-27 2 'Canceling since a higher priority waiting request for CI-refs/pull/1/merge exists'
		not_run 4 macos-app xcode-27 4 ''
	} | jq -r -s -f "$here/flake-report-not-run.jq"
)"

if [ "$failures" -gt 0 ]; then
	echo "$failures check(s) failed" >&2
	exit 1
fi
echo "flake-report: all checks passed"
