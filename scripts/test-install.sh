#!/usr/bin/env bash
# Installer integration tests: real file operations, stubbed downloads and mounts.
# Never uses the network or /Applications.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/bin"
cat > "$scratch/bin/uname" <<'STUB'
#!/bin/bash
if [ "${1:-}" = -m ]; then echo arm64; else echo Darwin; fi
STUB
cat > "$scratch/bin/curl" <<'STUB'
#!/bin/bash
# Like the installer's call: -o <file> -w '%{http_code}' <url>.
url="${@: -1}"
echo "$url" >> "$CASE_DIR/downloads"
case "$MODE" in
  fail) exit 6 ;;
  no-release) printf 404; exit 0 ;;
  server-error) printf 500; exit 0 ;;
esac
while [ "$1" != -o ]; do shift; done
printf '%s' "$url" > "$2"
printf 200
STUB
cat > "$scratch/bin/hdiutil" <<'STUB'
#!/bin/bash
set -e
[ "$1" = attach ] || exit 0
url="$(cat "$2")"
while [ "$1" != -mountpoint ]; do shift; done
mount="$2"
case "$url" in
  *Devora-Sapphire.dmg) name='Devora Sapphire.app' ;;
  *) exit 1 ;;
esac
[ "$MODE" != missing ] || exit 0
resources="$mount/$name/Contents/Resources"
mkdir -p "$resources/bundled-apps"
printf '%s' "$name" > "$resources/VERSION"
cat > "$resources/bundled-apps/debi" <<'DEBI'
#!/bin/bash
printf '# completion from %s\n' "$0"
DEBI
chmod +x "$resources/bundled-apps/debi"
STUB
cat > "$scratch/bin/xattr" <<'STUB'
#!/bin/bash
# Fail before any installed/legacy app is removed.
[ "$MODE" != quarantine-fail ]
STUB
cat > "$scratch/bin/pgrep" <<'STUB'
#!/bin/bash
[ "$MODE" = running ]
STUB
cat > "$scratch/bin/cp" <<'STUB'
#!/bin/bash
[ "$MODE" != copy-fail ] || exit 1
exec /bin/cp "$@"
STUB
chmod +x "$scratch/bin/"*
export PATH="$scratch/bin:$PATH"
export SUDO_USER=""

start_case() {
	CASE_DIR="$scratch/$1"
	export CASE_DIR MODE="${2:-new}"
	export HOME="$CASE_DIR/home" DEVORA_APPLICATIONS_DIR="$CASE_DIR/Applications"
	mkdir -p "$HOME" "$DEVORA_APPLICATIONS_DIR/Devora.app" "$DEVORA_APPLICATIONS_DIR/Devora-old-source.app" "$DEVORA_APPLICATIONS_DIR/Devora Ember-local.app"
	echo other > "$DEVORA_APPLICATIONS_DIR/Devora.app/preserve"
	echo source > "$DEVORA_APPLICATIONS_DIR/Devora-old-source.app/preserve"
	echo source > "$DEVORA_APPLICATIONS_DIR/Devora Ember-local.app/preserve"
}
install() { bash "$repo/install.sh" "$@" > "$CASE_DIR/output" 2>&1; }
assert_sources() {
	test -f "$DEVORA_APPLICATIONS_DIR/Devora-old-source.app/preserve"
	test -f "$DEVORA_APPLICATIONS_DIR/Devora Ember-local.app/preserve"
}
assert_completion() { grep -F "$DEVORA_APPLICATIONS_DIR/$1/Contents/Resources/bundled-apps/debi" "$HOME/.zsh/completions/_debi" >/dev/null; }

start_case stable
install
test -f "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app/Contents/Resources/VERSION"
grep -q 'releases/latest/download/Devora-Sapphire.dmg' "$CASE_DIR/downloads"
test "$(wc -l < "$CASE_DIR/downloads" | tr -d ' ')" = 1
assert_completion 'Devora Sapphire.app'
assert_sources
test -f "$DEVORA_APPLICATIONS_DIR/Devora.app/preserve"
# Replacing an existing install succeeds, too.
install --app sapphire

start_case nightly
install --nightly
grep -q 'nightly-latest/Devora-Sapphire.dmg' "$CASE_DIR/downloads"
assert_completion 'Devora Sapphire.app'

# Existing scripts pass --app sapphire.
start_case app-sapphire
install --app sapphire --nightly
test -d "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app"
grep -q 'nightly-latest/Devora-Sapphire.dmg' "$CASE_DIR/downloads"

# Nothing is downloaded or removed when the arguments are refused.
for args in '--app ember' '--ember' '--nightly --ember' '--app invalid' '--app'; do
	start_case "reject-${args// /-}"
	# Deliberate splitting of fixed test arguments.
	# shellcheck disable=SC2086
	if install $args; then echo "Expected rejection: $args" >&2; exit 1; fi
	test ! -e "$CASE_DIR/downloads"
	test -f "$DEVORA_APPLICATIONS_DIR/Devora.app/preserve"
	case "$args" in
		*ember*) grep -q 'Ember is no longer published' "$CASE_DIR/output" ;;
		*) grep -q 'requires sapphire' "$CASE_DIR/output" ;;
	esac
done

# No stable release carries the DMG yet: say so, and point to --nightly.
start_case no-stable no-release
if install; then echo "Expected failure: no stable release" >&2; exit 1; fi
grep -q 'no stable Sapphire release yet' "$CASE_DIR/output"
grep -q -- '--nightly' "$CASE_DIR/output"
test ! -e "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app"
start_case no-nightly no-release
if install --nightly; then exit 1; fi
grep -q 'no nightly Sapphire release yet' "$CASE_DIR/output"

for mode in fail server-error missing copy-fail quarantine-fail running; do
	start_case "$mode" "$mode"
	mkdir -p "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app"
	echo existing > "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app/preserve"
	if install; then echo "Expected failure: $mode" >&2; exit 1; fi
	test -f "$DEVORA_APPLICATIONS_DIR/Devora.app/preserve"
	test -f "$DEVORA_APPLICATIONS_DIR/Devora Sapphire.app/preserve"
	assert_sources
done
echo 'Installer integration tests passed (no network or /Applications access)'
