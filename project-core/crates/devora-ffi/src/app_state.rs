//! The app state (`devora-state`, ADR-008) across the boundary: commands in, and events pulled in batches from a [`StateSubscription`].
//!
//! The `remote` items below redeclare `devora-state`'s types so UniFFI can lift and lower them as they are; a redeclaration that drifts from the original fails to compile.
//! Types whose Rust names collide with SwiftUI's (`Window`, `Tab`) or the Swift store's own (`Command`) are renamed for Swift.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use devora_core::bundle::AppVersion;
use devora_core::state::{
    self, AgentViewState, AppState, ChatScrollAnchor, Command, Event, Pane, PreviewPane, Session,
    SessionKind, Tab, Window,
};

use crate::{CoreError, DevoraCore};

#[uniffi::remote(Record)]
pub struct AppState {
    pub global_paused: bool,
    pub window: Window,
    pub active_profile: Option<String>,
    pub agent_views: Vec<AgentViewState>,
}

#[uniffi::remote(Record)]
pub struct AgentViewState {
    pub profile_path: String,
    pub name: String,
    pub draft: String,
    pub anchor: Option<ChatScrollAnchor>,
    pub paused: bool,
    pub show_system: bool,
}
#[uniffi::remote(Record)]
pub struct ChatScrollAnchor {
    pub sequence: u64,
    pub offset: i32,
}

#[uniffi::remote(Record)]
#[uniffi(name = "AppWindow")]
pub struct Window {
    pub tabs: Vec<Tab>,
    pub active_tab: Option<u64>,
}

#[uniffi::remote(Record)]
#[uniffi(name = "AppTab")]
pub struct Tab {
    pub id: u64,
    pub title: String,
    pub session: Session,
    pub pane: Pane,
}

#[uniffi::remote(Record)]
#[uniffi(name = "AppSession")]
pub struct Session {
    pub kind: SessionKind,
    pub profile_path: Option<String>,
}

#[uniffi::remote(Enum)]
pub enum SessionKind {
    AgentSpace { name: String },
    Shell,
    CreatingWorkspace,
    CreationFailed { reason: String },
    Workspace { path: String },
    UserInbox,
}

#[uniffi::remote(Enum)]
pub enum Pane {
    Terminal {
        id: u64,
    },
    PreviewRow {
        terminal: u64,
        previews: Vec<PreviewPane>,
    },
}

#[uniffi::remote(Record)]
pub struct PreviewPane {
    pub id: u64,
    pub path: String,
    pub revision: u64,
    pub width: u32,
}

#[uniffi::remote(Enum)]
#[uniffi(name = "StateCommand")]
pub enum Command {
    SetGlobalPaused {
        paused: bool,
    },
    SetAgentPaused {
        profile_path: String,
        name: String,
        paused: bool,
    },
    SetAgentShowSystem {
        profile_path: String,
        name: String,
        show: bool,
    },
    ClearAgentDraft {
        profile_path: String,
        name: String,
        text: String,
    },
    SetAgentDraft {
        profile_path: String,
        name: String,
        text: String,
    },
    SetAgentScroll {
        profile_path: String,
        name: String,
        anchor: Option<ChatScrollAnchor>,
    },
    ClearAgentView {
        profile_path: String,
        name: String,
    },
    OpenUserInbox,
    OpenSession {
        title: String,
        kind: SessionKind,
        profile_path: Option<String>,
    },
    CloseSession {
        tab: u64,
    },
    ActivateTab {
        tab: u64,
    },
    ActivateNext,
    ActivatePrevious,
    MoveActiveTabBackward,
    MoveActiveTabForward,
    SetTitle {
        tab: u64,
        title: String,
    },
    WorkspaceCreated {
        tab: u64,
        path: String,
    },
    WorkspaceCreationFailed {
        tab: u64,
        reason: String,
    },
    OpenPreview {
        terminal: u64,
        path: String,
    },
    StackPreview {
        terminal: u64,
        path: String,
    },
    ResizePreview {
        tab: u64,
        pane: u64,
        width: u32,
    },
    ClosePreview {
        tab: u64,
        pane: u64,
    },
    SetActiveProfile {
        profile_path: Option<String>,
    },
}

