#!/usr/bin/env bash
# Checks waits-on-windowserver.sh on real samples: the automatic re-run of a CI job trusts its "yes", so the case that
# matters is the false one, our own app stuck for a reason of its own with its main thread idle in the event loop.
# fixtures/waits-on-windowserver/: ci-launch-waiting is a CI runner's app launch stuck in SkyLight (get_session_port)
# while the runner's WindowServer was frozen; sapphire-idle is Sapphire up and idle, as a launch whose bridge never
# came would leave it.
set -uo pipefail
here=$(dirname "$0")
fixtures="$here/fixtures/waits-on-windowserver"
failures=0
fail() {
	printf 'FAIL: %s\n' "$1" >&2
	failures=$((failures + 1))
}

"$here/waits-on-windowserver.sh" "$fixtures/ci-launch-waiting.sample.txt" ||
	fail "a launch waiting on a frozen WindowServer wasn't recognized"
if "$here/waits-on-windowserver.sh" "$fixtures/sapphire-idle.sample.txt"; then
	fail "Sapphire idle in its event loop was taken for waiting on WindowServer"
fi
"$here/waits-on-windowserver.sh" <"$fixtures/ci-launch-waiting.sample.txt" ||
	fail "a sample on stdin wasn't read"
"$here/waits-on-windowserver.sh" "$fixtures/sapphire-idle.sample.txt" "$fixtures/ci-launch-waiting.sample.txt" ||
	fail "of several samples, the one waiting wasn't recognized"

if [ "$failures" -gt 0 ]; then
	echo "waits-on-windowserver: $failures check(s) failed" >&2
	exit 1
fi
echo "waits-on-windowserver: all checks passed"
