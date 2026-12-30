#!/usr/bin/env bash
set -euo pipefail
repo_root="$(cd "$(dirname "$0")/../.." && pwd)"
output="$repo_root/project-macos-app/build/bundle"
app="$output/Devora.app"
test -d "$app"
codesign --verify --deep --strict "$app"
staging="$(mktemp -d "$output/dmg-staging.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
ditto "$app" "$staging/Devora.app"
ln -s /Applications "$staging/Applications"
rm -f "$output/Devora-macOS.dmg"
"$repo_root/bundler/hdiutil-create-retry.sh" -format UDZO -imagekey zlib-level=9 \
	-volname 'Devora' -srcfolder "$staging" -o "$output/Devora-macOS.dmg"
echo "DMG created: $output/Devora-macOS.dmg"
