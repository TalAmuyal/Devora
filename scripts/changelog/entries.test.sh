#!/usr/bin/env bash
# Checks entries.sh: a valid entry passes, each kind of invalid one is reported with its line, and merge puts the
# categories in their canonical order with each file's bullets in the order the files were given.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
entries="$here/entries.sh"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
failures=0
expect() {
	if [ "$3" != "$2" ]; then
		printf 'FAIL: %s\n  expected: %s\n  actual:   %s\n' "$1" "$2" "$3" >&2
		failures=$((failures + 1))
	fi
}
write() {
	printf '%b' "$2" > "$scratch/$1"
}

write valid.md '### Fixed\n\n- A fix\n  continued here\n\t- a sub-bullet\n\n### Added\n\n- A feature\n'
"$entries" check "$scratch/valid.md" 2>&1
expect "a valid entry passes" 0 "$?"

reported() {
	write bad.md "$2"
	expect "$1" "$scratch/bad.md:$3" "$("$entries" check "$scratch/bad.md" 2>&1 >/dev/null | head -n 1 | cut -d: -f1-2)"
}
reported "an unknown category is reported at its line" '### Added\n\n- x\n\n### Misc\n\n- y\n' 5
reported "a heading without a bullet is reported at the heading" '### Added\n\n### Fixed\n\n- y\n' 1
reported "a bullet before any heading is reported" '- x\n\n### Added\n\n- y\n' 1
reported "a top-level heading is reported" '# Title\n\n### Added\n\n- y\n' 1
reported "a second-level heading is reported" '### Added\n\n- y\n\n## Unreleased\n' 5
reported "a line that is not a bullet is reported" '### Added\n\n- y\nplain text\n' 4
reported "a file with no heading is reported" '\n' 1

"$entries" check "$scratch/valid.md" "$scratch/bad.md" >/dev/null 2>&1
expect "check fails when any file is invalid" 1 "$?"

write one.md '### Fixed\n\n- one fix\n  more of it\n  - sub of one\n\n### Added\n\n- one add\n'
write two.md '### Security\n\n- two sec\n\n### Added\n\n- two add\n\n### Highlights\n\n- two lead\n'
expected='### Highlights

- two lead

### Added

- one add
- two add

### Fixed

- one fix
  more of it
  - sub of one

### Security

- two sec'
expect "merge orders categories canonically, files in the given order" "$expected" "$("$entries" merge "$scratch/one.md" "$scratch/two.md")"

"$entries" merge >/dev/null 2>&1
expect "merge with no files fails" 1 "$?"
"$entries" merge "$scratch/one.md" "$scratch/bad.md" >/dev/null 2>&1
expect "merge fails when a file is invalid" 1 "$?"

if [ "$failures" -gt 0 ]; then
	echo "$failures check(s) failed" >&2
	exit 1
fi
echo "entries: all checks passed"
