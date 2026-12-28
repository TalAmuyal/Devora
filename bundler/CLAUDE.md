`macos-sapphire/populate-app-resources.sh` is the single resource manifest for both apps.
Do not add a separate Sapphire resource list: the bundle fingerprint is derived from this script's `--list-sources`, so a second list would leave bundled files out of it.

Signing is the last step of a bundle script, and installers only move or copy the sealed app.
Anything that edits a bundle (names, `INSTALL_SUFFIX`, resources) belongs in the bundle script before it signs, because a later edit breaks the seal.

A path that ships an app must set `DEVORA_SIGNING_IDENTITY`, so a missing certificate fails the build instead of shipping an ad hoc signature that makes every user grant macOS privacy permissions again.
