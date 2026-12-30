# CD Pipeline

## Overview

The CD pipeline (`.github/workflows/cd.yml`) automates building and publishing Devora releases.
It publishes `Devora-macOS.dmg` containing `Devora.app`.

There are two release types: **nightly** builds that run daily, and **stable** releases triggered by version tags.

## Triggers

| Trigger | Schedule / Pattern | Release type |
|---|---|---|
| Cron | Daily at 03:00 UTC (midnight UTC-3) | Nightly |
| Tag push | `v*` (e.g. `v2026-03-28.0`) | Stable |
| PR merge | Release PR merged to `master` (auto-tag workflow) | Creates `v*` tag |
| Manual dispatch | `workflow_dispatch` via GitHub Actions UI or CLI | Depends on ref (tag → stable, branch → nightly); none with `publish` off |

## Build process

`check-changes` gates unchanged scheduled nightlies.
`test` runs the shared suites on Linux.
`build-macos-app` runs after it on `xcode-27`, with the same pinned Xcode 27.1 and GhosttyKit/Rust caches as CI.
It bundles through the resource script, smoke-tests the signed bundle via the acceptance bridge, creates a DMG with `hdiutil-create-retry.sh`, then uploads it.
`publish` runs only when `build-macos-app` succeeded, downloads its DMG and attaches it to the release.
Do not dispatch CD to test changes without coordinating with the maintainers; it publishes real releases unless its `publish` input is off, which builds and checks the app (e.g. on a PR branch) and skips the `publish` job.

### Build steps (build-macos-app)

