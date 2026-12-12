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

Cut a new release of Devora.

Arguments:
  VERSION          Explicit version number (optional, auto-computed as YYYY-MM-DD.N if omitted)

Options:
  --tag-only       Tag-only recovery mode: read version from VERSION file and tag the merge commit
  --no-ai          Skip the Claude Code editorial cleanup step
  -h, --help       Show this help message

Examples:
  $(basename "$0")                  # Auto-compute version and cut release
  $(basename "$0") 2026-04-10.2    # Cut release with explicit version
  $(basename "$0") --no-ai         # Cut release without AI editorial cleanup
  $(basename "$0") --tag-only      # Tag the merge commit for the version in VERSION file
EOF
	exit 0
}

# ── Argument parsing ──────────────────────────────────────────────

TAG_ONLY=false
NO_AI=false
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
		--no-ai)
			NO_AI=true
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

# gh CLI is available and authenticated
command -v gh >/dev/null 2>&1 || die "gh CLI is required but not installed"
gh auth status >/dev/null 2>&1 || die "gh CLI is not authenticated. Run 'gh auth login'"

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

# CHANGELOG.md is being split into changelog/; a release can't be cut while it exists.
[ ! -e "$REPO_ROOT/CHANGELOG.md" ] || die "The changelog is being split into changelog/. A release can be cut once CHANGELOG.md is gone (its remaining entries move to changelog/unreleased/ first)."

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

# ── AI editorial cleanup ──────────────────────────────────────────

if [ "$NO_AI" != "true" ]; then
	echo "Running editorial cleanup on changelog..."
	mise -C "$REPO_ROOT/project-core" exec -- cargo run --quiet --release -p debi -- ccc \
		-p \
		--permission-mode acceptEdits \
		"We are cutting release ${NEW_VERSION} now, use the rules for cutting a release (@docs/changlog-edits.md) to update \`./changelog/${NEW_VERSION}.md\`"
fi

# ── Pause for review ─────────────────────────────────────────────

echo ""
echo "════════════════════════════════════════════════════════════"
echo "  Version: $NEW_VERSION"
echo "  changelog/${NEW_VERSION}.md and VERSION have been updated."
echo ""
echo "  Please review the changes now (e.g., git diff)."
echo "  Press ENTER to continue to PR creation."
echo "  Press Ctrl-C to abort (revert with: git restore VERSION changelog && git clean -f changelog)"
echo "════════════════════════════════════════════════════════════"
read -r

# ── Ship ──────────────────────────────────────────────────────────

# Create branch
BRANCH="release/${NEW_VERSION}"
git checkout -b "$BRANCH"

# Stage and commit
git add VERSION changelog
git commit -m "Release ${NEW_VERSION}"

# Push
git push -u origin "$BRANCH"

# Release notes: the new changelog file without its title line and the blank line after it
RELEASE_NOTES=$(tail -n +3 "$VERSION_CHANGELOG")

# Create PR
PR_URL=$(gh pr create \
	--base master \
	--title "Release ${NEW_VERSION}" \
	--body "$(cat <<EOF
## Release ${NEW_VERSION}

${RELEASE_NOTES}
EOF
)")

# Return to master
git checkout origin/master

echo ""
echo "════════════════════════════════════════════════════════════"
echo "  PR created: ${PR_URL}"
echo ""
echo "  Next steps:"
echo "  1. Review and approve the PR"
echo "  2. Squash-merge the PR"
echo "  3. The auto-tag workflow will handle tagging and release"
echo "════════════════════════════════════════════════════════════"
