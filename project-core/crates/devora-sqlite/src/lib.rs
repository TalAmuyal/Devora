//! The core's SQLite databases (the app state, each agent space's): opening and configuring one, and upgrading its
//! schema from one list of steps.

use rusqlite::{Connection, OpenFlags, Transaction};
use std::path::Path;
use std::time::Duration;

/// One schema change: it takes a database from the version that is its index in the list to the next.
pub enum Step {
    Sql(&'static str),
    /// A change SQL alone can't make (data the new schema needs that only code can derive).
    Run(fn(&Transaction) -> rusqlite::Result<()>),
}

/// A database's schema as a list of steps, its version being `user_version`: a new database runs every step, an older
/// one the steps from its version on, so a schema change is one more step. A released step never changes.
pub struct Migrator {
    pub steps: &'static [Step],
}

/// Why a database's version can't be used.
#[derive(Debug)]
pub enum Error {
    Sqlite(rusqlite::Error),
    /// Its version is outside what this build reads: newer than its last step, or one no step makes.
    Unsupported {
        version: u32,
        newest: u32,
    },
    /// SQLite kept another journal mode (`mode`), which a file system without shared memory can do.
    NotWal {
        mode: String,
    },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Sqlite(error) => error.fmt(f),
            Error::Unsupported { version, newest } => {
                write!(
                    f,
                    "schema version {version} isn't one this build reads (up to {newest})"
                )
            }
            Error::NotWal { mode } => write!(f, "journal mode is {mode}, not WAL"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Error::Sqlite(error)
    }
}

impl Migrator {
    /// The version every step makes.
    pub const fn version(&self) -> u32 {
        self.steps.len() as u32
    }

    /// Runs the steps from the database's version on, in `tx`, and returns the version it had. A database newer than
    /// this build is refused, as one whose version is below `oldest` (a version no released database has, such as 0
    /// for a file that should already hold a schema).
    pub fn migrate(&self, tx: &Transaction, oldest: u32) -> Result<u32, Error> {
        let version = self.supported(tx, oldest)?;
        for step in &self.steps[version as usize..] {
            run(step, tx)?;
        }
        tx.pragma_update(None, "user_version", self.version())?;
        Ok(version)
    }

    /// Makes a database `version` as a released build left it, by running the steps up to it: what a test of an upgrade
    /// starts from.
    pub fn build(&self, conn: &mut Connection, version: u32) -> Result<(), Error> {
        let tx = conn.transaction()?;
        for step in &self.steps[..version as usize] {
            run(step, &tx)?;
        }
        tx.pragma_update(None, "user_version", version)?;
        Ok(tx.commit()?)
    }

    /// The index of the first SQL step that contains `text`: a test's way to name the version before a change.
    pub fn before(&self, text: &str) -> Option<u32> {
        self.steps
            .iter()
            .position(|step| matches!(step, Step::Sql(sql) if sql.contains(text)))
            .map(|index| index as u32)
    }

    /// The database's version, refused outside `oldest..=version()`: what a read-only open checks, which reads an
    /// older database as it is.
    pub fn supported(&self, conn: &Connection, oldest: u32) -> Result<u32, Error> {
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if !(oldest..=self.version()).contains(&version) {
            return Err(Error::Unsupported {
                version,
                newest: self.version(),
            });
        }
        Ok(version)
    }
}

fn run(step: &Step, tx: &Transaction) -> rusqlite::Result<()> {
    match step {
        Step::Sql(sql) => tx.execute_batch(sql),
        Step::Run(run) => run(tx),
    }
}

/// How a database is opened.
pub struct Open {
    pub read_only: bool,
    /// Held for as long as the connection is open, so a second process can't open the database at all.
    pub exclusive: bool,
}

/// Opens the database at `path` with the configuration every core database shares: WAL (verified), `synchronous`
/// NORMAL, foreign keys, and a 1 s busy timeout. A read-only open changes none of the file's settings.
pub fn open(path: &Path, open: Open) -> Result<Connection, Error> {
    let flags = if open.read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    };
    let conn = Connection::open_with_flags(
        path,
        flags | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    if open.exclusive {
        // Set before WAL mode, so that WAL keeps its index in this process's memory rather than in a shared-memory file.
        conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    }
    conn.busy_timeout(Duration::from_secs(1))?;
    if open.read_only {
        return Ok(conn);
    }
    let mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::NotWal { mode });
    }
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATOR: Migrator = Migrator {
        steps: &[
            Step::Sql("CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT NOT NULL);"),
            Step::Run(|tx| {
                tx.execute_batch("ALTER TABLE notes ADD COLUMN words INTEGER NOT NULL DEFAULT 0;")?;
                tx.execute(
                    "UPDATE notes SET words = length(text) - length(replace(text, ' ', '')) + 1",
                    [],
                )?;
                Ok(())
            }),
        ],
    };

    fn database() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = open(
            &dir.path().join("test.db"),
            Open {
                read_only: false,
                exclusive: false,
            },
        )
        .unwrap();
        (dir, conn)
    }

    fn version(conn: &Connection) -> u32 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_new_database_runs_every_step() {
        let (_dir, mut conn) = database();
        let tx = conn.transaction().unwrap();
        assert_eq!(MIGRATOR.migrate(&tx, 0).unwrap(), 0);
        tx.commit().unwrap();
        assert_eq!(version(&conn), 2);
        conn.execute("INSERT INTO notes (text, words) VALUES ('a', 1)", [])
            .unwrap();
    }

    #[test]
    fn an_older_database_runs_the_steps_from_its_version_and_keeps_its_data() {
        let (_dir, mut conn) = database();
        MIGRATOR.build(&mut conn, 1).unwrap();
        assert_eq!(version(&conn), 1);
        conn.execute("INSERT INTO notes (text) VALUES ('three short words')", [])
            .unwrap();
        let tx = conn.transaction().unwrap();
        assert_eq!(MIGRATOR.migrate(&tx, 1).unwrap(), 1);
        tx.commit().unwrap();
        assert_eq!(version(&conn), 2);
        let words: u32 = conn
            .query_row("SELECT words FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(words, 3);
    }

    #[test]
    fn a_version_this_build_doesnt_read_is_refused_and_left_as_it_is() {
        for (version, oldest) in [(3, 0), (0, 1)] {
            let (_dir, mut conn) = database();
            conn.pragma_update(None, "user_version", version).unwrap();
            let tx = conn.transaction().unwrap();
            assert!(matches!(
                MIGRATOR.migrate(&tx, oldest),
                Err(Error::Unsupported { version: v, newest: 2 }) if v == version
            ));
            drop(tx);
            assert_eq!(self::version(&conn), version);
            assert!(MIGRATOR.supported(&conn, oldest).is_err());
        }
    }

    #[test]
    fn the_step_before_a_change_names_the_version_a_test_starts_from() {
        assert_eq!(MIGRATOR.before("CREATE TABLE notes"), Some(0));
        assert_eq!(MIGRATOR.before("nothing like this"), None);
    }
}
