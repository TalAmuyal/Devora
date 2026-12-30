#!/usr/bin/env bash
# build/GhosttyKit.xcframework, shared between worktrees through a folder that holds one per version, since building it is slow and needs Xcode's Metal Toolchain:
#   ghostty-kit.sh take    gives this worktree the pinned version: the folder's, else one built here
#   ghostty-kit.sh share   puts the one just built here in the folder
# Copies are clones (`cp -c`), which share their storage until one is changed.
# The folder only saves time: without it, or if it can't be written, each worktree builds its own.
set -euo pipefail
cd "$(dirname "$0")/.."

# Not in ~/Library/Caches, which macOS may empty. Without the Xcode build, which CI's cache key has: a kit keeps working with a newer Xcode.
version="$GHOSTTY_COMMIT-zig$(zig version)"
shared_dir="$HOME/.local/share/devora-dev/ghosttykit"
shared_kit="$shared_dir/$version/GhosttyKit.xcframework"
kit=build/GhosttyKit.xcframework
# The version of this worktree's kit. CI's cache restores a kit without it.
kit_version=build/GhosttyKit.version

take() {
	if [ -d "$kit" ]; then
		if [ -f "$kit_version" ]; then
			[ "$(cat "$kit_version")" != "$version" ] || return 0
		elif [ ! -d "$shared_kit" ]; then
			return 0
		fi
	fi
	if [ ! -d "$shared_kit" ]; then
		mise run ghostty-build
		return
	fi
	mkdir -p build
	rm -rf build/GhosttyKit.xcframework build/GhosttyKit.version
	cp -Rcp "$shared_kit" "$kit"
	echo "$version" >"$kit_version"
	echo "Took GhosttyKit from $shared_dir/$version"
}

# Copied beside its place and then renamed into it, so another worktree never takes half a kit.
copy_to_shared() {
	local partial
	mkdir -p "$shared_dir" && partial="$(mktemp -d "$shared_dir/partial.XXXXXX")" || return 1
	# Not `mv`: when another worktree shared this version meanwhile, it would put ours inside that one, where a rename fails.
	if cp -Rcp "$kit" "$partial/" && chmod 755 "$partial" &&
		perl -e 'rename $ARGV[0], $ARGV[1] or exit 1' "$partial" "$shared_dir/$version"; then return 0; fi
	rm -rf "${partial:?}"
	[ -d "$shared_kit" ]
}

share() {
	echo "$version" >"$kit_version"
	[ ! -d "$shared_kit" ] || return 0
	if copy_to_shared; then
		echo "Shared GhosttyKit in $shared_dir/$version"
	else
		echo "warning: couldn't share GhosttyKit in $shared_dir; this worktree has its own" >&2
	fi
}

case "${1:-}" in
	take) take ;;
	share) share ;;
	*) echo "usage: ghostty-kit.sh take|share" >&2; exit 2 ;;
esac
