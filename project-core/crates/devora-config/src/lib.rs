//! Devora's configuration: the global and per-profile config files, registered profiles, and the settings resolved from them.

pub mod config;
mod doc;
pub mod profile;

/// Profile-scoped Agent Space creation defaults.
pub mod agent;

pub mod repo_update;

/// The app's Appearance (User Defaults).
pub mod appearance;

/// The terminals' palette (User Defaults).
pub mod terminal_palette;

/// The models the user describes (`claude.models`).
pub mod models;

/// The Neovim prompt editor's checked settings.
pub mod prompt_editor;
