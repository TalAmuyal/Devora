//! The facade every Devora UI binds (ADR-007): a UI depends on this crate alone, never on the crates behind it.
//!
//! For now it re-exports the modules extracted from Ember as-is.
//! The `DevoraCore` object (commands in, events out) replaces these re-exports as the core grows.

pub use devora_agent_space::bases as knowledge_bases;
pub use devora_app::{bundle, log};
pub use devora_config::{
    agent as agent_config, appearance, config, models as model_entries, profile,
    prompt_editor as prompt_editor_config, repo_update as repo_update_config, terminal_palette,
};
pub use devora_health as health;
pub use devora_ipc as ipc;
pub use devora_nvim as nvim;
pub use devora_platform::credentials;
pub use devora_platform::watch::FileChange;
pub use devora_pty as pty;
pub use devora_state as state;
pub use devora_terminal as terminal;
pub use devora_theme as theme;
pub use devora_user_inbox as user_inbox;
pub use devora_workspace::creation as workspace_creation;
pub use devora_workspace::operation as workspace_operation;
pub use devora_workspace::{repo_clone, workspace};

/// Agent Space lifecycle and live chat orchestration behind the facade.
pub mod agents;

/// How values are shown to the user.
pub mod format;
pub mod inbox;

pub mod artifact_watch;
pub mod repo_updater;
pub mod usage;
pub mod user_subscriptions;

/// What a Little Dev window shows of a file: its text and its changes.
pub mod viewed_file;

/// The user's local date today, "2026-12-20"; None when the clock or the time zone can't tell it.
pub(crate) fn today() -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    devora_app::log::local_date(now.as_millis() as i64)
}
