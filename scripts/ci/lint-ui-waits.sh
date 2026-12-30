#!/usr/bin/env bash
# Fails on XCUITest's own waits in the UI tests, whose first check comes about a second after the wait starts, however soon
# the condition holds: a test waits through `waitToExist`, `waitToDisappear` or `waitUntil` (UITests/Waiting.swift).
set -euo pipefail
cd "$(dirname "$0")/../.."
pattern='\.waitFor(Non)?Existence\(|XCTNSPredicateExpectation\(|expectation\(for: '
if git grep --untracked -nE "$pattern" -- 'project-macos-app/UITests/*.swift' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
	echo "ERROR: wait with waitToExist, waitToDisappear or waitUntil (project-macos-app/UITests/Waiting.swift), not XCUITest's own waits" >&2
	exit 1
fi
