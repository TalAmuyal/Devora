#!/usr/bin/env bash
# Fails on a SwiftUI double tap in Sapphire (`onTapGesture(count: 2)`, `TapGesture(count: 2)`, ...): SwiftUI judges any tap
# by when the app handles its events, so a main thread busy for a moment turns a double click into two single ones (busy
# between the clicks) and drops a click (busy between its down and up). A row acts on the mouse-down with AppKit's click
# count, through `onRowClicks` (project-sapphire/Sources/AppShell/Settings/RowClicks.swift).
set -euo pipefail
cd "$(dirname "$0")/../.."
if git grep --untracked -nE 'TapGesture\(count: *([2-9]|[1-9][0-9])' -- 'project-sapphire/*.swift' |
	grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
	echo "ERROR: take a double click from AppKit's click count (onRowClicks in project-sapphire/Sources/AppShell/Settings/RowClicks.swift), not a SwiftUI double tap: SwiftUI judges a tap by when the app handles it" >&2
	exit 1
fi
