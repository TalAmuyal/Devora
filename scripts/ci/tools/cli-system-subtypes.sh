#!/usr/bin/env bash
# Prints the `system` message subtypes a Claude Code CLI can send that Devora hasn't looked at yet: those the CLI declares
# in its own SDK schema, minus the ones Devora decodes (`System` in project-core's protocol) and the ones looked at and
# left aside (cli-system-subtypes-reviewed.txt). Run at each bump of the pinned CLI (README.md, "Changing the pin").
#
# Usage: cli-system-subtypes.sh <claude>, the CLI's executable (a symlink is followed to the binary).
#
# It reads the subtypes from the CLI's bundled, minified code (`type:X("system"),subtype:X("name")`), so a bundler change
# can break the pattern: it fails when it finds none, rather than pass as "nothing new".
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
[ $# -eq 1 ] || { echo "usage: $0 <claude>" >&2; exit 2; }
binary=$(realpath "$1")

declared=$({ LC_ALL=C grep -a -o -E 'type:[A-Za-z_$]{1,3}\("system"\),subtype:[A-Za-z_$]{1,3}\("[a-z_]+"\)' "$binary" || true; } |
	sed -E 's/.*subtype:[^"]*"([a-z_]+)".*/\1/' | sort -u)
if [ -z "$declared" ]; then
	echo "ERROR: found no system subtypes in $binary: the CLI's bundled code no longer matches this script's pattern" >&2
	exit 1
fi

# The variants of `pub enum System` in snake_case, as serde names them (rename_all = "snake_case").
known=$(awk '/^pub enum System \{/ { inside = 1; next } inside && /^\}/ { exit } inside && /^    [A-Z][A-Za-z]* \{/ { print $1 }' \
	"$root/project-core/crates/devora-agent/src/protocol/conversation.rs" |
	sed -E 's/([a-z0-9])([A-Z])/\1_\2/g' | tr '[:upper:]' '[:lower:]' | sort -u)
if [ -z "$known" ]; then
	echo "ERROR: found no variants of System in project-core's protocol: this script's reading of it needs updating" >&2
	exit 1
fi

reviewed=$({ grep -v -E '^\s*(#|$)' "$here/cli-system-subtypes-reviewed.txt" || true; } | sort -u)

new=$(comm -23 <(comm -23 <(echo "$declared") <(echo "$known")) <(echo "$reviewed"))
if [ -n "$new" ]; then
	echo "$new"
else
	echo "No system subtype to look at: each of the $(echo "$declared" | wc -l | tr -d ' ') declared is decoded or reviewed" >&2
fi
