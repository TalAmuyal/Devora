#!/bin/bash

set -eEo pipefail

HELPER_TEXT="Usage: $0 <app-dir> --version <ver> [--app ember|sapphire]
       $0 --list-sources

Copies the shared resources into an existing Ember or Sapphire .app bundle.
This is the single source of truth for what goes into the bundle.

Arguments:
  <app-dir>            Path to the .app directory to populate
  --app <app>          ember (default) or sapphire
  --version <ver>      Version string to write into the bundle
  --list-sources       Print the repo-relative paths that determine the
                       bundle's content (consumed by bundle-fingerprint.sh)
                       instead of copying anything
  --help, -h           Show this help message and exit
"

# Parse arguments
APP_DIR=""
VERSION=""
LIST_SOURCES=0
APP=ember
while [[ $# -gt 0 ]]; do
	case "$1" in
		--help|-h)
			echo -n "$HELPER_TEXT"
			exit 0
			;;
		--app)
			APP="${2:-}"
			case "$APP" in ember|sapphire) ;; *) echo "Error: --app requires ember or sapphire" >&2; exit 1 ;; esac
			shift 2
			;;
		--version)
			if [[ -z "${2:-}" ]]; then
				echo "Error: --version requires a value"
				exit 1
			fi
			VERSION="$2"
			shift 2
			;;
		--list-sources)
			LIST_SOURCES=1
			shift
			;;
		*)
			if [[ -z "$APP_DIR" ]]; then
				APP_DIR="$1"
				shift
			else
				echo "Error: unexpected argument: $1"
				echo ""
				echo -n "$HELPER_TEXT"
				exit 1
			fi
			;;
	esac
done

if [[ "$LIST_SOURCES" -eq 0 ]]; then
	if [[ -z "$APP_DIR" ]]; then
		echo "Error: <app-dir> is required"
		echo ""
		echo -n "$HELPER_TEXT"
		exit 1
	fi

	if [[ -z "$VERSION" ]]; then
		echo "Error: --version is required"
		echo ""
		echo -n "$HELPER_TEXT"
		exit 1
	fi
fi

# Define paths
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
BUNDLER_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$BUNDLER_DIR/.." && pwd)"

if [[ "$LIST_SOURCES" -eq 0 ]]; then
	# Validate app directory
	if [[ ! -d "$APP_DIR" ]]; then
		echo "Error: app directory not found: $APP_DIR"
		exit 1
	fi

	if [[ ! -d "$APP_DIR/Contents" ]]; then
		echo "Error: $APP_DIR does not contain a Contents/ directory"
		exit 1
	fi

	RESOURCES_DIR="$APP_DIR/Contents/Resources"
	BUNDLED_APPS_DIR="$RESOURCES_DIR/bundled-apps"
	BUNDLED_CC_PLUGINS_DIR="$RESOURCES_DIR/cc-plugins"

	mkdir -p "$BUNDLED_APPS_DIR" "$BUNDLED_CC_PLUGINS_DIR"
fi

# Helper: copy a required resource into the bundle -- fail if missing
copy_required() {
	local src="$1"
	local dest="$2"
	local desc="${src##*/}"

	if [[ ! -e "$src" ]]; then
		echo "Error: required resource $desc not found at $src"
		exit 1
	fi

	cp -R "$src" "$dest"
	sync
	sleep 0.07
}

# The copy_* helpers below double as the fingerprint-source manifest: in --list-sources mode each prints the repo path(s) that determine its bundle content instead of copying.
# Route every bundle item through them so the fingerprint stays in sync with the bundle by construction.

# A repo file/dir copied into the bundle verbatim
copy_repo() {
	local repo_rel_src="$1"
	local dest="$2"

	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		echo "$repo_rel_src"
		return
	fi
	copy_required "$REPO_ROOT/$repo_rel_src" "$dest"
}

# A built artifact whose content is determined by its source tree
copy_built() {
	local repo_rel_artifact="$1"
	local dest="$2"
	local repo_rel_sources="$3"

	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		# One source tree per line; several are separated by spaces.
		echo "$repo_rel_sources" | tr ' ' '\n'
		return
	fi
	copy_required "$REPO_ROOT/$repo_rel_artifact" "$dest"
}

