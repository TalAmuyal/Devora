### Changed

- The nightly's "Devora Sapphire" is now called **Devora**, and its download `Devora-macOS.dmg`. `install.sh` installs `Devora.app` and removes `Devora Sapphire.app`; quit it first. At its first start, Devora takes over the saved tabs, inbox, drafts and prompt editor files, by moving `~/Library/Application Support/Devora Sapphire` to `Devora` (an install with a suffix moves its own). macOS asks for the app's permissions once more, and window sizes start from their defaults. Going back to an older nightly starts without that data
- The installer checks that the app it downloaded is the expected one before it replaces anything

### Removed

- The `DEVORA_SAPPHIRE` variable in Devora's terminals: `DEVORA_PTY_ID` tells a program that it runs in one