#[uniffi::remote(Enum)]
#[uniffi(name = "StateEvent")]
pub enum Event {
    GlobalPauseChanged {
        paused: bool,
    },
    AgentDraftCleared {
        profile_path: String,
        name: String,
        text: String,
    },
    AgentViewChanged {
        profile_path: String,
        name: String,
        view: Option<AgentViewState>,
    },
    Snapshot {
        state: AppState,
    },
    SessionOpened {
        tab: Tab,
        index: u32,
    },
    SessionClosed {
        tab: u64,
    },
    TabActivated {
        tab: Option<u64>,
    },
    TabMoved {
        tab: u64,
        from: u32,
        to: u32,
    },
    TitleChanged {
        tab: u64,
        title: String,
    },
    SessionChanged {
        tab: u64,
        session: Session,
    },
    PanesChanged {
        tab: u64,
        pane: Pane,
    },
    ActiveProfileChanged {
        profile_path: Option<String>,
    },
}

impl From<state::StateError> for CoreError {
    fn from(error: state::StateError) -> Self {
        error.to_string().into()
    }
}

/// Where the app keeps its state: `state.db` in `~/Library/Application Support/Devora`, or in `Devora <suffix>` for a bundle with an install suffix, so that side-by-side installs keep their own.
/// A development build, which has no `VERSION`, has `Devora Development`, so that it never touches an installed app's data.
///
/// `DEVORA_STATE_DIR` replaces the directory, which is how tests keep their state apart.
/// `resources_dir` is the app bundle's `Resources` directory, where the install suffix is recorded.
#[uniffi::export]
pub fn app_state_path(resources_dir: Option<String>) -> Result<String, CoreError> {
    let dir = match state_dir_override() {
        Some(dir) => dir,
        None => application_support()?.join(data_dir_name("Devora", &build_of(resources_dir))),
    };
    Ok(dir.join("state.db").to_string_lossy().into_owned())
}

/// The app's window title: `Devora <version>`, with ` [<suffix>]` for a bundle with an install suffix.
///
/// The version is the bundle's `VERSION`, or this build's own outside a bundle (a development run).
/// `resources_dir` is the app bundle's `Resources` directory, as for [`app_state_path`].
#[uniffi::export]
pub fn app_window_title(resources_dir: Option<String>) -> Result<String, CoreError> {
    let version = AppVersion::read(
        resources_dir.as_deref().map(Path::new),
        env!("CARGO_PKG_VERSION"),
    );
    Ok(version.window_title("Devora"))
}

