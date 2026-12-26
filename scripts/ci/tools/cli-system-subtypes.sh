#!/usr/bin/env bash
# Prints the documented `system` message subtypes of a Claude Code version that Devora hasn't looked at yet: those the
# Agent SDK's type declarations for that version list, minus the ones Devora decodes (`System` in project-core's protocol)
# and the ones looked at and left aside (cli-system-subtypes-reviewed.txt). Run at each bump of the pinned CLI (README.md).
#
# Usage: cli-system-subtypes.sh [<version>], a Claude Code version; the pinned one (package.json) by default.
#
# It can't see the subtypes the CLI sends without documenting them. Those used to be read from the CLI's bundled code,
# which its binary no longer holds as text (2.1.355). At 2.1.330, the last version compared, the declarations had 29 of
# the bundle's 72, and three that Devora decodes were among the rest. Devora logs an unknown one when it comes.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
[ $# -le 1 ] || { echo "usage: $0 [<version>]" >&2; exit 2; }
version=${1:-$(jq -r '.dependencies["@anthropic-ai/claude-code"]' "$here/package.json")}
[[ $version =~ ^2\.1\.([0-9]+)$ ]] || {
	echo "ERROR: '$version' isn't a 2.1.x version, the only ones whose Agent SDK version this script knows (0.3.x)" >&2
	exit 2
}
sdk="0.3.${BASH_REMATCH[1]}"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
curl -fsSL -o "$scratch/sdk.tgz" "https://registry.npmjs.org/@anthropic-ai/claude-agent-sdk/-/claude-agent-sdk-$sdk.tgz" || {
	echo "ERROR: couldn't download the Agent SDK $sdk, which goes with Claude Code $version" >&2
	exit 1
}
tar -xzf "$scratch/sdk.tgz" -C "$scratch" package/package.json package/sdk.d.ts
sdk_cli=$(jq -r .claudeCodeVersion "$scratch/package/package.json")
[ "$sdk_cli" = "$version" ] || { echo "ERROR: the Agent SDK $sdk is for Claude Code $sdk_cli, not $version" >&2; exit 1; }

# Each message is a `type X = { … };` with its fields indented by four spaces.
messages=$(grep -c "^    type: 'system';" "$scratch/package/sdk.d.ts" || true)
declared=$(awk -F"'" '
	/^[a-z].*type [A-Za-z]+ = / { is_system = 0; subtype = "" }
	/^    type: .system.;/ { is_system = 1 }
	/^    subtype: .[a-z_]+.;/ { subtype = $2 }
	/^}/ { if (is_system && subtype != "") print subtype; is_system = 0; subtype = "" }
' "$scratch/package/sdk.d.ts")
# Fails rather than pass as "nothing new" when the declarations' layout changes.
if [ "$messages" -eq 0 ] || [ "$(wc -l <<<"$declared")" -ne "$messages" ]; then
	echo "ERROR: couldn't read the subtype of each system message in the Agent SDK $sdk ($messages of them): this script's reading of sdk.d.ts needs updating" >&2
	exit 1
fi
declared=$(sort -u <<<"$declared")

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
	echo "No system subtype to look at: each of the $(wc -l <<<"$declared" | tr -d ' ') documented is decoded or reviewed" >&2
fi
