#!/usr/bin/env bash
# Checks the acceptance hang watchdog (hang-watchdog.ts) on real hangs, with a 3-second limit and no app: a step blocked
# in a synchronous spawn, and a run that doesn't exit after its last scenario, are named and stopped, also when its
# evidence commands never answer (as during a WindowServer freeze); a run that ends exits as it did without the watchdog.
# Usage: hang-watchdog.test.sh <project directory>, run with that project's Cucumber and tsx (Ember's and Sapphire's
# differ, and how tsx loads the watchdog's module is part of what's checked). The fixture is copied into the project's
# test-results/, where its steps import that project's Cucumber.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$1" || exit 1
fixtures=test-results/hang-watchdog-fixture
rm -rf "$fixtures"
mkdir -p "$(dirname "$fixtures")"
cp -R "$here/fixtures/hang-watchdog" "$fixtures"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch" "$fixtures"' EXIT
failures=0
fail() {
	printf 'FAIL: %s\n' "$1" >&2
	failures=$((failures + 1))
}

# Whether output $2 says the run made no progress since $1. The seconds aren't checked: the watchdog looks once a
# second, so a busy machine can make them the limit or more.
stopped_since() {
	grep -F " s since $1" "$2" | grep -qE '^acceptance: no progress for [0-9]+ s since '
}

# Runs the fixture scenarios tagged $1, with the support files after it; its output is in $scratch/$1.out, the report in $scratch/$1.txt.
run() {
	local tag="$1" support=()
	shift
	for file in "$@"; do support+=(--import "$file"); done
	# The group's own stderr only takes bash's notice of a command a signal ended ("Terminated: 15"), which a stopped run is.
	{
		PATH="${stand_ins:+$stand_ins:}$PATH" ACCEPTANCE_HANG_LIMIT_SECONDS=3 ACCEPTANCE_HANG_EVIDENCE_SECONDS="${evidence_seconds:-}" ACCEPTANCE_HANG_REPORT="$scratch/$tag.txt" \
			node --import tsx ./node_modules/.bin/cucumber-js "$fixtures/hangs.feature" --tags "@$tag" --import "$fixtures/hangs.steps.ts" ${support[@]+"${support[@]}"} \
			--format progress --format "../acceptance/hang-watchdog-formatter.ts:$scratch/$tag.progress" >"$scratch/$tag.out" 2>&1
	} 2>/dev/null
}

stand_ins="" evidence_seconds=""
if run blocked; then
	fail "a blocked step: the run passed"
fi
grep -qF 'acceptance: the hang watchdog is watching (it stops the run after 3 s without progress)' "$scratch/blocked.out" ||
	fail "a blocked step: the watchdog didn't say it was watching"
jq -e '.suite == "Hangs the watchdog names" and .name == "A step blocked on a child process" and (.verdict | IN("test", "runner"))' "$scratch/blocked.json" >/dev/null ||
	fail "a blocked step: the verdict doesn't name the scenario: $(cat "$scratch/blocked.json" 2>&1)"
stopped_since 'step "a step waits synchronously for a child process that doesn'\''t end" of scenario "A step blocked on a child process"' "$scratch/blocked.out" ||
	fail "a blocked step: the message doesn't name the step and its scenario: $(cat "$scratch/blocked.out")"
grep -qE '^ *[0-9]+ +[0-9]+ +[0-9:]+  sleep 117$' "$scratch/blocked.txt" ||
	fail "a blocked step: the report doesn't show the sleep under the run"
grep -qF 'node::SyncProcessRunner' "$scratch/blocked.txt" ||
	fail "a blocked step: the report's stack doesn't show the synchronous spawn"
grep -qxF 'the last line it printed' "$scratch/blocked.txt" ||
	fail "a blocked step: the report doesn't end with the output the harness reported"
if pgrep -qf '^sleep 117$'; then
	fail "a blocked step: the sleep it started outlived the run"
fi
grep -qF 'scenario "A step blocked on a child process"' "$scratch/blocked.progress" ||
	fail "a blocked step: the progress doesn't show the scenario that started"

# Evidence commands that never answer, as `screencapture` doesn't while WindowServer is frozen, and that ignore SIGTERM:
# the run is still named and stopped, and the verdict, with GPU fence timeouts logged, is the runner's. Their deadlines are
# shortened, since the case waits each of them out.
stand_ins="$scratch/stand-ins"
mkdir -p "$stand_ins"
for command in sample screencapture; do
	printf '#!/bin/sh\ntrap "" TERM\nwhile :; do sleep 1; done\n' >"$stand_ins/$command"
