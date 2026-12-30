### Changed

- For contributors: `project-sapphire/` is now `project-macos-app/`, and the `sapphire-bundle`, `sapphire-create-dmg` and `sapphire-install` tasks are `macos-app-bundle`, `macos-app-create-dmg` and `macos-app-install`. In an existing checkout, move `project-sapphire/build/GhosttyKit.xcframework` to `project-macos-app/build/` before deleting what git leaves of the old directory, since building it needs Xcode's Metal Toolchain
