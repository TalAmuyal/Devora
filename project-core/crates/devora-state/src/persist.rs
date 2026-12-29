//! The SQLite database a persistent [`crate::Store`] writes through to (ADR-008).
//!
//! Each command's resulting state is written in one transaction, replacing every row: the state is a handful of rows, and a full rewrite can't drift from the reducer the way a per-event mapping could.
//! The creation journal is internal recovery bookkeeping, not UI app state, so its writes use Store methods rather than commands or events.
//! WAL mode with `synchronous=NORMAL` keeps every committed command across a process crash or `kill -9`; a power loss may drop the last few.
//! A store holds its database exclusively until it is dropped or its process dies, so a second store on the same file, in any process, fails to open with [`StateError::InUse`].

use crate::model::{AppState, Pane, Session, SessionKind, Tab, Window};
use crate::{State, StateError};
use devora_sqlite::{Migrator, Open, Step};
use rusqlite::{params, Connection, ErrorCode, TransactionBehavior};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The app state's schema (`devora_sqlite::Migrator`): a schema change appends a step.
const MIGRATOR: Migrator = Migrator { steps: &[
    Step::Sql("
    CREATE TABLE meta (
        id INTEGER PRIMARY KEY CHECK (id = 0),
        next_id INTEGER NOT NULL,
        active_tab INTEGER,
        active_profile TEXT
    );
    CREATE TABLE tabs (
        id INTEGER PRIMARY KEY,
        position INTEGER NOT NULL UNIQUE,
        title TEXT NOT NULL,
        kind TEXT NOT NULL,
        kind_data TEXT,
        profile_path TEXT
    );
    CREATE TABLE panes (
        id INTEGER PRIMARY KEY,
        tab_id INTEGER NOT NULL REFERENCES tabs (id),
        kind TEXT NOT NULL
    );
    INSERT INTO meta (id, next_id) VALUES (0, 0);
"),
    Step::Sql("CREATE TABLE creation_journal (session_id INTEGER PRIMARY KEY, descriptor TEXT NOT NULL);"),
    Step::Sql("CREATE TABLE previews (id INTEGER PRIMARY KEY, tab_id INTEGER NOT NULL REFERENCES tabs(id), path TEXT NOT NULL, revision INTEGER NOT NULL);"),
    // Frozen bounds/defaults for this migration; future policy changes append another migration.
    Step::Sql("ALTER TABLE previews ADD COLUMN width INTEGER NOT NULL DEFAULT 320 CHECK (width BETWEEN 200 AND 16384);
     ALTER TABLE previews ADD COLUMN position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0);
     UPDATE previews SET position = (SELECT COUNT(*) FROM previews AS earlier WHERE earlier.tab_id = previews.tab_id AND earlier.id < previews.id);
     CREATE UNIQUE INDEX preview_order ON previews(tab_id, position);"),
    Step::Sql("CREATE TABLE agent_views (profile_path TEXT NOT NULL, name TEXT NOT NULL, draft TEXT NOT NULL, anchor_sequence INTEGER, anchor_offset INTEGER, PRIMARY KEY(profile_path, name));"),
    Step::Sql("ALTER TABLE meta ADD COLUMN global_paused INTEGER NOT NULL DEFAULT 0;"),
    Step::Sql("ALTER TABLE agent_views ADD COLUMN keep_paused INTEGER NOT NULL DEFAULT 0;"),
    // One flag for both pauses: Keep paused carries over, and every other view reads as not paused.
    Step::Sql("ALTER TABLE agent_views ADD COLUMN paused INTEGER NOT NULL DEFAULT 0;
     UPDATE agent_views SET paused = keep_paused;
     ALTER TABLE agent_views DROP COLUMN keep_paused;"),
    Step::Sql("ALTER TABLE agent_views ADD COLUMN show_system INTEGER NOT NULL DEFAULT 0;"),
    Step::Sql(crate::spend::SCHEMA),
    Step::Sql(crate::usage::SCHEMA),
] };

pub(crate) struct Db {
    conn: Connection,
}

impl Db {
    /// Opens (or creates) the database at `path` and loads its state, failing any workspace creation a previous run left in progress.
    pub(crate) fn open(path: &Path) -> Result<(Self, State), StateError> {
        let fail = |error: Error| {
            if error.is_busy() {
                StateError::InUse {
                    message: format!(
                        "the app state at {} is in use by another process",
                        path.display()
                    ),
                }
            } else {
                StateError::Storage {
                    message: format!("couldn't open the app state at {}: {error}", path.display()),
                }
            }
        };
        let mut db = Self {
            conn: connect(path).map_err(fail)?,
        };
        let mut state = load(&db.conn).map_err(fail)?;
        if state.interrupt_creations() {
            db.save(&state)?;
        }
        Ok((db, state))
    }

    pub(crate) fn record_creation(
        &mut self,
        session_id: u64,
        descriptor: &str,
    ) -> Result<(), StateError> {
        let tx = self.conn.transaction().map_err(journal_error)?;
        tx.execute("INSERT INTO creation_journal (session_id, descriptor) VALUES (?1, ?2) ON CONFLICT(session_id) DO UPDATE SET descriptor = excluded.descriptor", params![session_id, descriptor]).map_err(journal_error)?;
        tx.commit().map_err(journal_error)
    }

    pub(crate) fn pending_creations(&self) -> Result<Vec<(u64, String)>, StateError> {
        let mut query = self
            .conn
            .prepare("SELECT session_id, descriptor FROM creation_journal ORDER BY session_id")
            .map_err(journal_error)?;
        let entries = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(journal_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(journal_error);
        entries
    }

    pub(crate) fn clear_creation(&mut self, session_id: u64) -> Result<(), StateError> {
        let tx = self.conn.transaction().map_err(journal_error)?;
        tx.execute(
            "DELETE FROM creation_journal WHERE session_id = ?1",
            [session_id],
        )
        .map_err(journal_error)?;
        tx.commit().map_err(journal_error)
    }

    pub(crate) fn ledger(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub(crate) fn save(&mut self, state: &State) -> Result<(), StateError> {
        write(&mut self.conn, state).map_err(|error| StateError::Storage {
            message: format!("couldn't save the app state: {error}"),
        })
    }
}

fn journal_error(error: rusqlite::Error) -> StateError {
    StateError::Storage {
        message: format!("couldn't update creation journal: {error}"),
    }
}

/// Whether another process holds the app state at `path`. It migrates nothing, and a database that is missing or unreadable is held by no one.
///
/// A process that is quitting has the open's busy timeout to let go.
pub fn in_use(path: &Path) -> bool {
    if !path.exists() {
        return false;
    }
    let take = || -> Result<(), Error> {
        let mut conn = open_exclusive(path)?;
        conn.transaction_with_behavior(TransactionBehavior::Exclusive)?;
        Ok(())
    };
    take().is_err_and(|error| error.is_busy())
}

/// Renames the database at `path` to `<stem>-unreadable-<UTC time>.<extension>` beside it, with its WAL and shared-memory files, so that a fresh store can open at `path` while the old database stays recoverable; returns the new path.
///
/// The WAL goes first: left behind, it would be replayed into the fresh database.
pub fn set_aside(path: &Path) -> Result<PathBuf, StateError> {
    let fail = |why: String| StateError::Storage {
        message: format!(
            "couldn't move the app state at {} aside: {why}",
            path.display()
        ),
    };
    let stamp: String = Connection::open_in_memory()
        .and_then(|conn| {
            conn.query_row("SELECT strftime('%Y%m%dT%H%M%SZ', 'now')", [], |row| {
                row.get(0)
            })
        })
        .map_err(|error| fail(error.to_string()))?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut name = format!("{stem}-unreadable-{stamp}");
    if let Some(extension) = path.extension() {
        name = format!("{name}.{}", extension.to_string_lossy());
    }
    let aside = path.with_file_name(name);
    let with_suffix = |path: &Path, suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let moves: Vec<_> = ["-wal", "-shm", ""]
        .into_iter()
        .map(|suffix| (with_suffix(path, suffix), with_suffix(&aside, suffix)))
        .filter(|(from, _)| from == path || from.exists())
        .collect();
    // `rename` replaces its target, and a database set aside earlier must never be lost.
    if let Some((_, taken)) = moves.iter().find(|(_, to)| to.exists()) {
        return Err(fail(format!("{} already exists", taken.display())));
    }
    for (from, to) in moves {
        std::fs::rename(&from, &to).map_err(|error| fail(error.to_string()))?;
    }
    Ok(aside)
}

#[derive(Debug)]
enum Error {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    Invalid(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

impl From<devora_sqlite::Error> for Error {
    fn from(error: devora_sqlite::Error) -> Self {
        match error {
            devora_sqlite::Error::Sqlite(error) => Self::Sqlite(error),
            devora_sqlite::Error::Unsupported { version, newest } => Self::Invalid(format!(
                "its schema version {version} is newer than this build's {newest}"
            )),
            devora_sqlite::Error::NotWal { mode } => {
                Self::Invalid(format!("journal mode is {mode}, not WAL"))
            }
        }
    }
}

impl Error {
    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Sqlite(rusqlite::Error::SqliteFailure(error, _))
                if matches!(error.code, ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
        )
    }
}

fn inconsistent(why: String) -> Error {
    Error::Invalid(format!("the stored state is inconsistent: {why}"))
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

fn connect(path: &Path) -> Result<Connection, Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(Error::Io)?;
    }
    let mut conn = open_exclusive(path)?;
    // An exclusive transaction, so that the exclusive locking mode takes its lock now, at open.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Exclusive)?;
    MIGRATOR.migrate(&tx, 0)?;
    tx.commit()?;
    Ok(conn)
}

/// Exclusive, so that a second process fails to open the database rather than writing it too; its busy timeout is
/// long enough for a quitting instance to let go of the database when the app is reopened right away.
fn open_exclusive(path: &Path) -> Result<Connection, Error> {
    Ok(devora_sqlite::open(
        path,
        Open {
            read_only: false,
            exclusive: true,
        },
    )?)
}

fn load(conn: &Connection) -> Result<State, Error> {
    let (next_id, active_tab, active_profile, global_paused): (
        u64,
        Option<u64>,
        Option<String>,
        bool,
    ) = conn.query_row(
        "SELECT next_id, active_tab, active_profile, global_paused FROM meta WHERE id = 0",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;

    let mut panes = HashMap::new();
    let mut statement = conn.prepare("SELECT id, tab_id, kind FROM panes")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let (id, tab, kind): (u64, u64, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let pane = match kind.as_str() {
            "terminal" => Pane::Terminal { id },
            _ => return Err(inconsistent(format!("unknown pane kind {kind:?}"))),
        };
        if panes.insert(tab, pane).is_some() {
            return Err(inconsistent(format!("tab {tab} has several panes")));
        }
    }

    let mut tabs = Vec::new();
    let mut statement = conn
        .prepare("SELECT id, title, kind, kind_data, profile_path FROM tabs ORDER BY position")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let id: u64 = row.get(0)?;
        let kind: String = row.get(2)?;
        let kind = session_kind(&kind, row.get(3)?)
            .ok_or_else(|| inconsistent(format!("tab {id} has an unknown kind {kind:?}")))?;
        let mut pane = panes
            .remove(&id)
            .ok_or_else(|| inconsistent(format!("tab {id} has no pane")))?;
        let mut statement = conn.prepare(
            "SELECT id, path, revision, width FROM previews WHERE tab_id = ?1 ORDER BY position",
        )?;
        let previews = statement
            .query_map([id], |row| {
                Ok(crate::PreviewPane {
                    id: row.get(0)?,
                    path: row.get(1)?,
                    revision: row.get(2)?,
                    width: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if previews
            .iter()
            .any(|p| !(crate::MIN_PREVIEW_WIDTH..=crate::MAX_PREVIEW_WIDTH).contains(&p.width))
        {
            return Err(inconsistent(format!(
                "tab {id} has an invalid preview width"
            )));
        }
        if !previews.is_empty() {
            pane = Pane::PreviewRow {
                terminal: pane.terminal_id(),
                previews,
            };
        }
        tabs.push(Tab {
            id,
            title: row.get(1)?,
            session: Session {
                kind,
                profile_path: row.get(4)?,
            },
            pane,
        });
    }

    let mut ids = tabs.iter().flat_map(|tab| {
        std::iter::once(tab.id)
            .chain(std::iter::once(tab.pane.terminal_id()))
            .chain(tab.pane.previews().iter().map(|p| p.id))
    });
    if ids.any(|id| id > next_id) {
        return Err(inconsistent(format!(
            "an id is above the next id {next_id}"
        )));
    }
    let active_is_valid = match active_tab {
        Some(active) => tabs.iter().any(|tab| tab.id == active),
        None => tabs.is_empty(),
    };
    if !active_is_valid {
        return Err(inconsistent(format!(
            "the active tab {active_tab:?} doesn't match its tabs"
        )));
    }

    let mut query = conn.prepare(
        "SELECT profile_path, name, draft, anchor_sequence, anchor_offset, paused, show_system
         FROM agent_views ORDER BY profile_path, name",
    )?;
    let agent_views = query
        .query_map([], |row| {
            let sequence: Option<u64> = row.get(3)?;
            let offset: Option<i32> = row.get(4)?;
            Ok(crate::AgentViewState {
                profile_path: row.get(0)?,
                name: row.get(1)?,
                draft: row.get(2)?,
                anchor: sequence.map(|sequence| crate::ChatScrollAnchor {
                    sequence,
                    offset: offset.unwrap_or(0),
                }),
                paused: row.get(5)?,
                show_system: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(State {
        app: AppState {
            global_paused,
            window: Window { tabs, active_tab },
            active_profile,
            agent_views,
        },
        next_id,
    })
}

fn write(conn: &mut Connection, state: &State) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM agent_views", [])?;
    for view in &state.app.agent_views {
        tx.execute(
            "INSERT INTO agent_views (profile_path, name, draft, anchor_sequence, anchor_offset, paused, show_system)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                view.profile_path,
                view.name,
                view.draft,
                view.anchor.as_ref().map(|a| a.sequence),
                view.anchor.as_ref().map(|a| a.offset),
                view.paused,
                view.show_system
            ],
        )?;
    }
    tx.execute("DELETE FROM previews", [])?;
    tx.execute("DELETE FROM panes", [])?;
    tx.execute("DELETE FROM tabs", [])?;
    {
        let mut insert_tab = tx.prepare_cached(
            "INSERT INTO tabs (id, position, title, kind, kind_data, profile_path) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut insert_pane =
            tx.prepare_cached("INSERT INTO panes (id, tab_id, kind) VALUES (?1, ?2, ?3)")?;
        for (position, tab) in state.app.window.tabs.iter().enumerate() {
            let (kind, kind_data) = session_kind_row(&tab.session.kind);
            insert_tab.execute(params![
                tab.id,
                position,
                tab.title,
                kind,
                kind_data,
                tab.session.profile_path
            ])?;
            insert_pane.execute(params![tab.pane.terminal_id(), tab.id, "terminal"])?;
            for (position, preview) in tab.pane.previews().iter().enumerate() {
                tx.execute(
                    "INSERT INTO previews (id, tab_id, path, revision, width, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![preview.id, tab.id, preview.path, preview.revision, preview.width, position],
                )?;
            }
        }
    }
    tx.execute(
        "UPDATE meta SET next_id = ?1, active_tab = ?2, active_profile = ?3, global_paused = ?4 WHERE id = 0",
        params![
            state.next_id,
            state.app.window.active_tab,
            state.app.active_profile,
            state.app.global_paused
        ],
    )?;
    tx.commit()
}

fn session_kind_row(kind: &SessionKind) -> (&'static str, Option<&str>) {
    match kind {
        SessionKind::AgentSpace { name } => ("agent_space", Some(name)),
        SessionKind::Shell => ("shell", None),
        SessionKind::CreatingWorkspace => ("creating_workspace", None),
        SessionKind::CreationFailed { reason } => ("creation_failed", Some(reason)),
        SessionKind::Workspace { path } => ("workspace", Some(path)),
        SessionKind::UserInbox => ("user_inbox", None),
    }
}

fn session_kind(kind: &str, data: Option<String>) -> Option<SessionKind> {
    Some(match (kind, data) {
        ("agent_space", Some(name)) => SessionKind::AgentSpace { name },
        ("shell", None) => SessionKind::Shell,
        ("creating_workspace", None) => SessionKind::CreatingWorkspace,
        ("creation_failed", Some(reason)) => SessionKind::CreationFailed { reason },
        ("workspace", Some(path)) => SessionKind::Workspace { path },
        ("user_inbox", None) => SessionKind::UserInbox,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use crate::{AppState, Command, Event, Pane, SessionKind, State, StateError, Store};
    use rusqlite::Connection;
    use std::io::{BufRead, BufReader, Write};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use tempfile::TempDir;

    fn db_path() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state").join("state.db");
        (dir, path)
    }

    fn open_tab(store: &Store, title: &str, kind: SessionKind) -> u64 {
        let events = store
            .dispatch(Command::OpenSession {
                title: title.into(),
                kind,
                profile_path: Some("/profiles/work".into()),
            })
            .unwrap();
        match &events[0] {
            Event::SessionOpened { tab, .. } => tab.id,
            other => panic!("expected SessionOpened, got {other:?}"),
        }
    }

    #[test]
    fn the_user_inbox_tab_is_restored() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        store.dispatch(Command::OpenUserInbox).unwrap();
        let saved = store.snapshot().clone();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.snapshot().window, saved.window);
        assert_eq!(
            store.snapshot().window.tabs[0].session.kind,
            SessionKind::UserInbox
        );
    }

    #[test]
    fn previews_replace_refresh_close_and_restore_without_switching_tabs() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        let first = open_tab(&store, "first", SessionKind::Shell);
        let terminal = store.snapshot().window.tabs[0].pane.terminal_id();
        let second = open_tab(&store, "second", SessionKind::Shell);
        store
            .dispatch(Command::OpenPreview {
                terminal,
                path: "/a.md".into(),
            })
            .unwrap();
        let preview = store.snapshot().window.tabs[0].pane.previews()[0].clone();
        assert_eq!(store.snapshot().window.active_tab, Some(second));
        store
            .dispatch(Command::OpenPreview {
                terminal,
                path: "/a.md".into(),
            })
            .unwrap();
        let refreshed = store.snapshot().window.tabs[0].pane.previews()[0].clone();
        assert_eq!(refreshed.id, preview.id);
        assert_eq!(refreshed.revision, preview.revision + 1);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.snapshot().window.tabs[0].pane.previews(),
            &[refreshed]
        );
        store
            .dispatch(Command::OpenPreview {
                terminal,
                path: "/b.md".into(),
            })
            .unwrap();
        let replacement = store.snapshot().window.tabs[0].pane.previews()[0].clone();
        assert_ne!(replacement.id, preview.id);
        store
            .dispatch(Command::ClosePreview {
                tab: first,
                pane: replacement.id,
            })
            .unwrap();
        assert_eq!(
            store.snapshot().window.tabs[0].pane,
            Pane::Terminal { id: terminal }
        );
        let before = store.snapshot();
        assert!(store
            .dispatch(Command::OpenPreview {
                terminal: u64::MAX,
                path: "/a.md".into()
            })
            .is_err());
        assert_eq!(store.snapshot(), before);
    }

    #[test]
    fn stacked_previews_keep_identity_width_and_order_through_refresh_close_and_restart() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        let tab = open_tab(&store, "owner", SessionKind::Shell);
        let terminal = store.snapshot().window.tabs[0].pane.terminal_id();
        let background = open_tab(&store, "active", SessionKind::Shell);
        for path in ["/first.md", "/second.html"] {
            store
                .dispatch(Command::StackPreview {
                    terminal,
                    path: path.into(),
                })
                .unwrap();
        }
        let panes = store.snapshot().window.tabs[0].pane.previews().to_vec();
        for (pane, width) in [(&panes[0], 480), (&panes[1], 220)] {
            store
                .dispatch(Command::ResizePreview {
                    tab,
                    pane: pane.id,
                    width,
                })
                .unwrap();
        }
        store
            .dispatch(Command::OpenPreview {
                terminal,
                path: panes[0].path.clone(),
            })
            .unwrap();
        let expected = store.snapshot();
        assert_eq!(expected.window.active_tab, Some(background));
        let previews = expected.window.tabs[0].pane.previews();
        assert_eq!(previews.len(), 2);
        assert_eq!(
            (previews[0].id, previews[0].width, previews[0].revision),
            (panes[0].id, 480, 1)
        );
        assert_eq!((previews[1].id, previews[1].width), (panes[1].id, 220));
        for width in [
            0,
            crate::MIN_PREVIEW_WIDTH - 1,
            crate::MAX_PREVIEW_WIDTH + 1,
            u32::MAX,
        ] {
            assert!(store
                .dispatch(Command::ResizePreview {
                    tab,
                    pane: panes[0].id,
                    width
                })
                .is_err());
            assert_eq!(store.snapshot(), expected);
        }
        assert!(store
            .dispatch(Command::ResizePreview {
                tab,
                pane: u64::MAX,
                width: 300
            })
            .is_err());
        assert!(store
            .dispatch(Command::StackPreview {
                terminal: u64::MAX,
                path: "/bad.md".into()
            })
            .is_err());
        assert_eq!(store.snapshot(), expected);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.snapshot(), expected);
        assert!(store
            .dispatch(Command::ResizePreview {
                tab,
                pane: panes[0].id,
                width: 480
            })
            .unwrap()
            .is_empty());
        store
            .dispatch(Command::ClosePreview {
                tab,
                pane: panes[0].id,
            })
            .unwrap();
        store
            .dispatch(Command::StackPreview {
                terminal,
                path: panes[1].path.clone(),
            })
            .unwrap();
        let snapshot = store.snapshot();
        let remaining = snapshot.window.tabs[0].pane.previews();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            (remaining[0].id, remaining[0].width, remaining[0].revision),
            (panes[1].id, 220, 1)
        );
        store
            .dispatch(Command::OpenPreview {
                terminal,
                path: "/replacement.md".into(),
            })
            .unwrap();
        assert_eq!(
            store.snapshot().window.tabs[0].pane.previews()[0].width,
            crate::DEFAULT_PREVIEW_WIDTH
        );
    }

    #[test]
    fn version_three_previews_gain_default_widths_without_losing_identity() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v3.db");
        let mut conn = Connection::open(&path).unwrap();
        super::MIGRATOR.build(&mut conn, 3).unwrap();
        conn.execute_batch(
            "UPDATE meta SET next_id=3, active_tab=1;
            INSERT INTO tabs(id,position,title,kind) VALUES(1,0,'owner','shell');
            INSERT INTO panes(id,tab_id,kind) VALUES(2,1,'terminal');
            INSERT INTO previews(id,tab_id,path,revision) VALUES(3,1,'/old.md',7);",
        )
        .unwrap();
        drop(conn);
        let store = Store::open(&path).unwrap();
        let snapshot = store.snapshot();
        let preview = &snapshot.window.tabs[0].pane.previews()[0];
        assert_eq!(
            (preview.id, preview.revision, preview.width),
            (3, 7, crate::DEFAULT_PREVIEW_WIDTH)
        );
        assert_eq!(snapshot.window.tabs[0].pane.terminal_id(), 2);
        store
            .dispatch(Command::StackPreview {
                terminal: 2,
                path: "/new.md".into(),
            })
            .unwrap();
        assert_eq!(store.snapshot().window.tabs[0].pane.previews()[1].id, 4);
        drop(store);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        conn.execute("UPDATE previews SET width=199", []).unwrap();
        drop(conn);
        assert!(matches!(
            Store::open(&path),
            Err(StateError::Storage { .. })
        ));
    }

    #[test]
    fn terminal_only_schema_migrates_forward_with_ids_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let mut conn = Connection::open(&path).unwrap();
        super::MIGRATOR.build(&mut conn, 2).unwrap();
        conn.execute_batch("UPDATE meta SET next_id=2, active_tab=1; INSERT INTO tabs(id,position,title,kind) VALUES(1,0,'old','shell'); INSERT INTO panes(id,tab_id,kind) VALUES(2,1,'terminal');").unwrap();
        drop(conn);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.snapshot().window.tabs[0].pane,
            Pane::Terminal { id: 2 }
        );
        store
            .dispatch(Command::OpenPreview {
                terminal: 2,
                path: "/a.md".into(),
            })
            .unwrap();
        assert!(store.snapshot().window.tabs[0].pane.previews()[0].id > 2);
    }

    fn storage_error(result: Result<Store, StateError>) -> String {
        match result {
            Err(StateError::Storage { message }) => message,
            Err(other) => panic!("expected a storage error, got {other:?}"),
            Ok(_) => panic!("expected a storage error, got a store"),
        }
    }

    #[test]
    fn a_reopened_store_has_the_state_it_was_left_with() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        open_tab(&store, "Shell", SessionKind::Shell);
        let api = open_tab(
            &store,
            "api",
            SessionKind::Workspace {
                path: "/ws/1".into(),
            },
        );
        let failed = open_tab(&store, "task", SessionKind::CreatingWorkspace);
        for command in [
            Command::WorkspaceCreationFailed {
                tab: failed,
                reason: "clone failed".into(),
            },
            Command::MoveActiveTabBackward,
            Command::SetTitle {
                tab: api,
                title: "vim".into(),
            },
            Command::ActivateTab { tab: api },
            Command::SetActiveProfile {
                profile_path: Some("/profiles/work".into()),
            },
        ] {
            store.dispatch(command).unwrap();
        }
        let left = store.state();
        drop(store);

        assert_eq!(Store::open(&path).unwrap().state(), left);
    }

    #[test]
    fn ids_stay_unique_across_restarts() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        let first = open_tab(&store, "a", SessionKind::Shell);
        store
            .dispatch(Command::CloseSession { tab: first })
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let second = open_tab(&store, "b", SessionKind::Shell);
        let pane = store.snapshot().window.tabs[0].pane.terminal_id();
        assert!(
            second > first && pane > first,
            "{first} was reused after the restart"
        );
    }

    #[test]
    fn a_workspace_creation_left_in_progress_restores_as_interrupted() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        let tab = open_tab(&store, "task", SessionKind::CreatingWorkspace);
        drop(store);

        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.snapshot().window.tabs[0].session.kind,
            SessionKind::CreationFailed {
                reason: "interrupted".into()
            }
        );
        assert_eq!(
            store.dispatch(Command::WorkspaceCreated {
                tab,
                path: "/ws".into()
            }),
            Err(StateError::NotCreating { tab })
        );
        drop(store);
        let kind: String = Connection::open(&path)
            .unwrap()
            .query_row("SELECT kind FROM tabs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(kind, "creation_failed", "the restore is saved too");
    }

    #[test]
    fn a_file_that_isnt_a_state_database_fails_to_open() {
        let (_dir, path) = db_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0x5a; 8192]).unwrap();
        let message = storage_error(Store::open(&path));
        assert!(
            message.starts_with("couldn't open the app state at"),
            "{message}"
        );
    }

    #[test]
    fn a_database_from_a_newer_build_fails_to_open() {
        let (_dir, path) = db_path();
        drop(Store::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        let message = storage_error(Store::open(&path));
        assert!(message.contains("schema version 99"), "{message}");
    }

    #[test]
    fn a_command_that_fails_to_save_takes_no_effect() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        open_tab(&store, "a", SessionKind::Shell);
        let before = store.state();
        drop(store);
        // The store holds the database exclusively, so the saboteur goes in while it is closed.
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail BEFORE INSERT ON tabs BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        let store = Store::open(&path).unwrap();
        let subscription = store.subscribe();
        subscription.try_next_batch(100);

        let result = store.dispatch(Command::OpenSession {
            title: "b".into(),
            kind: SessionKind::Shell,
            profile_path: None,
        });
        assert!(
            matches!(&result, Err(StateError::Storage { message }) if message.contains("disk full")),
            "{result:?}"
        );
        assert_eq!(store.state(), before);
        assert_eq!(subscription.try_next_batch(100), vec![]);

        drop(store);
        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TRIGGER fail;")
            .unwrap();
        assert_eq!(Store::open(&path).unwrap().state(), before);
    }

    fn in_use_error(result: Result<Store, StateError>) -> String {
        match result {
            Err(StateError::InUse { message }) => message,
            Err(other) => panic!("expected an in-use error, got {other:?}"),
            Ok(_) => panic!("expected an in-use error, got a store"),
        }
    }

    #[test]
    fn a_database_open_in_another_process_is_in_use_until_that_process_dies() {
        let (_dir, path) = db_path();
        let mut child = KillChild::start(&path);
        child.wait_for(1);

        let message = in_use_error(Store::open(&path));
        assert_eq!(
            message,
            format!(
                "the app state at {} is in use by another process",
                path.display()
            )
        );

        assert!(super::in_use(&path));

        child.kill();
        assert!(!super::in_use(&path));
        Store::open(&path).expect("the killed process let go of the database");
    }

    #[test]
    fn a_database_is_in_use_while_another_store_of_this_process_has_it_open() {
        let (_dir, path) = db_path();
        let store = Store::open(&path).unwrap();
        in_use_error(Store::open(&path));
        drop(store);
        Store::open(&path).unwrap();
    }

    #[test]
    fn a_database_set_aside_is_kept_with_its_wal_and_a_fresh_one_opens_in_its_place() {
        let (_dir, path) = db_path();
        let mut child = KillChild::start(&path);
        child.wait_for(50);
        child.kill();
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        assert!(wal.exists(), "a killed store leaves its WAL behind");

        let aside = super::set_aside(&path).unwrap();

        let name = aside.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("state-unreadable-") && name.ends_with(".db"),
            "{name}"
        );
        assert_eq!(aside.parent(), path.parent());
        assert!(!path.exists() && !wal.exists());
        let tab_count = |path: &Path| Store::open(path).unwrap().snapshot().window.tabs.len();
        assert_eq!(
            tab_count(&path),
            0,
            "the fresh database replayed the old WAL"
        );
        // The script keeps at least two tabs, and they were only in the WAL.
        assert!(tab_count(&aside) >= 2);
    }

    #[test]
    fn a_missing_or_corrupt_database_is_not_in_use_and_stays_as_it_is() {
        let (_dir, path) = db_path();
        assert!(!super::in_use(&path));
        assert!(!path.exists());

        let corrupt = vec![0x5a; 8192];
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &corrupt).unwrap();
        assert!(!super::in_use(&path));
        assert_eq!(std::fs::read(&path).unwrap(), corrupt);
    }

    /// Set to the database path when this test binary runs as the child of the `kill -9` test.
    const KILL_CHILD_DB: &str = "DEVORA_STATE_KILL_CHILD_DB";
    const KILL_CHILD_LIMIT: u64 = 100_000;

    /// The `i`th command of the `kill -9` test's script: always valid, and keeping between two and about seven tabs.
    fn scripted(i: u64, state: &AppState) -> Command {
        let tabs = &state.window.tabs;
        match i % 5 {
            _ if tabs.len() < 2 => Command::OpenSession {
                title: format!("tab {i}"),
                kind: SessionKind::Workspace {
                    path: format!("/ws/{i}"),
                },
                profile_path: Some("/profiles/work".into()),
            },
            0 => Command::OpenSession {
                title: format!("tab {i}"),
                kind: SessionKind::Shell,
                profile_path: None,
            },
            1 => Command::SetTitle {
                tab: tabs[0].id,
                title: format!("title {i}"),
            },
            2 => Command::MoveActiveTabBackward,
            3 => Command::ActivateTab {
                tab: tabs[i as usize % tabs.len()].id,
            },
            4 if tabs.len() > 6 => Command::CloseSession { tab: tabs[1].id },
            _ => Command::SetActiveProfile {
                profile_path: Some(format!("/profiles/{i}")),
            },
        }
    }

    /// The child side of the `kill -9` test: dispatches the script, reporting each command once it returns.
    #[test]
    #[ignore = "runs only as the child process of the kill -9 test"]
    fn kill_child() {
        let Ok(path) = std::env::var(KILL_CHILD_DB) else {
            return;
        };
        let store = Store::open(path).unwrap();
        let mut out = std::io::stdout();
        for i in 0..KILL_CHILD_LIMIT {
            store.dispatch(scripted(i, &store.snapshot())).unwrap();
            writeln!(out, "dispatched {}", i + 1).unwrap();
            out.flush().unwrap();
        }
    }

    /// [`kill_child`], running in a child process.
    struct KillChild {
        process: std::process::Child,
        lines: std::io::Lines<BufReader<std::process::ChildStdout>>,
        reported: u64,
    }

    impl KillChild {
        fn start(path: &Path) -> Self {
            let mut process = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "persist::tests::kill_child",
                    "--ignored",
                    "--nocapture",
                ])
                .env(KILL_CHILD_DB, path)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let lines = BufReader::new(process.stdout.take().unwrap()).lines();
            Self {
                process,
                lines,
                reported: 0,
            }
        }

        /// Waits until the child reports at least `count` dispatched commands; returns how many it reported.
        fn wait_for(&mut self, count: u64) -> u64 {
            while self.reported < count {
                let Some(line) = self.lines.next() else {
                    panic!("the child stopped after {}", self.reported);
                };
                if let Some(n) = line.unwrap().strip_prefix("dispatched ") {
                    self.reported = n.parse().unwrap();
                }
            }
            self.reported
        }

        fn kill(mut self) {
            self.process.kill().unwrap();
            self.process.wait().unwrap();
        }
    }

    #[test]
    fn kill_9_mid_dispatch_keeps_a_prefix_of_the_commands() {
        for kill_after in [1, 50, 500] {
            let (_dir, path) = db_path();
            let mut child = KillChild::start(&path);
            let reported = child.wait_for(kill_after);
            child.kill();
            let restored = Store::open(&path).unwrap().state();

            // Every reported command is committed, and the child may have committed more before the kill, but never part of one.
            let mut expected = State::new();
            for i in 0.. {
                if i >= reported && expected == restored {
                    break;
                }
                assert!(
                    i < KILL_CHILD_LIMIT,
                    "the restored state isn't the state after any of commands {reported}..={KILL_CHILD_LIMIT}"
                );
                expected.apply(scripted(i, expected.snapshot())).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod agent_view_tests {
    use super::*;
    use crate::{ChatScrollAnchor, Command, Store};

    #[test]
    fn a_pause_survives_a_held_restart_and_a_release_leaves_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path).unwrap();
        store
            .dispatch(Command::SetGlobalPaused { paused: true })
            .unwrap();
        for paused in [true, false, true] {
            store
                .dispatch(Command::SetAgentPaused {
                    profile_path: "/profile".into(),
                    name: "Delta".into(),
                    paused,
                })
                .unwrap();
            assert_eq!(store.snapshot().agent_views[0].paused, paused);
        }
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(store.snapshot().global_paused);
        assert!(store.snapshot().agent_views[0].paused);
        store
            .dispatch(Command::SetGlobalPaused { paused: false })
            .unwrap();
        drop(store);
        assert!(
            Store::open(&path).unwrap().snapshot().agent_views[0].paused,
            "the agent stays paused until the user resumes it"
        );
    }

    #[test]
    fn drafts_and_scroll_survive_close_and_restart_and_can_be_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path).unwrap();
        store
            .dispatch(Command::OpenSession {
                title: "Chat".into(),
                kind: SessionKind::AgentSpace {
                    name: "Delta".into(),
                },
                profile_path: Some("/profile".into()),
            })
            .unwrap();
        let tab = store.snapshot().window.active_tab.unwrap();
        for (profile, name) in [
            ("/z", "Bravo"),
            ("/profile", "Delta"),
            ("/profile", "Bravo"),
        ] {
            store
                .dispatch(Command::SetAgentDraft {
                    profile_path: profile.into(),
                    name: name.into(),
                    text: format!("draft {name}\nsecond line"),
                })
                .unwrap();
        }
        store
            .dispatch(Command::SetAgentScroll {
                profile_path: "/profile".into(),
                name: "Delta".into(),
                anchor: Some(ChatScrollAnchor {
                    sequence: 12,
                    offset: -7,
                }),
            })
            .unwrap();
        store.dispatch(Command::CloseSession { tab }).unwrap();
        let before = store.snapshot();
        assert_eq!(before.agent_views.len(), 3);
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.snapshot(), before);
        store
            .dispatch(Command::ClearAgentView {
                profile_path: "/profile".into(),
                name: "Delta".into(),
            })
            .unwrap();
        assert_eq!(store.snapshot().agent_views.len(), 2);
        drop(store);
        assert_eq!(Store::open(&path).unwrap().snapshot().agent_views.len(), 2);
    }

    #[test]
    fn clearing_an_accepted_prompt_preserves_a_newer_draft() {
        let store = Store::new();
        let set = |text: &str| Command::SetAgentDraft {
            profile_path: "/profile".into(),
            name: "Delta".into(),
            text: text.into(),
        };
        let clear = |text: &str| Command::ClearAgentDraft {
            profile_path: "/profile".into(),
            name: "Delta".into(),
            text: text.into(),
        };
        store.dispatch(set("submitted")).unwrap();
        store.dispatch(set("newer")).unwrap();
        assert!(store.dispatch(clear("submitted")).unwrap().is_empty());
        assert_eq!(store.snapshot().agent_views[0].draft, "newer");
        assert!(
            matches!(&store.dispatch(clear("newer")).unwrap()[0], crate::Event::AgentDraftCleared { text, .. } if text == "newer")
        );
        assert!(store.snapshot().agent_views[0].draft.is_empty());
    }

    #[test]
    fn an_upgrade_carries_keep_paused_over_and_pauses_no_other_agent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut conn = Connection::open(&path).unwrap();
        let before = MIGRATOR.before("ADD COLUMN paused").unwrap();
        MIGRATOR.build(&mut conn, before).unwrap();
        conn.execute_batch(
            "INSERT INTO agent_views VALUES ('/p', 'Kept', 'draft', NULL, NULL, 1);
             INSERT INTO agent_views VALUES ('/p', 'Plain', '', 4, 2, 0);",
        )
        .unwrap();
        drop(conn);

        let views = Store::open(&path).unwrap().snapshot().agent_views;
        assert_eq!(
            views
                .iter()
                .map(|view| (view.name.as_str(), view.paused))
                .collect::<Vec<_>>(),
            [("Kept", true), ("Plain", false)],
            "Keep paused carries over, and no other agent comes back paused"
        );
    }

    #[test]
    fn an_upgrade_hides_every_chats_system_messages_and_keeps_its_view_and_a_shown_chat_stays_shown(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut conn = Connection::open(&path).unwrap();
        let before = MIGRATOR.before("ADD COLUMN show_system").unwrap();
        MIGRATOR.build(&mut conn, before).unwrap();
        conn.execute_batch(
            "INSERT INTO agent_views VALUES ('/p', 'Paused', 'draft', NULL, NULL, 1);
             INSERT INTO agent_views VALUES ('/p', 'Reading', '', 4, 2, 0);",
        )
        .unwrap();
        drop(conn);

        let store = Store::open(&path).unwrap();
        let views = store.snapshot().agent_views;
        assert_eq!(
            views
                .iter()
                .map(|view| (view.name.as_str(), view.draft.as_str(), view.anchor.clone(), view.paused, view.show_system))
                .collect::<Vec<_>>(),
            [
                ("Paused", "draft", None, true, false),
                ("Reading", "", Some(crate::ChatScrollAnchor { sequence: 4, offset: 2 }), false, false),
            ],
            "every chat starts with its system messages hidden, and keeps its draft, position and pause"
        );
        let show = |name: &str, show| Command::SetAgentShowSystem {
            profile_path: "/p".into(),
            name: name.into(),
            show,
        };
        assert_eq!(store.dispatch(show("Reading", true)).unwrap().len(), 1);
        assert!(
            store.dispatch(show("Reading", true)).unwrap().is_empty(),
            "no change, no event"
        );
        assert!(
            store.dispatch(show("Unseen", false)).unwrap().is_empty(),
            "hiding needs no view of its own"
        );
        drop(store);
        let views = Store::open(&path).unwrap().snapshot().agent_views;
        assert_eq!(
            views
                .iter()
                .map(|view| (view.name.as_str(), view.show_system))
                .collect::<Vec<_>>(),
            [("Paused", false), ("Reading", true)],
            "a shown chat is still shown after a relaunch"
        );
    }

    #[test]
    fn previous_state_schema_upgrades_with_empty_agent_views() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let mut conn = Connection::open(&path).unwrap();
        MIGRATOR.build(&mut conn, MIGRATOR.version() - 1).unwrap();
        drop(conn);
        let store = Store::open(&path).unwrap();
        assert!(store.snapshot().agent_views.is_empty());
        drop(store);
        assert_eq!(
            Connection::open(path)
                .unwrap()
                .pragma_query_value(None, "user_version", |row| row.get::<_, usize>(0))
                .unwrap(),
            MIGRATOR.version() as usize
        );
    }
}