done
printf '#!/bin/sh\necho "2026-11-26 21:30:00.000 E  WindowServer[1:2] timed out fence"\n' >"$stand_ins/log"
chmod +x "$stand_ins"/*
evidence_seconds=2
started=$(date +%s)
run blocked
elapsed=$(($(date +%s) - started))
stand_ins="" evidence_seconds=""
stopped_since 'step "a step waits synchronously' "$scratch/blocked.out" ||
	fail "stuck evidence: the run wasn't named: $(cat "$scratch/blocked.out")"
# The limit, then the evidence deadlines, then the stop's grace, with room for a busy machine.
[ "$elapsed" -lt 45 ] || fail "stuck evidence: the run took ${elapsed}s to stop"
grep -qF "(sample didn't finish within 2 s, and was killed)" "$scratch/blocked.txt" ||
	fail "stuck evidence: the report doesn't say sample was killed"
grep -qF "no screenshot: WindowServer didn't answer within 2s" "$scratch/blocked.txt" ||
	fail "stuck evidence: the report doesn't say WindowServer didn't answer"
jq -e '.verdict == "runner" and .windowserver_unanswered != null' "$scratch/blocked.json" >/dev/null ||
	fail "stuck evidence: the verdict isn't the runner's: $(cat "$scratch/blocked.json" 2>&1)"

# An outline's row is named by its position among the rows that ran, as cucumber.sh names it, so the flake report matches it.
run outline
jq -e '.suite == "Hangs the watchdog names" and .name == "An outline whose second row blocks #2"' "$scratch/outline.json" >/dev/null ||
	fail "an outline's row: the verdict doesn't name it as cucumber.sh does: $(cat "$scratch/outline.json" 2>&1)"

if run lingering; then
	fail "a run that doesn't exit: it passed"
fi
stopped_since 'the last scenario finished, and the run should have exited' "$scratch/lingering.out" ||
	fail "a run that doesn't exit: the message doesn't say so: $(cat "$scratch/lingering.out")"

# A hang before any scenario: the same passing scenario, after a BeforeAll that blocks (its report goes to passing.txt).
if run passing "$fixtures/blocked-before-all.ts"; then
	fail "a blocked BeforeAll: the run passed"
fi
stopped_since 'the run started (its BeforeAll hooks run next, then the first scenario)' "$scratch/passing.out" ||
	fail "a blocked BeforeAll: the message doesn't say the run was before its first scenario: $(cat "$scratch/passing.out")"
rm -f "$scratch/passing.txt"

if ! run passing; then
	fail "a run that ends: it failed: $(cat "$scratch/passing.out")"
fi
if [ -e "$scratch/passing.txt" ]; then
	fail "a run that ends: it left a hang report"
fi

# A run the harness stops for a reason of its own: named by that reason at once, with the scenario's evidence. The
# harness should then wind the run down; this one goes on waiting instead, so it's stopped as a hang, added to the report.
started=$(date +%s)
if run stopped; then
	fail "a stopped run: it passed"
fi
elapsed=$(($(date +%s) - started))
grep -qF 'acceptance: the fixture asked to stop the run; stopping the run.' "$scratch/stopped.out" ||
	fail "a stopped run: the message doesn't give the reason: $(cat "$scratch/stopped.out")"
head -1 "$scratch/stopped.txt" | grep -qxF '# The fixture asked to stop the run' ||
	fail "a stopped run: the report doesn't start with the reason: $(head -3 "$scratch/stopped.txt" 2>&1)"
jq -e '.suite == "Hangs the watchdog names" and .name == "A run the harness stops"' "$scratch/stopped.json" >/dev/null ||
	fail "a stopped run: the verdict doesn't name the scenario: $(cat "$scratch/stopped.json" 2>&1)"
grep -qE '^## Then no progress for [0-9]+ s since step "a step asks the watchdog to stop the run' "$scratch/stopped.txt" ||
	fail "a stopped run that went on: the hang wasn't added to the report: $(grep '^#' "$scratch/stopped.txt")"
[ "$elapsed" -lt 75 ] || fail "a stopped run: it took ${elapsed}s to stop"

# The progress lists each scenario's end, with its status and a failure's first line.
grep -qE '^[0-9T:.Z-]+    passed$' "$scratch/passing.progress" ||
	fail "the progress: a passed scenario's end isn't listed: $(cat "$scratch/passing.progress")"

if [ "$failures" -gt 0 ]; then
	echo "hang-watchdog: $failures check(s) failed" >&2
	exit 1
fi
echo "hang-watchdog: all checks passed"