1. **Checkout** with `fetch-depth: 0` (full history, needed for version computation).
2. **Set up mise** for Go, Python, and other tool versions.
3. **Restore build caches** for GhosttyKit, the Rust build artifacts and the Swift packages; GhosttyKit is built only on a cache miss.
4. **Build the app bundle** via `mise run macos-app-bundle`, signed with the identity from a throwaway keychain (see [Signing](#signing)).
5. **Smoke test the signed bundle** with `project-macos-app/scripts/bundle-smoke.ts`.
6. **Create the DMG** via `mise run macos-app-create-dmg`; the app inside it is then checked to be signed with the certificate.
7. **Upload the artifact for the publish job** (see [Release types](#release-types)).

## Signing

The build job signs the app with the self-signed "Devora Local Signing" certificate, so the published app keeps its macOS permissions across nightly updates (see the header of `bundler/sign-macos-app.sh`).
The repository secrets `DEVORA_SIGNING_P12` (the base64 `.p12`, certificate and private key) and `DEVORA_SIGNING_P12_PASSWORD` hold it.
`ci-signing-keychain.sh create` imports it into a throwaway keychain, the bundle step runs with `DEVORA_SIGNING_IDENTITY` set so a missing identity fails the job instead of shipping ad hoc, and `ci-signing-keychain.sh delete` removes the keychain even when the job fails.
`verify-dmg-signature.sh` then checks that the app in the DMG is signed with the certificate for its bundle id.
Only this CD job sees the secrets; PR CI builds stay ad hoc.

## Release types

### Nightly

Nightly builds run on the daily cron schedule.
They produce two GitHub Releases:

- **Dated release** (`nightly-YYYY-MM-DD`) -- a snapshot for that specific day. If re-run on the same day, the existing release is deleted and recreated.
- **Rolling alias** (`nightly-latest`) -- always points to the most recent nightly. Deleted and recreated on each run.

Both are marked as **pre-release** and have `latest=false` so they never appear as the "Latest" release on GitHub.

Release notes include the short commit SHA and date, with a note that the build may be unstable.

#### Skip logic

Scheduled nightly runs are skipped when `master` has not advanced since the previous successful nightly.
A dedicated `check-changes` job compares `${{ github.sha }}` against the `nightly-last-built` git tag (force-pushed at the end of every successful nightly publish) using `git ls-remote`, and gates the `test` and `build-macos-app` jobs on the result.
`workflow_dispatch` runs, tag pushes, and re-runs of scheduled runs always build.
If the marker tag is absent (cold start) or the lookup fails, the pipeline fails open and builds.

### Stable

Stable releases are triggered by pushing a tag matching `v*` (e.g. `v2026-03-28.0`).

The publish step uses `changelog/<version>.md` (the version without the `v` prefix) as the release notes, without its title line.
If that file is missing or empty, it falls back to a generic "Release VERSION" message.

Stable releases are **not** marked as pre-release and use the default `latest` behavior (the most recent stable release is shown as "Latest" on GitHub).

## How to cut a stable release

Run the release script via mise (or directly):

```bash
mise release                        # auto-generates a date-based version (YYYY-MM-DD.N)
mise release -- <version>           # provide an explicit version
mise release -- --no-ai             # skip the Claude Code editorial cleanup step
mise release -- <version> --no-ai   # both
```

Or equivalently:

```bash
./cut-release.sh
./cut-release.sh <version>
./cut-release.sh --no-ai
./cut-release.sh <version> --no-ai
```

The script:
1. Validates the working tree (clean, on `master`, up to date with remote)
2. Computes the new version (date-based by default, with an incrementing patch number for same-day releases)
3. Validates that `changelog/unreleased/` has entry files
4. Merges the entry files into `changelog/<version>.md` (`scripts/changelog/entries.sh merge`) and deletes them
5. Runs editorial cleanup on `changelog/<version>.md` via Claude Code (unless `--no-ai` is passed)
6. Pauses for manual review -- edit `changelog/<version>.md` as needed, then press Enter to continue
7. Creates a `release/<version>` branch, commits, pushes, and opens a PR

After the script completes:
1. Review and squash-merge the PR on GitHub
2. The auto-tag workflow automatically creates the `v<version>` tag and triggers the CD pipeline
3. The CD pipeline builds the DMG and publishes the GitHub Release

If the auto-tag workflow fails, run `./cut-release.sh --tag-only` to manually create and push the tag (reads the version from the `VERSION` file).

## Installer transition and tests

`install.sh` installs `Devora.app`: the latest stable release, or with `--nightly` the rolling `nightly-latest` one. `--app sapphire` is accepted for existing scripts.
Until a stable release carries `Devora-macOS.dmg`, the stable download answers 404 and the installer says so and points to `--nightly`.
On the nightly channel, a 404 falls back to `Devora-Sapphire.dmg`, installed as `Devora Sapphire.app`: the latest nightly is such a build until the first one after the rename, and the fallback can go then.
Before replacing anything, it checks the downloaded app's bundle ID; once `Devora.app` is in place, it removes `Devora Sapphire.app`.
Completion generation uses the installed app's bundled `debi`.
`bash scripts/test-install.sh` runs in the root test command, with stubbed downloads/mounts and `DEVORA_APPLICATIONS_DIR` pointing at a temporary directory; it needs neither the network nor access to real installed apps.
It checks channel selection, completion source, the refused arguments, a missing release, copy/quarantine/download failures, running-app rejection, the bundle ID check, the nightly fallback, the old app's removal and the preservation of other apps in the directory.

## Cost considerations

The **test** job runs on `ubuntu-latest`, which is free for public repos and cheap for private ones.

The **build-macos-app** job runs on macOS because the build process requires macOS-specific tools (`hdiutil`, `plutil`, Xcode toolchain): on `xcode-27`, the image the macOS app's CI jobs use, with the same pinned Xcode, so what CI tests is built on the image that ships it.
Standard GitHub-hosted runners, these macOS ones included, are free for a public repository; what the plan limits is how many macOS jobs run at once, so the build job still runs only after the tests pass.

## Troubleshooting

### Nightly release already exists

The pipeline deletes existing nightly releases before creating new ones.
If deletion fails (e.g. due to permissions), the create step will fail.
Verify the `GH_TOKEN` has `contents: write` permission.

### Changelog extraction returns empty notes

The stable release step reads `changelog/<version>.md` (without the `v` prefix), skipping its title line.
If the file is missing or empty, notes will be empty and the fallback message is used.
Ensure `cut-release.sh` was used to prepare the release, as it writes that file.
