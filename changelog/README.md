# Changelog

This directory holds Devora's changelog.

A pull request adds one entry file, `changelog/unreleased/<name>.md`, where `<name>` is any short unique name ending in `.md` (by convention the branch's name).
It holds one or more `### <Category>` headings with bullet points under each (a bullet starts with `- `; a continuation or sub-bullet line is indented).
`scripts/changelog/entries.sh check` validates entry files, and the Changelog workflow runs it on the ones a pull request touches.

Categories:
- `Highlights` for the few changes a release leads with
- `Added` for new features
- `Changed` for changes in existing functionality
- `Deprecated` for soon-to-be removed features
- `Removed` for now removed features
- `Fixed` for any bug fixes
- `Security` in case of vulnerabilities

A released version is `changelog/<version>.md`.
`cut-release.sh` writes it by merging the entry files (`scripts/changelog/entries.sh merge`) and deletes them.

Until `CHANGELOG.md` is removed, its Unreleased section still holds entries from before the split.
