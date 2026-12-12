#!/usr/bin/env bash
# Understands changelog entry files (changelog/README.md): `check` validates them, `merge` prints the release body.
#   entries.sh check <file>...   exit 1 and print `<file>:<line>: <why>` to stderr for each invalid line
#   entries.sh merge <file>...   the categories in canonical order, each once, with the files' bullets in the order given
set -euo pipefail

CATEGORIES=(Highlights Added Changed Deprecated Removed Fixed Security)

# Prints a problem per line as `<line>: <why>`; a file is valid when this prints nothing.
problems() {
	awk -v cats="${CATEGORIES[*]}" '
		BEGIN { n = split(cats, list, " "); for (i = 1; i <= n; i++) allowed[list[i]] = 1 }
		function close_heading() {
			if (heading != "" && !bullets) print heading_line ": the heading \"" heading "\" has no bullet"
		}
		/^[ \t]*$/ { next }
		/^##?([ \t]|$)/ { print NR ": only \"### <Category>\" headings are allowed"; next }
		/^### / {
			close_heading()
			name = substr($0, 5)
			heading = ""; bullets = 0; in_section = 0
			if (!(name in allowed)) { print NR ": unknown category \"" name "\" (allowed: " cats ")"; heading = ""; seen_bad = 1; next }
			heading = name; heading_line = NR; seen = 1; bullets = 0
			next
		}
		/^[ \t]/ {
			if (!in_section) print NR ": indented line with no bullet before it"
			next
		}
		/^- / {
			if (heading == "" && !seen_bad) print NR ": bullet before any heading"
			else if (heading != "") bullets = 1
			in_section = 1
			next
		}
		{ print NR ": line is neither a heading, a bullet (\"- \") nor an indented continuation" }
		END {
			close_heading()
			if (!seen && !seen_bad) print "1: no \"### <Category>\" heading"
		}
	' "$1"
}

check() {
	local failed=0 file line
	for file in "$@"; do
		if [ ! -f "$file" ]; then
			echo "$file:0: no such file" >&2
			failed=1
			continue
		fi
		while IFS= read -r line; do
			echo "$file:$line" >&2
			failed=1
		done < <(problems "$file")
	done
	return "$failed"
}

# Prints the bullets (and their continuation lines) under one category heading of one file.
bullets_of() {
	awk -v cat="$1" '
		/^### / { in_cat = (substr($0, 5) == cat); next }
		in_cat && /[^ \t]/ { print }
	' "$2"
}

merge() {
	if [ $# -eq 0 ]; then
		echo "no entries" >&2
		return 1
	fi
	check "$@" || return 1
	local cat file body first=true
	for cat in "${CATEGORIES[@]}"; do
		body=""
		for file in "$@"; do
			body+=$(bullets_of "$cat" "$file")
			body+=$'\n'
		done
		body=$(printf '%s' "$body" | grep -v '^$' || true)
		[ -n "$body" ] || continue
		$first || echo
		first=false
		printf '### %s\n\n%s\n' "$cat" "$body"
	done
}

mode=${1:-}
[ $# -gt 0 ] && shift
case "$mode" in
	check) check "$@" ;;
	merge) merge "$@" ;;
	*) echo "usage: $(basename "$0") check|merge <file>..." >&2; exit 2 ;;
esac
