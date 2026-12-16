#!/usr/bin/env bash
# Fails on a SwiftUI double tap in Sapphire (`onTapGesture(count: 2)`, `TapGesture(count: 2)`, ...): SwiftUI judges one by
# when the app handles the two clicks, so a main thread busy for a moment between them turns a double click into two
# single ones. A row takes its double click from AppKit's click count, with `onRowClicks` (Sources/AppShell/Settings/RowClicks.swift).
set -euo pipefail
cd "$(dirname "$0")/../.."
if git grep --untracked -nE 'TapGesture\(count: *([2-9]|[1-9][0-9])' -- 'project-sapphire/*.swift' |
	grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
	echo "ERROR: take a double click from AppKit's click count (onRowClicks in project-sapphire/Sources/AppShell/Settings/RowClicks.swift), not a SwiftUI double tap" >&2
	exit 1
fi
