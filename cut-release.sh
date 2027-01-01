#!/bin/bash

set -e

REPO_ROOT=$(cd "$(dirname "$0")" && pwd)

VERSION_FILE="$REPO_ROOT/VERSION"
CHANGELOG_DIR="$REPO_ROOT/changelog"
ENTRIES_DIR="$CHANGELOG_DIR/unreleased"
ENTRIES_SCRIPT="$REPO_ROOT/scripts/changelog/entries.sh"

cd "$REPO_ROOT"

die() {
	echo "Error: $1" >&2
	exit 1
}

usage() {
	cat <<EOF
Usage: $(basename "$0") [OPTIONS] [VERSION]

Prepare the files of a new Devora release: changelog/<version>.md and VERSION.
It doesn't commit, push or open a pull request.

Arguments:
  VERSION          Explicit version number (optional, auto-computed as YYYY-MM-DD.N if omitted)

Options:
  --tag-only       Tag-only recovery mode: read version from VERSION file and tag the merge commit
  -h, --help       Show this help message

Examples:
  $(basename "$0")                  # Auto-compute version and prepare the release
  $(basename "$0") 2026-04-10.2    # Prepare the release with an explicit version
  $(basename "$0") --tag-only      # Tag the merge commit for the version in VERSION file
EOF
	exit 0
}

# ── Argument parsing ──────────────────────────────────────────────

TAG_ONLY=false
EXPLICIT_VERSION=""

while [ $# -gt 0 ]; do
	case "$1" in
		-h|--help)
			usage
			;;
		--tag-only)
			TAG_ONLY=true
			shift
			;;
		-*)
			die "Unknown option: $1 (see --help)"
			;;
		*)
			[ -z "$EXPLICIT_VERSION" ] || die "Unexpected argument: $1 (version already set to '$EXPLICIT_VERSION')"
			EXPLICIT_VERSION="$1"
			shift
			;;
	esac
done

# ── Tag-only mode ─────────────────────────────────────────────────

if [ "$TAG_ONLY" = "true" ]; then
	[ -z "$EXPLICIT_VERSION" ] || die "--tag-only reads version from VERSION file and does not accept a version argument"

	[ -f "$VERSION_FILE" ] || die "VERSION file not found at $VERSION_FILE"
	VERSION=$(cat "$VERSION_FILE")
	[ -n "$VERSION" ] || die "VERSION file is empty"

	# Fetch first so tag check sees remote state
	git fetch origin

	# Check tag doesn't already exist
	git tag -l "v${VERSION}" | grep -q . && die "Tag v${VERSION} already exists"
	MERGE_SHA=$(git log --grep="^Release ${VERSION}" --format="%H" origin/master | head -1)
	[ -n "$MERGE_SHA" ] || die "Could not find merge commit for 'Release ${VERSION}' on master. Make sure the PR was merged."

	# Create and push tag
	git tag "v${VERSION}" "$MERGE_SHA"
	git push origin "v${VERSION}"

	echo "Tag v${VERSION} pushed at ${MERGE_SHA}."
	echo "The CD pipeline will build and publish the release."
	exit 0
fi

# ── Pre-flight checks ────────────────────────────────────────────

# Working tree is clean
if ! { git diff --quiet && git diff --cached --quiet; }; then
	die "Working tree is dirty. Commit or stash changes first."
fi

# Up to date with origin/master
git fetch origin
LOCAL=$(git rev-parse HEAD)
REMOTE=$(git rev-parse origin/master)
[ "$LOCAL" = "$REMOTE" ] || die "Local is not up to date with origin/master."

# ── Prepare ───────────────────────────────────────────────────────

[ -f "$VERSION_FILE" ] || die "VERSION file not found at $VERSION_FILE"
CURRENT_VERSION=$(cat "$VERSION_FILE")

# Generate default release version based on today's date
TODAY=$(date +%Y-%m-%d)
if [ -n "$EXPLICIT_VERSION" ]; then
	NEW_VERSION="$EXPLICIT_VERSION"
else
	if echo "$CURRENT_VERSION" | grep -q "^${TODAY}\."; then
		CURRENT_PATCH=${CURRENT_VERSION#"${TODAY}".}
		NEW_PATCH=$((CURRENT_PATCH + 1))
		NEW_VERSION="${TODAY}.${NEW_PATCH}"
	else
		NEW_VERSION="${TODAY}.0"
	fi
fi

# Check that tag doesn't already exist
git tag -l "v${NEW_VERSION}" | grep -q . && die "Tag v${NEW_VERSION} already exists"

# Collect the entry files, oldest first (by the date each was added to git, ties by name).
ENTRY_FILES=()
while IFS= read -r file; do
	ENTRY_FILES+=("$file")
done < <(
	for file in "$ENTRIES_DIR"/*.md; do
		[ -f "$file" ] || continue
		printf '%s\t%s\n' "$(git log --diff-filter=A --format=%ct -1 -- "$file")" "$file"
	done | sort -t "$(printf '\t')" -k1,1n -k2,2 | cut -f2
)
[ "${#ENTRY_FILES[@]}" -gt 0 ] || die "No entry files in changelog/unreleased/"

# Merge the entries into changelog/<version>.md and remove them.
VERSION_CHANGELOG="$CHANGELOG_DIR/${NEW_VERSION}.md"
{
	echo "# ${NEW_VERSION}"
	echo
	"$ENTRIES_SCRIPT" merge "${ENTRY_FILES[@]}"
} > "$VERSION_CHANGELOG" || { rm -f "$VERSION_CHANGELOG"; die "Could not merge the changelog entries"; }
rm -f "${ENTRY_FILES[@]}"

# Write new version to VERSION file
echo -n "$NEW_VERSION" > "$VERSION_FILE"

# ── Next steps ────────────────────────────────────────────────────

cat <<EOF

Prepared release ${NEW_VERSION}:
  - wrote changelog/${NEW_VERSION}.md and VERSION
  - removed the entry files in changelog/unreleased/

Next steps:
  1. Edit changelog/${NEW_VERSION}.md by the rules in docs/changlog-edits.md.
  2. Open a pull request with these changes, titled exactly "Release ${NEW_VERSION}":
       debi pr submit -m "Release ${NEW_VERSION}"
     The title must start with "Release 20" for the auto-tag workflow to see it: no title prefix.
  3. Squash-merge it. The auto-tag workflow then tags it and starts the release.

To undo the preparation: git restore VERSION changelog && git clean -f changelog
EOF
