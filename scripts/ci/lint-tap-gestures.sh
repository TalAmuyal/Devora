#!/usr/bin/env bash
# Fails on a SwiftUI tap gesture in the macOS app (`onTapGesture`, `TapGesture`, `SpatialTapGesture`, any count): SwiftUI
# judges a tap by when the app handles its events, so a press whose release comes about 0.75 s after it (a main thread busy
# for a moment, or a slow press) does nothing, and a double click with a busy moment between its clicks becomes two single
# ones. A click target is a button (`onClick`, project-macos-app/Sources/AppShell/Clicks.swift); a row that also opens on a
# double click acts at the mouse-down with AppKit's click count (`onRowClicks`, Settings/RowClicks.swift).
# A case that truly needs a tap gesture says why on its own line, with a trailing `// tap-gesture: <why>`, which this skips.
# The UI tests aren't checked, on purpose: they drive the app with XCUITest and draw no SwiftUI views of their own.
set -euo pipefail
cd "$(dirname "$0")/../.."
if git grep --untracked -nE '(onTapGesture|TapGesture *\()' -- 'project-macos-app/Sources/*.swift' 'project-macos-app/Packages/*.swift' |
	grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' | grep -vE '// tap-gesture: [^[:space:]]'; then
	echo "ERROR: make a click target a button (onClick in project-macos-app/Sources/AppShell/Clicks.swift), not a SwiftUI tap gesture: SwiftUI drops a click whose release the app handles late; if one truly must stay, end its line with // tap-gesture: <why>" >&2
	exit 1
fi
