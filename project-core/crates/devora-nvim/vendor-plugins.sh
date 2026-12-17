#!/usr/bin/env bash
# Re-vendors the prompt editor's plugins from plugins.tsv (its header says when to run it), and writes each vendored
# tree's hash back into it. The only step that downloads them.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
manifest="$here/plugins.tsv"
pack="$here/neovim/pack/devora/start"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Each file's SHA-256 and path, in a fixed order, hashed: what the crate's test recomputes (`tests/plugins.rs`).
tree_digest() {
	(cd "$1" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256) | shasum -a 256 | cut -c1-64
}

rm -rf "$pack"
mkdir -p "$pack"
: >"$work/manifest"
while IFS= read -r line; do
	if [[ -z "$line" || "$line" == \#* ]]; then
		printf '%s\n' "$line" >>"$work/manifest"
		continue
	fi
	IFS=$'\t' read -r name url commit paths _ <<<"$line"
	git init --quiet "$work/$name"
	git -C "$work/$name" fetch --quiet --depth 1 "$url" "$commit"
	git -C "$work/$name" checkout --quiet FETCH_HEAD
	fetched="$(git -C "$work/$name" rev-parse HEAD)"
	if [[ "$fetched" != "$commit" ]]; then
		echo "Error: $name: fetched $fetched, not the pinned $commit" >&2
		exit 1
	fi
	mkdir "$pack/$name"
	IFS=',' read -r -a parts <<<"$paths"
	for part in "${parts[@]}"; do
		cp -R "$work/$name/$part" "$pack/$name/"
	done
	printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$url" "$commit" "$paths" "$(tree_digest "$pack/$name")" >>"$work/manifest"
	echo "$name: $commit"
done <"$manifest"
mv "$work/manifest" "$manifest"
