//! What the watcher keeps (`artifact-watch.db`, beside the app state's `state.db`): the artifacts watched in each
//! profile with their pace, each thread's last known state, the comments already seen, and the agents following each
//! thread.
//!
//! Only the app's process writes to it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use devora_sqlite::{Migrator, Open, Step};
use rusqlite::{params, Connection, OptionalExtension};

use crate::pace::Pace;

const MIGRATOR: Migrator = Migrator {
    steps: &[Step::Sql(
        "CREATE TABLE artifacts (
            profile TEXT NOT NULL,
            slug TEXT NOT NULL,
            title TEXT NOT NULL,
            url TEXT NOT NULL,
            added_by TEXT NOT NULL,
            baselined INTEGER NOT NULL DEFAULT 0,
            due_at INTEGER NOT NULL,
            idle_polls INTEGER NOT NULL DEFAULT 0,
            failures INTEGER NOT NULL DEFAULT 0,
            watched_at INTEGER NOT NULL,
            missing INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (profile, slug)
        );
        CREATE TABLE threads (
            profile TEXT NOT NULL,
            slug TEXT NOT NULL,
            thread TEXT NOT NULL,
            comment_count INTEGER NOT NULL,
            last_comment_at TEXT NOT NULL,
            PRIMARY KEY (profile, slug, thread)
        );
        CREATE TABLE seen (
            profile TEXT NOT NULL,
            slug TEXT NOT NULL,
            comment TEXT NOT NULL,
            PRIMARY KEY (profile, slug, comment)
        );
        CREATE TABLE followers (
            profile TEXT NOT NULL,
            slug TEXT NOT NULL,
            thread TEXT NOT NULL,
            agent TEXT NOT NULL,
            PRIMARY KEY (profile, slug, thread, agent)
        );
        CREATE TABLE broken (
            profile TEXT PRIMARY KEY,
            cli_version TEXT NOT NULL,
            reason TEXT NOT NULL
        );
        CREATE TABLE outbox (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile TEXT NOT NULL,
            delivery TEXT NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 0,
            due_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE user_names (
            profile TEXT PRIMARY KEY,
            name TEXT NOT NULL
        );",
    )],
};

/// A watched artifact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watched {
    pub profile: String,
    pub slug: String,
    pub title: String,
    pub url: String,
    /// "user", or the name of the agent that published it or asked for it.
    pub added_by: String,
    /// Whether its comments were read once: the first read only marks what is there as seen.
    pub baselined: bool,
    /// When it is next read (Unix milliseconds).
    pub due_at: u64,
    pub pace: Pace,
    /// When it began to be watched (Unix milliseconds): its first read delivers what was written since.
    pub watched_at: u64,
    /// Polls in a row that found it gone from claude.ai.
    pub missing: u32,
}

/// A thread's state when it was last read, to tell whether it has moved since.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadState {
    pub comment_count: u64,
    pub last_comment_at: String,
}

#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the artifact watch's database: {}", self.0)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Error(error.to_string())
    }
}