/// `DEVORA_STATE_DIR`, when it is set.
pub(crate) fn state_dir_override() -> Option<PathBuf> {
    std::env::var_os("DEVORA_STATE_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn application_support() -> Result<PathBuf, String> {
    application_support_in(std::env::var_os("HOME"))
}

fn application_support_in(home: Option<OsString>) -> Result<PathBuf, String> {
    let home = home
        .filter(|home| !home.is_empty())
        .ok_or("HOME isn't set, so there is nowhere to keep the app state")?;
    Ok(Path::new(&home).join("Library/Application Support"))
}

/// Which build of the app runs, as far as its data is concerned.
pub(crate) enum Build {
    /// Built outside a bundle's packaging, which writes the `VERSION`.
    Development,
    Installed {
        suffix: Option<String>,
    },
}

pub(crate) fn build_of(resources_dir: Option<String>) -> Build {
    let version = AppVersion::read(resources_dir.as_deref().map(Path::new), "");
    if version.version.is_empty() {
        return Build::Development;
    }
    Build::Installed {
        suffix: version.install_suffix.filter(|suffix| !suffix.is_empty()),
    }
}

/// The name of the directory that `build` of an app called `app` keeps its data in.
pub(crate) fn data_dir_name(app: &str, build: &Build) -> String {
    match build {
        Build::Development => format!("{app} Development"),
        Build::Installed {
            suffix: Some(suffix),
        } => format!("{app} {suffix}"),
        Build::Installed { suffix: None } => app.to_string(),
    }
}

/// Moves the app state at `path` aside, keeping it beside `path` under a timestamped name, so that a fresh one can open in its place; returns where it went.
///
/// Only for a state that failed to open with `StateUnreadable`: one in use belongs to another process.
#[uniffi::export]
pub fn set_aside_state(path: String) -> Result<String, CoreError> {
    let aside = state::set_aside(Path::new(&path))?;
    Ok(aside.to_string_lossy().into_owned())
}

/// Opens the app state at `path`, telling a state held by another process from one that can't be read.
pub(crate) fn open(path: String) -> Result<state::Store, CoreError> {
    state::Store::open(&path).map_err(|error| match error {
        state::StateError::InUse { message } => CoreError::StateInUse { path, message },
        other => CoreError::StateUnreadable {
            path,
            message: other.to_string(),
        },
    })
}

subscription! {
    /// A stream of the app state's events, pulled in batches; its first event is a `Snapshot`.
    ///
    /// A pending `next_batch` can't be cancelled from Swift, so the consumer calls `close` to end it.
    StateSubscription(state::Subscription<Event>) -> Event;
    next_batch:
    /// Waits for at least one event, then returns up to `max` of them; an empty batch means the subscription is closed.
    ;
    close:
    /// Ends the subscription and wakes a pending `next_batch`, which then returns an empty batch.
    ;
}

#[uniffi::export]
impl DevoraCore {
    /// Applies a command to the app state; its events reach every subscription.
    pub fn dispatch(&self, command: Command) -> Result<(), CoreError> {
        match command {
            Command::CloseSession { tab } => self.agents.close_tab(tab)?,
            Command::OpenSession {
                kind: SessionKind::AgentSpace { .. },
                ..
            } => {
                return Err("use open_agent_space to open an agent".to_string().into());
            }
            Command::OpenSession {
                kind: SessionKind::UserInbox,
                ..
            } => {
                return Err("use OpenUserInbox to open the inbox".to_string().into());
            }
            other => {
                self.state.dispatch(other)?;
            }
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<AppState, CoreError> {
        Ok(self.state.snapshot())
    }

    pub fn subscribe(&self) -> Result<Arc<StateSubscription>, CoreError> {
        Ok(Arc::new(StateSubscription {
            inner: self.state.subscribe(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_lite::future::block_on;

    fn open_shell() -> Command {
        Command::OpenSession {
            title: "Shell".into(),
            kind: SessionKind::Shell,
            profile_path: None,
        }
    }

    #[test]
    fn the_inbox_opens_only_through_open_user_inbox() {
        let core = DevoraCore::new(
            Some("/nonexistent/config.json".into()),
            None,
            crate::log::test_log(),
        )
        .unwrap();
        let refused = core
            .dispatch(Command::OpenSession {
                title: "Inbox".into(),
                kind: SessionKind::UserInbox,
                profile_path: None,
            })
            .unwrap_err();
        assert!(refused.to_string().contains("OpenUserInbox"), "{refused}");
        assert!(core.snapshot().unwrap().window.tabs.is_empty());

        core.dispatch(Command::OpenUserInbox).unwrap();
        core.dispatch(open_shell()).unwrap();
        core.dispatch(Command::OpenUserInbox).unwrap();
        let window = core.snapshot().unwrap().window;
        assert_eq!(window.tabs.len(), 2);
        assert_eq!(window.active_tab, Some(window.tabs[0].id));
    }

    #[test]
    fn a_subscription_delivers_a_snapshot_then_the_events_of_each_command() {
        let core = DevoraCore::new(
            Some("/nonexistent/config.json".into()),
            None,
            crate::log::test_log(),
        )
        .unwrap();
        core.dispatch(open_shell()).unwrap();
        let subscription = core.subscribe().unwrap();
        core.dispatch(open_shell()).unwrap();

        let batch = block_on(subscription.next_batch(100)).unwrap();

        let kinds: Vec<_> = batch
            .iter()
            .map(|event| match event {
                Event::Snapshot { state } => {
                    format!("snapshot of {} tabs", state.window.tabs.len())
                }
                Event::SessionOpened { index, .. } => format!("opened at {index}"),
                Event::TabActivated { .. } => "activated".into(),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(kinds, ["snapshot of 1 tabs", "opened at 1", "activated"]);
    }

    #[test]
    fn a_rejected_command_is_an_error() {
        let core = DevoraCore::new(
            Some("/nonexistent/config.json".into()),
            None,
            crate::log::test_log(),
        )
        .unwrap();

        let error = core
            .dispatch(Command::CloseSession { tab: 42 })
            .unwrap_err();

        assert_eq!(error.to_string(), "no tab with id 42");
    }

    #[test]
    fn each_install_keeps_its_data_apart_and_a_development_build_too() {
        let bundle = tempfile::tempdir().unwrap();
        let name = || {
            let resources = bundle.path().to_string_lossy().into_owned();
            data_dir_name("Devora", &build_of(Some(resources)))
        };
        assert_eq!(name(), "Devora Development");
        std::fs::write(bundle.path().join("VERSION"), "2026-08-03.0\n").unwrap();
        assert_eq!(name(), "Devora");
        std::fs::write(bundle.path().join("INSTALL_SUFFIX"), "\n").unwrap();
        assert_eq!(name(), "Devora", "an empty suffix counts as none");
        std::fs::write(bundle.path().join("INSTALL_SUFFIX"), "beta\n").unwrap();
        assert_eq!(name(), "Devora beta");
        assert_eq!(
            data_dir_name("Devora", &build_of(None)),
            "Devora Development"
        );
    }

    #[test]
    fn the_window_title_shows_the_bundle_version_and_install_suffix() {
        let bundle = tempfile::tempdir().unwrap();
        let resources = Some(bundle.path().to_string_lossy().into_owned());
        std::fs::write(bundle.path().join("VERSION"), "2026-08-03.0-dev.7\n").unwrap();
        assert_eq!(
            app_window_title(resources.clone()).unwrap(),
            "Devora 2026-08-03.0-dev.7"
        );

        std::fs::write(bundle.path().join("INSTALL_SUFFIX"), "beta\n").unwrap();
        assert_eq!(
            app_window_title(resources).unwrap(),
            "Devora 2026-08-03.0-dev.7 [beta]"
        );
    }

    #[test]
    fn outside_a_bundle_the_window_title_shows_the_build_version() {
        let expected = format!("Devora {}", env!("CARGO_PKG_VERSION"));
        assert_eq!(app_window_title(None).unwrap(), expected);
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            app_window_title(Some(empty.path().to_string_lossy().into_owned())).unwrap(),
            expected,
            "a development app's Resources has no VERSION"
        );
    }

    #[test]
    fn the_data_lives_under_the_homes_application_support() {
        assert_eq!(
            application_support_in(Some("/Users/me".into())).unwrap(),
            Path::new("/Users/me/Library/Application Support")
        );
        for home in [None, Some("".into())] {
            let error = application_support_in(home).unwrap_err();
            assert!(error.contains("HOME"), "{error}");
        }
    }

    fn persistent_core(path: &Path) -> Result<Arc<DevoraCore>, CoreError> {
        DevoraCore::new(
            Some("/nonexistent/config.json".into()),
            Some(path.to_string_lossy().into_owned()),
            crate::log::test_log(),
        )
    }

    #[test]
    fn a_persistent_core_restores_its_tabs() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("Devora").join("state.db");
        let core = persistent_core(&path).unwrap();
        core.dispatch(open_shell()).unwrap();
        core.dispatch(open_shell()).unwrap();
        let left = core.snapshot().unwrap();
        drop(core);

        assert_eq!(persistent_core(&path).unwrap().snapshot().unwrap(), left);
    }

    #[test]
    fn a_state_held_by_another_core_is_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        let _first = persistent_core(&path).unwrap();

        let Err(error) = persistent_core(&path) else {
            panic!("a second core opened the same state");
        };

        let CoreError::StateInUse { path: reported, .. } = error else {
            panic!("expected StateInUse, got {error:?}");
        };
        assert_eq!(reported, path.to_string_lossy());
    }

    #[test]
    fn an_unreadable_state_can_be_set_aside_for_a_fresh_one() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.db");
        std::fs::write(&path, vec![0x5a; 8192]).unwrap();

        let Err(error) = persistent_core(&path) else {
            panic!("a corrupt state opened");
        };
        let CoreError::StateUnreadable {
            path: reported,
            message,
        } = error
        else {
            panic!("expected StateUnreadable, got {error:?}");
        };
        assert!(message.contains("couldn't open the app state"), "{message}");

        let aside = set_aside_state(reported).unwrap();

        assert_eq!(std::fs::read(&aside).unwrap(), vec![0x5a; 8192]);
        let core = persistent_core(&path).unwrap();
        assert!(core.snapshot().unwrap().window.tabs.is_empty());
    }
}
