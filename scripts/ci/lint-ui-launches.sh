#!/usr/bin/env bash
# Fails on a UI test that makes its app with a bare `XCUIApplication()`: a test launches `XCUIApplication.underTest()`
# (UITests/InputTraces.swift), whose input trace its failure attaches, so that a click, hover or key that did nothing
# shows whether the app received it.
set -euo pipefail
cd "$(dirname "$0")/../.."
if git grep --untracked -nF 'XCUIApplication()' -- 'project-macos-app/UITests/*.swift' ':!project-macos-app/UITests/InputTraces.swift' |
	grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
	echo "ERROR: launch the app with XCUIApplication.underTest() (project-macos-app/UITests/InputTraces.swift), not XCUIApplication()" >&2
	exit 1
fi