impl From<devora_sqlite::Error> for Error {
    fn from(error: devora_sqlite::Error) -> Self {
        Error(error.to_string())
    }
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, Error> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|error| Error(format!("can't create {}: {error}", dir.display())))?;
        }
        let conn = devora_sqlite::open(
            path,
            Open {
                read_only: false,
                exclusive: false,
            },
        )?;
        Self::migrated(conn)
    }

    pub fn in_memory() -> Result<Store, Error> {
        Self::migrated(Connection::open_in_memory()?)
    }

    fn migrated(mut conn: Connection) -> Result<Store, Error> {
        let tx = conn.transaction()?;
        MIGRATOR.migrate(&tx, 0)?;
        tx.commit()?;
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Starts watching an artifact, due at once; one already watched keeps its state, and false says so.
    pub fn watch(
        &self,
        profile: &str,
        slug: &str,
        title: &str,
        url: &str,
        added_by: &str,
        now: u64,
    ) -> Result<bool, Error> {
        let added = self.lock().execute(
            "INSERT OR IGNORE INTO artifacts (profile, slug, title, url, added_by, due_at, watched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![profile, slug, title, url, added_by, now as i64],
        )?;
        Ok(added == 1)
    }

    /// Every watched artifact, by profile and title.
    pub fn watched(&self) -> Result<Vec<Watched>, Error> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT profile, slug, title, url, added_by, baselined, due_at, idle_polls, failures, watched_at, missing FROM artifacts
             ORDER BY profile, title, slug",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Watched {
                profile: row.get(0)?,
                slug: row.get(1)?,
                title: row.get(2)?,
                url: row.get(3)?,
                added_by: row.get(4)?,
                baselined: row.get(5)?,
                due_at: row.get::<_, i64>(6)? as u64,
                pace: Pace {
                    idle_polls: row.get(7)?,
                    failures: row.get(8)?,
                },
                watched_at: row.get::<_, i64>(9)? as u64,
                missing: row.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a read of an artifact: its title and link as the connector has them now, that it was read once and
    /// isn't gone, its pace and when it is next due.
    pub fn read(
        &self,
        profile: &str,
        slug: &str,
        title: &str,
        url: &str,
        pace: Pace,
        due_at: u64,
    ) -> Result<(), Error> {
        self.lock().execute(
            "UPDATE artifacts SET title = ?3, url = ?4, baselined = 1, idle_polls = ?5, failures = ?6, due_at = ?7,
             missing = 0 WHERE profile = ?1 AND slug = ?2",
            params![profile, slug, title, url, pace.idle_polls, pace.failures, due_at as i64],
        )?;
        Ok(())
    }

    /// Records a failed read: the pace, when it is next due, and the polls in a row that found it gone.
    pub fn failed(
        &self,
        profile: &str,
        slug: &str,
        pace: Pace,
        due_at: u64,
        missing: u32,
    ) -> Result<(), Error> {
        self.lock().execute(
            "UPDATE artifacts SET idle_polls = ?3, failures = ?4, due_at = ?5, missing = ?6
             WHERE profile = ?1 AND slug = ?2",
            params![
                profile,
                slug,
                pace.idle_polls,
                pace.failures,
                due_at as i64,
                missing
            ],
        )?;
        Ok(())
    }

    /// Makes `profile`'s artifacts due before `until` due at `until`.
    pub fn postpone(&self, profile: &str, until: u64) -> Result<(), Error> {
        self.lock().execute(
            "UPDATE artifacts SET due_at = ?2 WHERE profile = ?1 AND due_at < ?2",
            params![profile, until as i64],
        )?;
        Ok(())
    }

    pub fn thread_state(
        &self,
        profile: &str,
        slug: &str,
        thread: &str,
    ) -> Result<Option<ThreadState>, Error> {
        Ok(self
            .lock()
            .query_row(
                "SELECT comment_count, last_comment_at FROM threads WHERE profile = ?1 AND slug = ?2 AND thread = ?3",
                params![profile, slug, thread],
                |row| {
                    Ok(ThreadState {
                        comment_count: row.get::<_, i64>(0)? as u64,
                        last_comment_at: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records what was read of a thread: its state, the comments now seen, its followers, and what is to be delivered
    /// of it, all at once, so a comment marked seen is never lost before it is delivered.
    #[allow(clippy::too_many_arguments)]
    pub fn thread_read(
        &self,
        profile: &str,
        slug: &str,
        thread: &str,
        state: &ThreadState,
        seen: &BTreeSet<String>,
        followers: &BTreeSet<String>,
        deliveries: &[String],
    ) -> Result<(), Error> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO threads (profile, slug, thread, comment_count, last_comment_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![profile, slug, thread, state.comment_count as i64, state.last_comment_at],
        )?;
        for comment in seen {
            tx.execute(
                "INSERT OR IGNORE INTO seen (profile, slug, comment) VALUES (?1, ?2, ?3)",
                params![profile, slug, comment],
            )?;
        }
        for agent in followers {
            tx.execute(
                "INSERT OR IGNORE INTO followers (profile, slug, thread, agent) VALUES (?1, ?2, ?3, ?4)",
                params![profile, slug, thread, agent],
            )?;
        }
        for delivery in deliveries {
            tx.execute(
                "INSERT INTO outbox (profile, delivery) VALUES (?1, ?2)",
                params![profile, delivery],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// What is waiting to be delivered in `profile` and due at `now`, oldest first: each with its id and its failed
    /// attempts.
    pub fn outbox(&self, profile: &str, now: u64) -> Result<Vec<(i64, String, u32)>, Error> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT id, delivery, attempts FROM outbox WHERE profile = ?1 AND due_at <= ?2 ORDER BY id",
        )?;
        let rows = statement.query_map(params![profile, now as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The profiles with something waiting to be delivered.
    pub fn outbox_profiles(&self) -> Result<Vec<String>, Error> {
        let conn = self.lock();
        let mut statement = conn.prepare("SELECT DISTINCT profile FROM outbox ORDER BY profile")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A delivery is done with: delivered, or given up on.
    pub fn delivered(&self, id: i64) -> Result<(), Error> {
        self.lock()
            .execute("DELETE FROM outbox WHERE id = ?1", [id])?;
        Ok(())
    }

    /// A delivery failed once more, to be tried again at `due_at`.
    pub fn undelivered(&self, id: i64, due_at: u64) -> Result<(), Error> {
        self.lock().execute(
            "UPDATE outbox SET attempts = attempts + 1, due_at = ?2 WHERE id = ?1",
            params![id, due_at as i64],
        )?;
        Ok(())
    }

    /// Stops watching an artifact, forgetting what was seen of it; false when it wasn't watched.
    pub fn unwatch(&self, profile: &str, slug: &str) -> Result<bool, Error> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let removed = tx.execute(
            "DELETE FROM artifacts WHERE profile = ?1 AND slug = ?2",
            params![profile, slug],
        )?;
        for table in ["threads", "seen", "followers"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE profile = ?1 AND slug = ?2"),
                params![profile, slug],
            )?;
        }
        tx.commit()?;
        Ok(removed == 1)
    }

    /// The name the user's own comments carry in `profile`, once one was read.
    pub fn user_name(&self, profile: &str) -> Result<Option<String>, Error> {
        Ok(self
            .lock()
            .query_row(
                "SELECT name FROM user_names WHERE profile = ?1",
                [profile],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn set_user_name(&self, profile: &str, name: &str) -> Result<(), Error> {
        self.lock().execute(
            "INSERT OR REPLACE INTO user_names (profile, name) VALUES (?1, ?2)",
            params![profile, name],
        )?;
        Ok(())
    }

    /// Forgets the threads of an artifact that are gone (resolved or deleted): their state and followers.
    pub fn threads_gone(
        &self,
        profile: &str,
        slug: &str,
        kept: &BTreeSet<String>,
    ) -> Result<(), Error> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let known: Vec<String> = {
            let mut statement =
                tx.prepare("SELECT thread FROM threads WHERE profile = ?1 AND slug = ?2")?;
            let rows = statement.query_map(params![profile, slug], |row| row.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        for thread in known.iter().filter(|thread| !kept.contains(*thread)) {
            for table in ["threads", "followers"] {
                tx.execute(
                    &format!(
                        "DELETE FROM {table} WHERE profile = ?1 AND slug = ?2 AND thread = ?3"
                    ),
                    params![profile, slug, thread],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn seen(&self, profile: &str, slug: &str) -> Result<BTreeSet<String>, Error> {
        self.strings(
            "SELECT comment FROM seen WHERE profile = ?1 AND slug = ?2",
            &[profile, slug],
        )
    }

    pub fn followers(
        &self,
        profile: &str,
        slug: &str,
        thread: &str,
    ) -> Result<BTreeSet<String>, Error> {
        self.strings(
            "SELECT agent FROM followers WHERE profile = ?1 AND slug = ?2 AND thread = ?3",
            &[profile, slug, thread],
        )
    }

    fn strings(&self, sql: &str, values: &[&str]) -> Result<BTreeSet<String>, Error> {
        let conn = self.lock();
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(values), |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The CLI version a profile's reader was found broken at, and why.
    pub fn broken(&self, profile: &str) -> Result<Option<(String, String)>, Error> {
        Ok(self
            .lock()
            .query_row(
                "SELECT cli_version, reason FROM broken WHERE profile = ?1",
                [profile],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Records that a profile's reader is broken at `cli_version`, or, with None, that it works again.
    pub fn set_broken(&self, profile: &str, broken: Option<(&str, &str)>) -> Result<(), Error> {
        let conn = self.lock();
        match broken {
            Some((cli_version, reason)) => conn.execute(
                "INSERT OR REPLACE INTO broken (profile, cli_version, reason) VALUES (?1, ?2, ?3)",
                params![profile, cli_version, reason],
            )?,
            None => conn.execute("DELETE FROM broken WHERE profile = ?1", [profile])?,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(ids: &[&str]) -> BTreeSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn an_artifact_is_watched_once_and_its_reads_are_kept_across_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("artifact-watch.db");
        let store = Store::open(&path).unwrap();
        assert!(store
            .watch(
                "/p",
                "a",
                "Draft",
                "https://claude.ai/artifact/x",
                "Delta",
                5
            )
            .unwrap());
        assert!(
            !store.watch("/p", "a", "Other", "u", "user", 9).unwrap(),
            "watched already"
        );
        let state = ThreadState {
            comment_count: 2,
            last_comment_at: "2026-12-20T09:40:38Z".into(),
        };
        store
            .thread_read(
                "/p",
                "a",
                "t1",
                &state,
                &ids(&["c1", "c2"]),
                &ids(&["Delta"]),
                &["delivery".to_owned()],
            )
            .unwrap();
        store
            .read(
                "/p",
                "a",
                "Release checklist",
                "https://claude.ai/artifact/x",
                Pace {
                    idle_polls: 1,
                    failures: 0,
                },
                99,
            )
            .unwrap();
        drop(store);

        let store = Store::open(&path).unwrap();
        let watched = store.watched().unwrap();
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].title, "Release checklist");
        assert_eq!(watched[0].added_by, "Delta");
        assert!(watched[0].baselined);
        assert_eq!(watched[0].due_at, 99);
        assert_eq!(store.thread_state("/p", "a", "t1").unwrap(), Some(state));
        assert_eq!(store.seen("/p", "a").unwrap(), ids(&["c1", "c2"]));
        assert_eq!(store.followers("/p", "a", "t1").unwrap(), ids(&["Delta"]));
        let outbox = store.outbox("/p", 0).unwrap();
        assert_eq!(
            outbox,
            vec![(outbox[0].0, "delivery".to_owned(), 0)],
            "kept until delivered"
        );
        store.undelivered(outbox[0].0, 500).unwrap();
        assert!(
            store.outbox("/p", 499).unwrap().is_empty(),
            "a failed delivery waits before it is tried again"
        );
        assert_eq!(store.outbox("/p", 500).unwrap()[0].2, 1);
        store.delivered(outbox[0].0).unwrap();
        assert!(store.outbox("/p", 500).unwrap().is_empty());
    }

    #[test]
    fn a_gone_thread_loses_its_followers_but_its_comments_stay_seen() {
        let store = Store::in_memory().unwrap();
        store.watch("/p", "a", "T", "u", "user", 0).unwrap();
        let state = ThreadState {
            comment_count: 1,
            last_comment_at: "x".into(),
        };
        for thread in ["t1", "t2"] {
            store
                .thread_read(
                    "/p",
                    "a",
                    thread,
                    &state,
                    &ids(&[thread]),
                    &ids(&["Delta"]),
                    &[],
                )
                .unwrap();
        }
        store.threads_gone("/p", "a", &ids(&["t2"])).unwrap();
        assert_eq!(store.followers("/p", "a", "t1").unwrap(), BTreeSet::new());
        assert_eq!(store.followers("/p", "a", "t2").unwrap(), ids(&["Delta"]));
        assert_eq!(
            store.seen("/p", "a").unwrap(),
            ids(&["t1", "t2"]),
            "seen stays: no repeats"
        );
    }

    #[test]
    fn postponing_a_profile_moves_only_its_earlier_artifacts() {
        let store = Store::in_memory().unwrap();
        store.watch("/p", "due", "T", "u", "user", 10).unwrap();
        store.watch("/p", "later", "T", "u", "user", 500).unwrap();
        store.watch("/q", "other", "T", "u", "user", 10).unwrap();
        store.postpone("/p", 100).unwrap();
        let due: Vec<(String, u64)> = store
            .watched()
            .unwrap()
            .into_iter()
            .map(|watched| (watched.slug, watched.due_at))
            .collect();
        assert_eq!(
            due,
            vec![
                ("due".into(), 100),
                ("later".into(), 500),
                ("other".into(), 10)
            ]
        );
    }

    #[test]
    fn a_broken_reader_is_kept_with_its_cli_version_until_cleared() {
        let store = Store::in_memory().unwrap();
        store
            .set_broken("/p", Some(("2.1.336", "no connector")))
            .unwrap();
        assert_eq!(
            store.broken("/p").unwrap(),
            Some(("2.1.336".into(), "no connector".into()))
        );
        store.set_broken("/p", None).unwrap();
        assert_eq!(store.broken("/p").unwrap(), None);
    }
}