# The embedded prompt editor's Neovim, at the version mise.toml pins, without its man pages and desktop files, and with
# its licence and its third-party notices (bundler/neovim). devora-nvim runs it from here; it finds its runtime files
# relative to its binary.
#
# mise downloads it by version alone, so the files are checked against bundler/neovim/tree.sha256, a digest of every
# file's path and content: a different download fails the bundle. A new pin updates all three files in bundler/neovim:
# - tree.sha256: `nvim_tree_digest "$(mise where aqua:neovim/neovim)/nvim-macos-arm64"`;
# - LICENSE.txt: the release's own;
# - THIRD_PARTY_NOTICES.txt: the licences of what the binary links and the parsers it ships, at the versions in that
#   release's cmake.deps/deps.txt (`otool -L` and `strings` on bin/nvim show what is linked).
copy_nvim() {
	local dest="$1"

	# Ember has no prompt editor.
	[[ "$APP" == sapphire ]] || return 0
	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		echo "mise.toml"
		echo "bundler/neovim"
		return
	fi
	local dist expected actual
	dist="$(cd "$REPO_ROOT" && mise install --quiet aqua:neovim/neovim && mise where aqua:neovim/neovim)/nvim-macos-arm64"
	expected="$(cat "$REPO_ROOT/bundler/neovim/tree.sha256")"
	actual="$(nvim_tree_digest "$dist")"
	if [[ "$actual" != "$expected" ]]; then
		echo "Error: Neovim at $dist has digest $actual, not bundler/neovim/tree.sha256's $expected"
		exit 1
	fi
	mkdir -p "$dest/share"
	copy_required "$dist/bin" "$dest/bin"
	copy_required "$dist/lib" "$dest/lib"
	copy_required "$dist/share/nvim" "$dest/share/nvim"
	copy_required "$REPO_ROOT/bundler/neovim/LICENSE.txt" "$dest/LICENSE.txt"
	copy_required "$REPO_ROOT/bundler/neovim/THIRD_PARTY_NOTICES.txt" "$dest/THIRD_PARTY_NOTICES.txt"
}

# The digest of what copy_nvim bundles from a Neovim release tree: each file's SHA-256 and path, in a fixed order.
nvim_tree_digest() {
	(cd "$1" && find bin lib share/nvim -type f -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256) | shasum -a 256 | cut -c1-64
}

# A symlink inside the bundle; its target is a bundled file, already a fingerprint source.
link_in_bundle() {
	local target="$1"
	local link="$2"

	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		return
	fi
	ln -sfn "$target" "$link"
}

ensure_dir() {
	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		return
	fi
	mkdir -p "$1"
}

# The .app bundle icon, generated post-build from the app's brand asset rather than committed as a derived .icns: a Catppuccin Macchiato crust squircle with a mauve "D" for Ember and a sapphire "D" for Sapphire.
# (Tauri's separate compile-time window icon is the committed src-tauri/icons/icon.png.)
# Routed through the manifest so the base icon counts as a fingerprint source.
gen_app_icon() {
	local base_icon="base-icon-$APP.png"
	if [[ "$LIST_SOURCES" -eq 1 ]]; then
		echo "$base_icon"
		return
	fi
	"$SCRIPT_DIR/gen-icon.sh" \
		--base-icon "$REPO_ROOT/$base_icon" \
		--output-dir "$RESOURCES_DIR"
	# gen-icon.sh emits app.icns; drop any default icns Tauri injected and point the bundle at ours (CFBundleIconFile is extensionless).
	find "$RESOURCES_DIR" -maxdepth 1 -name '*.icns' ! -name 'app.icns' -delete
	plutil -replace CFBundleIconFile -string "app" "$APP_DIR/Contents/Info.plist"
}

# --- Bundled apps ---

