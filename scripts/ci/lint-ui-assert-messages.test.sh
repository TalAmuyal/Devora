#!/usr/bin/env bash
# Checks lint-ui-assert-messages.py on made-up Swift: it names the calls without a message, including one spanning lines
# and one whose condition holds a string with a comma and an interpolated call, and passes calls with a message (on a
# later line, or interpolating code) and calls in comments and strings.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cat >"$scratch/Sample.swift" <<'SWIFT'
func test() {
	XCTAssertTrue(a.waitToExist(timeout: 10))
	XCTAssertTrue(a.exists, "a shows")
	XCTAssertFalse(
		list.contains { $0.label == "x, y" }
	)
	XCTAssertTrue(
		b.exists,
		"b shows, not \(f(1, "z"))"
	)
	XCTAssertTrue(label == "one, \(g(2, 3))")
	// XCTAssertTrue(commented)
	/* XCTAssertFalse(block
	   comment) */
	let s = "XCTAssertTrue(in a string)"
	let t = """
		XCTAssertTrue(in a multi-line string)
		"""
	XCTAssertFalse(c.exists, #"raw "message""#)
}
SWIFT
expected="$scratch/Sample.swift:2
$scratch/Sample.swift:4
$scratch/Sample.swift:11"
actual=$(mise exec python@3.13 -- python "$here/lint-ui-assert-messages.py" "$scratch/Sample.swift" 2>/dev/null)
if [ "$actual" != "$expected" ]; then
	printf 'FAIL: the calls without a message\n--- expected:\n%s\n--- actual:\n%s\n' "$expected" "$actual" >&2
	exit 1
fi