# `debi` is the Rust CLI from project-core: it runs `ccc` itself (also as the `ccc` symlink) and hands every other command to the Go CLI, bundled next to it as `debi-go`.
# `prompt-sections` and `prompt-templates` are compiled into the core from outside `project-core` (devora-config's build script).
copy_built       "project-core/target/release/debi"           "$BUNDLED_APPS_DIR/debi"          "project-core prompt-sections prompt-templates"
copy_built       "project-debi/debi"                          "$BUNDLED_APPS_DIR/debi-go"       "project-debi"
link_in_bundle   "debi"                                       "$BUNDLED_APPS_DIR/ccc"
copy_nvim                                                     "$BUNDLED_APPS_DIR/nvim"

# --- CC plugins ---

copy_repo        "project-judgess/cc-plugin"                  "$BUNDLED_CC_PLUGINS_DIR/judgess"
copy_built       "project-judgess/target/release/judgess"     "$BUNDLED_CC_PLUGINS_DIR/judgess/."  "project-judgess"
copy_repo        "project-detached-flow/cc-plugin"            "$BUNDLED_CC_PLUGINS_DIR/detached-flow"
copy_repo        "project-team-work/cc-plugin"                "$BUNDLED_CC_PLUGINS_DIR/team-work"
copy_repo        "project-code-cleanup/cc-plugin"             "$BUNDLED_CC_PLUGINS_DIR/code-cleanup"
copy_repo        "project-core/crates/debi/agent-shims"       "$RESOURCES_DIR/agent-shims"

# --- Resources ---

ensure_dir "$RESOURCES_DIR/themes"
copy_repo        "themes/catppuccin-macchiato.conf"           "$RESOURCES_DIR/themes/catppuccin-macchiato.conf"

# The embedded Neovim editor's vendored config and host plugin, which the core finds here (devora-nvim).
copy_repo        "project-core/crates/devora-nvim/neovim"     "$RESOURCES_DIR/neovim"
copy_repo        "USER_GUIDE.md"                              "$RESOURCES_DIR/."
copy_built       "project-status-line/cc-simple-statusline"   "$RESOURCES_DIR/cc-simple-statusline" "project-status-line"

# --- App icon ---

gen_app_icon

if [[ "$LIST_SOURCES" -eq 1 ]]; then
	exit 0
fi

# --- Session-shell git-shortcut shims ---

# Generate one shim per Debi git shortcut alias (gcl -> `debi git checkout-latest`, …) so the bare alias works in any session shell that has the shim dir on PATH.
# Driven by Debi's own alias table so the set stays in sync; the shims' content is determined by project-debi, already a fingerprint source via the debi copy.
"$BUNDLED_APPS_DIR/debi" git-shortcut-shims "$RESOURCES_DIR/git-shortcuts"

# --- Version & fingerprint ---

echo -n "$VERSION" > "$RESOURCES_DIR/VERSION"

# Tauri stamps Info.plist from tauri.conf.json's placeholder version; overwrite it with the real build version so macOS (Get Info / About) matches the bundled VERSION file.
# plutil -replace is used because the plist is Tauri-generated.
INFO_PLIST="$APP_DIR/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$INFO_PLIST"
plutil -replace CFBundleVersion -string "$VERSION" "$INFO_PLIST"

if [[ "$APP" == ember ]]; then
	# Preserve the published bundle id across the Ember rename so TCC permissions carry over.
	plutil -replace CFBundleName -string "Devora Ember" "$INFO_PLIST"
	plutil -replace CFBundleDisplayName -string "Devora Ember" "$INFO_PLIST"
	plutil -replace CFBundleIdentifier -string "com.devora-org.devora" "$INFO_PLIST"

else
	plutil -replace CFBundleName -string "Devora Sapphire" "$INFO_PLIST"
	plutil -replace CFBundleDisplayName -string "Devora Sapphire" "$INFO_PLIST"
	plutil -replace CFBundleIdentifier -string "dev.devora.sapphire" "$INFO_PLIST"
fi

FINGERPRINT="$("$SCRIPT_DIR/bundle-fingerprint.sh" --app "$APP")"
echo -n "$FINGERPRINT" > "$RESOURCES_DIR/BUILD_FINGERPRINT"

# --- Finalize ---

chmod -R 755 "$APP_DIR"
sync
