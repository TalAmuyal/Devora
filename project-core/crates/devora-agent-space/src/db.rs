//! The space's database. The schema is one list of steps, one per version (`MIGRATOR`): a new space runs them all, so a
//! schema change is one more step, and opening for writing migrates in one transaction. Read-only listing and history
//! reads take older versions as they are (their items have no time); newer versions are rejected.
//!
//! History is sequence-paginated both ways (`Db::history`, `Db::history_before`, with an exclusive cursor; `Space`
//! clamps the limit to 1–500). The pinned native resume contract verifies retained model context with no replayed
//! earlier messages, so history has no replay deduplication.
//!
//! Each item's time (`created_at`, Unix ms) belongs to the database alone, so it's not in the payload (`save_items`):
//! what the actor forwards and what history reads carry the same `TranscriptItem::created_at_ms`.

use crate::github::{Posted, POSTED_KEPT};
use crate::github_identity::GitHubIdentity;
use crate::notifications::{Notification, Queued};
use crate::restart_notice::RestartNotice;
use crate::subscriptions::{Asked, State, Subscription};
use crate::{CreationForm, Identity};
use devora_agent::session::{CliProcess, Resume};
use devora_agent::transcript::{Delivery, TranscriptChange, TranscriptContent, TranscriptItem};
use devora_sqlite::{Migrator, Open, Step};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE space (
 id INTEGER PRIMARY KEY CHECK(id = 0),
 name TEXT NOT NULL,
 role TEXT NOT NULL,
 form TEXT NOT NULL,
 instructions TEXT NOT NULL,
 session_id TEXT NOT NULL,
 has_conversation INTEGER NOT NULL CHECK(has_conversation IN (0,1)),
 ready INTEGER NOT NULL CHECK(ready IN (0,1))
);
";

const HISTORY_SCHEMA: &str = "
CREATE TABLE cli_sessions (
 session_id TEXT PRIMARY KEY,
 position INTEGER NOT NULL UNIQUE CHECK(position > 0)
);
CREATE TABLE events (
 sequence INTEGER PRIMARY KEY CHECK(sequence > 0),
 cli_session TEXT NOT NULL REFERENCES cli_sessions(session_id),
 kind TEXT NOT NULL,
 payload TEXT NOT NULL
);
";

// Version 3: the restart notice (`crate::restart_notice`).
const RESTART_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN launched_run TEXT;
ALTER TABLE space ADD COLUMN restart_notice TEXT;
";
// Version 4: the running CLI's identity, for stopping one an earlier Devora left behind.
const CLI_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN cli_process TEXT;
";
// Version 5: the agent's own compaction threshold, over the profile's (`crate::compaction`).
const THRESHOLD_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN compact_threshold INTEGER CHECK(compact_threshold BETWEEN 1 AND 100);
";
// Version 6: when each transcript item was first stored, in Unix milliseconds; null for items stored before.
const CREATED_AT_SCHEMA: &str = "
ALTER TABLE events ADD COLUMN created_at INTEGER;
";
// Version 7: the Claude Code command of the agent's last launch that got ready, which a changed command is measured
// against (`Space::changed_command`).
const COMMAND_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN launched_command TEXT;
";
// Version 8: the agent's notifications (`crate::notifications`): the events queued for it, each with the batch it
// was last sent in while that batch is unanswered, and whether an earlier batch that may have reached the agent
// carried it.
const NOTIFICATIONS_SCHEMA: &str = "
CREATE TABLE notifications (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 subject TEXT NOT NULL,
 line TEXT NOT NULL,
 pointer TEXT,
 arrived_at INTEGER NOT NULL,
 batch TEXT,
 resent INTEGER NOT NULL DEFAULT 0 CHECK(resent IN (0,1))
);
";
// Version 9: the agent's subscriptions (`crate::subscriptions`): what each watches, and how its runs go.
const SUBSCRIPTIONS_SCHEMA: &str = "
CREATE TABLE subscriptions (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 subject TEXT NOT NULL,
 source TEXT NOT NULL,
 once INTEGER NOT NULL CHECK(once IN (0,1)),
 created_at INTEGER NOT NULL,
 state TEXT NOT NULL
);
";
// Version 10: the agent's GitHub identity (`crate::github_identity`; null: as the user), set by the user only, and
// what the agent posted through its `gh` (`github::Posted`).
const GITHUB_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN github_identity TEXT;
CREATE TABLE github_posted (
 id INTEGER PRIMARY KEY AUTOINCREMENT,
 repo TEXT NOT NULL,
 item INTEGER,
 text TEXT,
 at INTEGER NOT NULL
);
";
// Version 11: the memory core's budget (`crate::memory_core::Budget`): how many compaction boundaries in a row found it
// over, and the user inbox conversation Devora told the user of it in.
const MEMORY_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN memory_over INTEGER NOT NULL DEFAULT 0;
ALTER TABLE space ADD COLUMN memory_thread INTEGER;
";
// Version 12: the model and effort the agent had before a switch of command moved it off them (`Space::switch_command`),
// as JSON (`null`: it had none stored, and followed its profile), which going back restores; null when there's none.
const PREVIOUS_MODEL_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN previous_model TEXT;
";
// Version 13: the instructions render again (`crate::refresh`). Whether the creation form keeps only the agent's own
// values (`inputs::own`); a form from before keeps every value the creation form showed until the space's first
// render migrates it (`Space::current_instructions`), which keeps the form it replaced in `original_form`, since the
// migration guesses what was the agent's own. And the instructions the agent's conversation runs on, which differ
// from `instructions` while a change waits for its next session.
const OWN_INPUTS_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN own_inputs INTEGER NOT NULL DEFAULT 0 CHECK(own_inputs IN (0,1));
ALTER TABLE space ADD COLUMN original_form TEXT;
ALTER TABLE space ADD COLUMN session_instructions TEXT;
UPDATE space SET session_instructions=instructions;
ALTER TABLE space ADD COLUMN compact_on_launch INTEGER NOT NULL DEFAULT 0 CHECK(compact_on_launch IN (0,1));
ALTER TABLE space ADD COLUMN refresh_handoff TEXT;
ALTER TABLE space ADD COLUMN refresh_cut INTEGER NOT NULL DEFAULT 0 CHECK(refresh_cut IN (0,1));
";
// Version 14: the text each prompt section the agent links to last rendered to (`crate::sections`), by its scope and its
// name's key (`devora_config::agent::sections::key`), so an entry that can't be read leaves the instructions as they were.
const SECTION_TEXTS_SCHEMA: &str = "
CREATE TABLE section_texts (
    scope TEXT NOT NULL CHECK(scope IN ('global','profile')),
    key TEXT NOT NULL,
    text TEXT NOT NULL,
    read_at INTEGER NOT NULL,
    PRIMARY KEY (scope, key)
);
";
// Version 15: the last notice Template v2's migration told the user of the agent (an agent it couldn't move yet, which
// it tries again at every start), so the same one isn't told again.
const TEMPLATE_NOTICE_SCHEMA: &str = "
ALTER TABLE space ADD COLUMN template_notice TEXT;
";
// Version 16: the notice of each knowledge base's new commits the agent was last given (`crate::base_notice`).
const BASE_NOTICES_SCHEMA: &str = "
CREATE TABLE base_notices (
    repo TEXT PRIMARY KEY,
    upstream TEXT NOT NULL,
    line TEXT NOT NULL
);
";
// Version 17: no agent has a role any more. Its own was the form's role, or the input the creation form filled.
const NO_ROLE_SCHEMA: &str = "
UPDATE space SET form=json_remove(form, '$.role', '$.inputs.\"agent.role\"');
ALTER TABLE space DROP COLUMN role;
";
/// The space's schema (`devora_sqlite::Migrator`): a schema change appends a step.
const MIGRATOR: Migrator = Migrator {
    steps: &[
        Step::Sql(SCHEMA),
        Step::Run(history),
        Step::Sql(RESTART_SCHEMA),
        Step::Sql(CLI_SCHEMA),
        Step::Sql(THRESHOLD_SCHEMA),
        Step::Sql(CREATED_AT_SCHEMA),
        Step::Sql(COMMAND_SCHEMA),
        Step::Sql(NOTIFICATIONS_SCHEMA),
        Step::Sql(SUBSCRIPTIONS_SCHEMA),
        Step::Sql(GITHUB_SCHEMA),
        Step::Sql(MEMORY_SCHEMA),
        Step::Sql(PREVIOUS_MODEL_SCHEMA),
        Step::Sql(OWN_INPUTS_SCHEMA),
        Step::Sql(SECTION_TEXTS_SCHEMA),
        Step::Sql(TEMPLATE_NOTICE_SCHEMA),
        Step::Sql(BASE_NOTICES_SCHEMA),
        Step::Sql(NO_ROLE_SCHEMA),
    ],
};

/// Version 2: the conversation's history, which starts with the session a space from before it already has (a new
/// space has no row yet, and registers its session when it first saves).
fn history(tx: &Transaction) -> rusqlite::Result<()> {
    tx.execute_batch(HISTORY_SCHEMA)?;
    let session: Option<String> = tx
        .query_row("SELECT session_id FROM space WHERE id=0", [], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(session) = session {
        tx.execute("INSERT OR IGNORE INTO cli_sessions(session_id,position) SELECT ?1, COALESCE(MAX(position),0)+1 FROM cli_sessions", [session])?;
    }
    Ok(())
}

fn unsupported(error: devora_sqlite::Error) -> String {
    match error {
        devora_sqlite::Error::Unsupported { version, .. } => {
            format!("unsupported agent space schema version {version}")
        }
        error => storage(error),
    }
}

pub(crate) fn storage(error: impl std::fmt::Display) -> String {
    format!("agent space storage: {error}")
}

pub(crate) fn insert_notification(conn: &Connection, event: &Notification) -> Result<(), String> {
    conn.execute(
        "INSERT INTO notifications(subject,line,pointer,arrived_at) VALUES(?1,?2,?3,?4)",
        params![event.subject(), event.line(), event.pointer(), now_ms()?],
    )
    .map_err(storage)?;
    Ok(())
}

pub(crate) struct Db {
    pub conn: Connection,
}

impl Db {
    pub fn create(
        path: &Path,
        identity: &Identity,
        form: &CreationForm,
        instructions: &str,
    ) -> Result<Self, String> {
        let mut db = Self {
            conn: devora_sqlite::open(
                path,
                Open {
                    read_only: false,
                    exclusive: false,
                },
            )
            .map_err(storage)?,
        };
        let tx = db.conn.transaction().map_err(storage)?;
        MIGRATOR.migrate(&tx, 0).map_err(storage)?;
        tx.execute(
            "INSERT INTO space(id,name,form,instructions,session_id,has_conversation,ready,own_inputs,session_instructions) VALUES (0,?1,?2,?3,?4,0,0,1,?3)",
            params![
                identity.name,
                serde_json::to_string(form).map_err(storage)?,
                instructions,
                uuid::Uuid::new_v4().to_string()
            ],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(db)
    }

    pub fn open(path: &Path, readonly: bool) -> Result<Self, String> {
        if std::fs::symlink_metadata(path)
            .map_err(storage)?
            .file_type()
            .is_symlink()
        {
            return Err("agent space database cannot be a symlink".into());
        }
        let mut db = Self {
            conn: devora_sqlite::open(
                path,
                Open {
                    read_only: readonly,
                    exclusive: false,
                },
            )
            .map_err(storage)?,
        };
        let version = MIGRATOR.supported(&db.conn, 1).map_err(unsupported)?;
        // A read takes an older version as it is.
        if !readonly && version < MIGRATOR.version() {
            let tx = db
                .conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                .map_err(storage)?;
            MIGRATOR.migrate(&tx, 1).map_err(unsupported)?;
            tx.commit().map_err(storage)?;
        }
        Ok(db)
    }

    pub fn load(&self) -> Result<(Identity, CreationForm, String, Resume), String> {
        let (identity, form, instructions, resume, ready) = self.conn.query_row(
            "SELECT name,form,instructions,session_id,has_conversation,ready FROM space WHERE id=0",
            [],
            |row| {
                Ok((
                    Identity { name: row.get(0)? },
                    row.get::<_,String>(1)?,
                    row.get::<_,String>(2)?,
                    Resume { session_id: row.get(3)?, has_conversation: row.get(4)? },
                    row.get::<_,bool>(5)?,
                ))
            },
        ).map_err(storage)?;
        if !ready {
            return Err("agent space creation is incomplete".into());
        }
        uuid::Uuid::parse_str(&resume.session_id).map_err(storage)?;
        let form: CreationForm = serde_json::from_str(&form).map_err(storage)?;
        crate::validate_name(&identity.name)?;
        if form.name != identity.name {
            return Err("agent space identity is invalid".into());
        }
        Ok((identity, form, instructions, resume))
    }

    /// Whether the stored form keeps only the agent's own values (`OWN_INPUTS_SCHEMA`).
    pub fn own_inputs(&self) -> Result<bool, String> {
        self.conn
            .query_row("SELECT own_inputs FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    /// Stores a form that keeps only the agent's own values, with the one it replaces.
    pub fn set_own_form(
        &mut self,
        form: &CreationForm,
        original: &CreationForm,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET form=?1, own_inputs=1, original_form=?2 WHERE id=0",
                params![
                    serde_json::to_string(form).map_err(storage)?,
                    serde_json::to_string(original).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Stores the agent's creation form as it is now (its prompt sections changed), and forgets the last texts of the
    /// entries it no longer links to, each up to the read limit.
    pub fn set_form(&mut self, form: &CreationForm) -> Result<(), String> {
        use devora_config::agent::sections::key;
        let linked: Vec<(&str, String)> = form
            .sections
            .links()
            .map(|link| (link.scope.column(), key(&link.name)))
            .collect();
        let tx = self.conn.transaction().map_err(storage)?;
        tx.execute(
            "UPDATE space SET form=?1 WHERE id=0",
            params![serde_json::to_string(form).map_err(storage)?],
        )
        .map_err(storage)?;
        let kept: Vec<(String, String)> = tx
            .prepare("SELECT scope, key FROM section_texts")
            .and_then(|mut rows| {
                rows.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .map_err(storage)?;
        for (scope, kept_key) in kept {
            if !linked.iter().any(|(s, k)| *s == scope && *k == kept_key) {
                tx.execute(
                    "DELETE FROM section_texts WHERE scope=?1 AND key=?2",
                    params![scope, kept_key],
                )
                .map_err(storage)?;
            }
        }
        tx.commit().map_err(storage)
    }

    /// The text a prompt section last rendered to, with when it was read (seconds since the epoch).
    pub fn section_text(&self, scope: &str, key: &str) -> Result<Option<(String, u64)>, String> {
        self.conn
            .query_row(
                "SELECT text, read_at FROM section_texts WHERE scope=?1 AND key=?2",
                params![scope, key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)
    }

    /// Keeps the text a prompt section was last read as, and when (`read_at`), which a missing entry renders as.
    pub fn set_section_text(
        &mut self,
        scope: &str,
        key: &str,
        text: &str,
        read_at: u64,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO section_texts (scope, key, text, read_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (scope, key) DO UPDATE SET text=excluded.text, read_at=excluded.read_at",
                params![scope, key, text, read_at],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Stores a form whose links follow a renamed entry, and moves the entry's last text to its new name, together.
    pub fn rename_section(
        &mut self,
        form: &CreationForm,
        scope: crate::sections::Scope,
        from: &str,
        to: &str,
    ) -> Result<(), String> {
        use devora_config::agent::sections::key;
        let tx = self.conn.transaction().map_err(storage)?;
        tx.execute(
            "UPDATE space SET form=?1 WHERE id=0",
            params![serde_json::to_string(form).map_err(storage)?],
        )
        .map_err(storage)?;
        tx.execute(
            "UPDATE OR REPLACE section_texts SET key=?3 WHERE scope=?1 AND key=?2",
            params![scope.column(), key(from), key(to)],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)
    }

    /// Stores the instructions the agent launches with from now on; with `session`, the text its conversation
    /// runs on too, in the same write.
    pub fn set_instructions(
        &mut self,
        instructions: &str,
        session: Option<&str>,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET instructions=?1, session_instructions=COALESCE(?2, session_instructions) WHERE id=0",
                params![instructions, session],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Whether a notification with `subject` and `line` waits for the agent's next batch.
    pub fn is_queued(&self, subject: &str, line: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM notifications WHERE subject=?1 AND line=?2 AND batch IS NULL)",
                params![subject, line],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    /// Withdraws the queued notifications that say `line` under `subject` and haven't gone out in a batch yet.
    pub fn withdraw_queued(&mut self, subject: &str, line: &str) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM notifications WHERE subject=?1 AND line=?2 AND batch IS NULL",
                params![subject, line],
            )
            .map_err(storage)
    }

    /// The instructions the agent's conversation runs on (`crate::refresh`).
    pub fn session_instructions(&self) -> Result<String, String> {
        self.conn
            .query_row(
                "SELECT session_instructions FROM space WHERE id=0",
                [],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    /// The handoff the agent's next session starts from, until its first turn is sent (`crate::session_refresh`).
    pub fn refresh_handoff(&self) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT refresh_handoff FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    /// Stores the handoff of a new session the agent asked for, or clears it once its turn was answered; either way
    /// the new session's cut is still to be made.
    pub fn set_refresh_handoff(&mut self, handoff: Option<&str>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET refresh_handoff=?1, refresh_cut=0 WHERE id=0",
                [handoff],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Whether the stored handoff's new session was already started, so that a launch after a crash sends it there.
    pub fn refresh_cut(&self) -> Result<bool, String> {
        self.conn
            .query_row("SELECT refresh_cut FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    pub fn set_refresh_cut(&mut self) -> Result<(), String> {
        self.conn
            .execute("UPDATE space SET refresh_cut=1 WHERE id=0", [])
            .map_err(storage)?;
        Ok(())
    }

    /// Whether the next launch starts with a compaction (`running::relaunch_to_compact`).
    pub fn set_compact_on_launch(&mut self, compact: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET compact_on_launch=?1 WHERE id=0",
                [compact],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Whether this launch starts with a compaction, which it then owes no more.
    pub fn take_compact_on_launch(&mut self) -> Result<bool, String> {
        let compact: bool = self
            .conn
            .query_row(
                "SELECT compact_on_launch FROM space WHERE id=0",
                [],
                |row| row.get(0),
            )
            .map_err(storage)?;
        if compact {
            self.set_compact_on_launch(false)?;
        }
        Ok(compact)
    }

    pub fn set_session_instructions(&mut self, instructions: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET session_instructions=?1 WHERE id=0",
                [instructions],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn finish_creation(&mut self) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(storage)?;
        tx.execute("UPDATE space SET ready=1 WHERE id=0", [])
            .map_err(storage)?;
        tx.commit().map_err(storage)
    }

    /// Lifecycle identity and whole transcript items share the same transaction, and each whole item gets the time it
    /// was first stored (`save_items`). Token append changes deliberately produce no database writes.
    pub fn save_changes(
        &mut self,
        resume: Option<&Resume>,
        changes: &mut [TranscriptChange],
    ) -> Result<(), String> {
        let mut whole: Vec<_> = changes
            .iter_mut()
            .filter_map(|change| match change {
                TranscriptChange::Upsert { item } => Some(&mut **item),
                _ => None,
            })
            .collect();
        if resume.is_none() && whole.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction().map_err(storage)?;
        if let Some(resume) = resume {
            let changed = tx.execute(
                "UPDATE space SET has_conversation=?1, session_id=?2 WHERE id=0 AND (session_id=?2 OR has_conversation=0) AND (has_conversation=0 OR ?1=1)",
                params![resume.has_conversation, resume.session_id],
            ).map_err(storage)?;
            if changed != 1 {
                return Err("agent space session identity changed".into());
            }
            register_session(&tx, &resume.session_id)?;
        }
        save_items(&tx, &mut whole)?;
        tx.commit().map_err(storage)
    }

    /// Gives up the conversation: the agent's next launch starts `fresh`, a session of its own with nothing in it, and
    /// owes no notice about the one it no longer has. `changes` (what the transcript says of it) are saved with it.
    /// The one place a space that has a conversation changes its session; `save_changes` never does.
    pub fn clear_conversation(
        &mut self,
        fresh: &Resume,
        changes: &mut [TranscriptChange],
    ) -> Result<(), String> {
        let mut whole: Vec<_> = changes
            .iter_mut()
            .filter_map(|change| match change {
                TranscriptChange::Upsert { item } => Some(&mut **item),
                _ => None,
            })
            .collect();
        let tx = self.conn.transaction().map_err(storage)?;
        tx.execute(
            "UPDATE space SET has_conversation=0, session_id=?1, restart_notice=NULL WHERE id=0",
            [&fresh.session_id],
        )
        .map_err(storage)?;
        register_session(&tx, &fresh.session_id)?;
        save_items(&tx, &mut whole)?;
        tx.commit().map_err(storage)
    }

    /// The run that last launched this agent's CLI, and the restart notice it
    /// is owed, if any.
    pub fn launch_state(&self) -> Result<(Option<String>, Option<RestartNotice>), String> {
        let (run, notice) = self
            .conn
            .query_row(
                "SELECT launched_run,restart_notice FROM space WHERE id=0",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .map_err(storage)?;
        let notice = notice
            .map(|notice| serde_json::from_str(&notice))
            .transpose()
            .map_err(storage)?;
        Ok((run, notice))
    }

    /// The CLI last recorded running for this agent.
    pub fn cli_process(&self) -> Result<Option<CliProcess>, String> {
        let cli: Option<String> = self
            .conn
            .query_row("SELECT cli_process FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        cli.map(|cli| serde_json::from_str(&cli))
            .transpose()
            .map_err(storage)
    }

    /// The agent's own compaction threshold, when it has one.
    pub fn compact_threshold(&self) -> Result<Option<u8>, String> {
        self.conn
            .query_row(
                "SELECT compact_threshold FROM space WHERE id=0",
                [],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    /// Sets the agent's own compaction threshold, or clears it to follow the profile's.
    pub fn set_compact_threshold(&mut self, percent: Option<u8>) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET compact_threshold=?1 WHERE id=0",
                [percent],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The memory core's budget, as the last compaction boundary left it.
    pub fn memory_budget(&self) -> Result<crate::memory_core::Budget, String> {
        self.conn
            .query_row(
                "SELECT memory_over, memory_thread FROM space WHERE id=0",
                [],
                |row| {
                    Ok(crate::memory_core::Budget {
                        over: row.get(0)?,
                        thread: row.get(1)?,
                    })
                },
            )
            .map_err(storage)
    }

    pub fn set_memory_budget(&mut self, budget: crate::memory_core::Budget) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET memory_over=?1, memory_thread=?2 WHERE id=0",
                rusqlite::params![budget.over, budget.thread],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The last notice the template migration told the user of the agent; none in a space from before it kept one.
    pub fn template_notice(&self) -> Result<Option<String>, String> {
        if self.version()? < 15 {
            return Ok(None);
        }
        self.conn
            .query_row("SELECT template_notice FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    pub fn set_template_notice(&mut self, notice: &str) -> Result<(), String> {
        self.conn
            .execute("UPDATE space SET template_notice=?1 WHERE id=0", [notice])
            .map_err(storage)?;
        Ok(())
    }

    pub fn version(&self) -> Result<u32, String> {
        self.conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(storage)
    }

    /// The agent's GitHub identity; none: it acts as the user.
    pub fn github_identity(&self) -> Result<Option<GitHubIdentity>, String> {
        let stored: Option<String> = self
            .conn
            .query_row("SELECT github_identity FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        stored
            .map(|stored| serde_json::from_str(&stored).map_err(storage))
            .transpose()
    }

    pub fn set_github_identity(&mut self, identity: Option<&GitHubIdentity>) -> Result<(), String> {
        let stored = identity
            .map(|identity| serde_json::to_string(identity).map_err(storage))
            .transpose()?;
        self.conn
            .execute("UPDATE space SET github_identity=?1 WHERE id=0", [stored])
            .map_err(storage)?;
        Ok(())
    }

    /// Records what the agent posted, dropping records older than `github::POSTED_KEPT`.
    pub fn record_posted(&mut self, posted: &Posted) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(storage)?;
        tx.execute(
            "DELETE FROM github_posted WHERE at < ?1",
            [posted.at.saturating_sub(POSTED_KEPT) as i64],
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT INTO github_posted(repo,item,text,at) VALUES (?1,?2,?3,?4)",
            params![
                posted.repo,
                posted.id.map(|id| id as i64),
                posted.text,
                posted.at as i64
            ],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)
    }

    /// What the agent posted in the last `github::POSTED_KEPT` before `now`.
    pub fn posted(&self, now: u64) -> Result<Vec<Posted>, String> {
        let mut statement = self
            .conn
            .prepare("SELECT repo,item,text,at FROM github_posted WHERE at >= ?1 ORDER BY id")
            .map_err(storage)?;
        let rows = statement
            .query_map([now.saturating_sub(POSTED_KEPT) as i64], |row| {
                Ok(Posted {
                    repo: row.get(0)?,
                    id: row.get::<_, Option<i64>>(1)?.map(|id| id as u64),
                    text: row.get(2)?,
                    at: row.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(storage)?;
        rows.collect::<Result<_, _>>().map_err(storage)
    }

    /// The Claude Code command of the agent's last launch that got ready; none before its first.
    pub fn launched_command(&self) -> Result<Option<String>, String> {
        self.conn
            .query_row("SELECT launched_command FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)
    }

    /// Records that a launch through `command` got ready: there's no switch left to go back from.
    pub fn record_launched_command(&mut self, command: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET launched_command=?1, previous_model=NULL WHERE id=0",
                [command],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The model and effort the agent had before a switch of command moved it off them (`Some(None)`: none stored);
    /// none without such a switch since the last ready launch.
    pub fn previous_model(&self) -> Result<Option<Option<crate::ModelChoice>>, String> {
        let previous: Option<String> = self
            .conn
            .query_row("SELECT previous_model FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        previous
            .map(|json| serde_json::from_str(&json).map_err(storage))
            .transpose()
    }

    /// Stores the command and the model and effort the agent runs from its next launch on, in one write, keeping
    /// `before` as what going back restores, unless an earlier switch since the last ready launch already keeps one.
    pub fn switch_command(
        &mut self,
        command: &str,
        choice: &crate::ModelChoice,
        before: &Option<crate::ModelChoice>,
    ) -> Result<(), String> {
        let before = serde_json::to_string(before).map_err(storage)?;
        self.write_form(
            |form| {
                form.command = Some(command.to_owned());
                form.model = Some(choice.clone());
            },
            Some("previous_model=COALESCE(previous_model, ?2)"),
            Some(before),
        )
    }

    /// Goes back to `command`, with `model` when a switch had moved the agent off it, in one write.
    pub fn go_back(
        &mut self,
        command: &str,
        model: Option<&Option<crate::ModelChoice>>,
    ) -> Result<(), String> {
        self.write_form(
            |form| {
                form.command = Some(command.to_owned());
                if let Some(model) = model {
                    form.model = model.clone();
                }
            },
            Some("previous_model=NULL"),
            None,
        )
    }

    /// Stores the model and effort the agent runs from its next launch on.
    pub fn set_model(&mut self, choice: &crate::ModelChoice) -> Result<(), String> {
        self.update_form(|form| form.model = Some(choice.clone()))
    }

    /// Stores the Claude Code command the agent runs from its next launch on.
    pub fn set_command(&mut self, command: &str) -> Result<(), String> {
        self.update_form(|form| form.command = Some(command.to_owned()))
    }

    fn update_form(&mut self, change: impl FnOnce(&mut CreationForm)) -> Result<(), String> {
        self.write_form(change, None, None)
    }

    /// Changes the stored form, setting `also` (SQL over the parameter `?2`, which is `value`) in the same statement.
    fn write_form(
        &mut self,
        change: impl FnOnce(&mut CreationForm),
        also: Option<&str>,
        value: Option<String>,
    ) -> Result<(), String> {
        let form: String = self
            .conn
            .query_row("SELECT form FROM space WHERE id=0", [], |row| row.get(0))
            .map_err(storage)?;
        let mut form: CreationForm = serde_json::from_str(&form).map_err(storage)?;
        change(&mut form);
        let form = serde_json::to_string(&form).map_err(storage)?;
        let sql = match also {
            Some(also) => format!("UPDATE space SET form=?1, {also} WHERE id=0"),
            None => "UPDATE space SET form=?1 WHERE id=0".to_owned(),
        };
        match value {
            Some(value) => self.conn.execute(&sql, rusqlite::params![form, value]),
            None => self.conn.execute(&sql, [form]),
        }
        .map_err(storage)?;
        Ok(())
    }

    /// Records the CLI running for this agent (from `SessionEvent::Spawned`), or that none is, once it ended under
    /// Devora's watch. A launch that finds a recorded CLI still running stops its whole tree first.
    pub fn record_cli(&mut self, cli: Option<&CliProcess>) -> Result<(), String> {
        let cli = cli
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage)?;
        self.conn
            .execute("UPDATE space SET cli_process=?1 WHERE id=0", [cli])
            .map_err(storage)?;
        Ok(())
    }

    /// A launch in `run`, with what it owes, in one write.
    pub fn record_launch(
        &mut self,
        run: &str,
        notice: Option<&RestartNotice>,
    ) -> Result<(), String> {
        let notice = notice
            .map(serde_json::to_string)
            .transpose()
            .map_err(storage)?;
        self.conn
            .execute(
                "UPDATE space SET launched_run=?1, restart_notice=?2 WHERE id=0",
                params![run, notice],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The notice's transcript row and the attempt it is sent as, committed
    /// together before the send.
    pub fn save_notice_attempt(
        &mut self,
        change: &mut TranscriptChange,
        notice: &RestartNotice,
    ) -> Result<(), String> {
        let TranscriptChange::Upsert { item } = change else {
            return Err("a restart notice must be a whole item".into());
        };
        let tx = self.conn.transaction().map_err(storage)?;
        save_items(&tx, &mut [&mut **item])?;
        tx.execute(
            "UPDATE space SET restart_notice=?1 WHERE id=0",
            [serde_json::to_string(notice).map_err(storage)?],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)
    }

    /// Owes `notice`, merged into one already owed (`RestartNotice::merge`).
    pub fn owe_notice(&mut self, notice: RestartNotice) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(storage)?;
        let stored: Option<String> = tx
            .query_row("SELECT restart_notice FROM space WHERE id=0", [], |row| {
                row.get(0)
            })
            .map_err(storage)?;
        let owed = match stored {
            Some(stored) => serde_json::from_str::<RestartNotice>(&stored)
                .map_err(storage)?
                .merge(notice),
            None => notice,
        };
        tx.execute(
            "UPDATE space SET restart_notice=?1 WHERE id=0",
            [serde_json::to_string(&owed).map_err(storage)?],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)
    }

    /// The CLI answered the notice sent as `attempt`.
    pub fn notice_delivered(&mut self, attempt: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE space SET restart_notice=NULL WHERE id=0 AND json_extract(restart_notice,'$.attempt')=?1",
                [attempt],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Stores what the agent subscribed to, and returns it with its number.
    pub fn add_subscription(&mut self, asked: &Asked) -> Result<Subscription, String> {
        self.conn
            .execute(
                "INSERT INTO subscriptions(subject,source,once,created_at,state) VALUES(?1,?2,?3,?4,?5)",
                params![
                    asked.subject,
                    serde_json::to_string(&asked.source).map_err(storage)?,
                    asked.once,
                    now_ms()?,
                    serde_json::to_string(&State::default()).map_err(storage)?,
                ],
            )
            .map_err(storage)?;
        Ok(Subscription {
            id: self.conn.last_insert_rowid(),
            subject: asked.subject.clone(),
            source: asked.source.clone(),
            once: asked.once,
            state: State::default(),
        })
    }

    /// The agent's subscriptions, oldest first.
    pub fn subscriptions(&self) -> Result<Vec<Subscription>, String> {
        let mut query = self
            .conn
            .prepare("SELECT id,subject,source,once,state FROM subscriptions ORDER BY id")
            .map_err(storage)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (id, subject, source, once, state) = row.map_err(storage)?;
            Ok(Subscription {
                id,
                subject,
                source: serde_json::from_str(&source).map_err(storage)?,
                once,
                state: serde_json::from_str(&state).map_err(storage)?,
            })
        })
        .collect()
    }

    /// Ends a subscription; false when the agent has none by that number.
    pub fn remove_subscription(&mut self, id: i64) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM subscriptions WHERE id=?1", [id])
            .map(|removed| removed > 0)
            .map_err(storage)
    }

    /// Queues `event` from the subscription `id`, only while the agent still has it: what a removed subscription's task
    /// sent before it was stopped is dropped. Ids aren't reused, so a removed one never comes back. False when dropped.
    pub fn queue_notification_from(
        &mut self,
        id: i64,
        event: &Notification,
    ) -> Result<bool, String> {
        self.conn
            .execute(
                "INSERT INTO notifications(subject,line,pointer,arrived_at) \
                 SELECT ?1,?2,?3,?4 WHERE EXISTS(SELECT 1 FROM subscriptions WHERE id=?5)",
                params![
                    event.subject(),
                    event.line(),
                    event.pointer(),
                    now_ms()?,
                    id
                ],
            )
            .map(|queued| queued > 0)
            .map_err(storage)
    }

    /// Ends a subscription the user removed and queues what the agent is told of it, together; false when the agent
    /// has none by that number, and then nothing is queued.
    pub fn remove_subscription_telling(
        &mut self,
        id: i64,
        notice: &Notification,
    ) -> Result<bool, String> {
        let tx = self.conn.transaction().map_err(storage)?;
        if tx
            .execute("DELETE FROM subscriptions WHERE id=?1", [id])
            .map_err(storage)?
            == 0
        {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO notifications(subject,line,pointer,arrived_at) VALUES(?1,?2,?3,?4)",
            params![notice.subject(), notice.line(), notice.pointer(), now_ms()?],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(true)
    }

    /// Drops the queued event `id` for the user, answering its subject; none when it isn't queued any more (a batch
    /// took it, or it was dropped already), and then nothing changes.
    pub fn drop_queued(&mut self, id: i64) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "DELETE FROM notifications WHERE id=?1 AND batch IS NULL RETURNING subject",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)
    }

    /// The events waiting for a batch as the user sees them, oldest first.
    pub fn inbox_queued(&self) -> Result<Vec<crate::inbox::InboxQueued>, String> {
        let mut query = self
            .conn
            .prepare(
                "SELECT id,subject,line,arrived_at FROM notifications WHERE batch IS NULL ORDER BY id",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([], |row| {
                Ok(crate::inbox::InboxQueued {
                    id: row.get(0)?,
                    subject: row.get(1)?,
                    line: row.get(2)?,
                    arrived_at: row.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(storage)?;
        rows.map(|row| row.map_err(storage)).collect()
    }

    /// Records how a subscription's runs go.
    pub fn set_subscription_state(&mut self, id: i64, state: &State) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE subscriptions SET state=?1 WHERE id=?2",
                params![serde_json::to_string(state).map_err(storage)?, id],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// Queues `event` for the agent.
    pub fn queue_notification(&mut self, event: &Notification) -> Result<(), String> {
        insert_notification(&self.conn, event)
    }

    /// The events waiting for a batch, oldest first.
    pub fn queued_notifications(&self) -> Result<Vec<Queued>, String> {
        let mut query = self
            .conn
            .prepare(
                "SELECT id,subject,line,pointer,resent FROM notifications WHERE batch IS NULL ORDER BY id",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, bool>(4)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (id, subject, line, pointer, resent) = row.map_err(storage)?;
            Ok(Queued {
                id,
                event: Notification::new(&subject, &line, pointer.as_deref())?,
                resent,
            })
        })
        .collect()
    }

    /// A batch's transcript row and the turn it is sent as, on the events it carries, committed together before the
    /// send.
    pub fn save_batch_attempt(
        &mut self,
        change: &mut TranscriptChange,
        turn: &str,
        events: &[i64],
    ) -> Result<(), String> {
        let TranscriptChange::Upsert { item } = change else {
            return Err("a batch of notifications must be a whole item".into());
        };
        let tx = self.conn.transaction().map_err(storage)?;
        save_items(&tx, &mut [&mut **item])?;
        for id in events {
            tx.execute(
                "UPDATE notifications SET batch=?1 WHERE id=?2",
                params![turn, id],
            )
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)
    }

    /// The CLI took the batch sent as `turn`: its events leave the queue.
    pub fn batch_delivered(&mut self, turn: &str) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM notifications WHERE batch=?1", [turn])
            .map_err(storage)?;
        Ok(())
    }

    /// The batch sent as `turn` may not have reached the agent: its events wait for the next one, marked.
    pub fn requeue_batch(&mut self, turn: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE notifications SET batch=NULL, resent=1 WHERE batch=?1",
                [turn],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// The batches sent and not answered, by the turn each was sent as.
    pub fn sent_batches(&self) -> Result<Vec<String>, String> {
        let mut query = self
            .conn
            .prepare("SELECT DISTINCT batch FROM notifications WHERE batch IS NOT NULL")
            .map_err(storage)?;
        let rows = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage)?;
        rows.map(|row| row.map_err(storage)).collect()
    }

    /// Sets a stored user row's delivery, and returns the row as stored now; none for a row that isn't stored, or
    /// isn't a user's.
    pub fn set_delivery(
        &mut self,
        sequence: u64,
        value: Option<Delivery>,
    ) -> Result<Option<TranscriptItem>, String> {
        let Some(mut item) = self
            .history(sequence.saturating_sub(1), 1)?
            .into_iter()
            .find(|item| item.sequence == sequence)
        else {
            return Ok(None);
        };
        let TranscriptContent::User { delivery, .. } = &mut item.content else {
            return Ok(None);
        };
        *delivery = value;
        let tx = self.conn.transaction().map_err(storage)?;
        save_items(&tx, &mut [&mut item])?;
        tx.commit().map_err(storage)?;
        Ok(Some(item))
    }

    /// The user rows still waiting for the agent, by sequence.
    pub fn waiting(&self) -> Result<Vec<u64>, String> {
        let mut query = self
            .conn
            .prepare(
                "SELECT sequence FROM events WHERE kind='user'
                 AND json_extract(payload,'$.content.User.delivery')='Waiting' ORDER BY sequence",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([], |row| row.get::<_, u64>(0))
            .map_err(storage)?;
        rows.map(|row| row.map_err(storage)).collect()
    }

    pub fn history(&self, after: u64, limit: u32) -> Result<Vec<TranscriptItem>, String> {
        self.history_query(
            "WHERE sequence > ?1 ORDER BY sequence LIMIT ?2",
            Some(after),
            limit,
        )
    }

    /// Exclusive backward cursor. None selects the newest page. Returned items
    /// are chronological, so callers can prepend each page without reversing it.
    pub fn history_before(
        &self,
        before: Option<u64>,
        limit: u32,
    ) -> Result<Vec<TranscriptItem>, String> {
        let upper = before
            .map(|sequence| sequence.saturating_sub(1))
            .unwrap_or(i64::MAX as u64);
        let mut items = self.history_query(
            "WHERE sequence <= ?1 ORDER BY sequence DESC LIMIT ?2",
            Some(upper),
            limit,
        )?;
        items.reverse();
        Ok(items)
    }

    /// The items `filter` selects (its `WHERE`, `ORDER BY` and `LIMIT`).
    fn history_query(
        &self,
        filter: &str,
        cursor: Option<u64>,
        limit: u32,
    ) -> Result<Vec<TranscriptItem>, String> {
        let version: u32 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(storage)?;
        if version == 1 {
            return Ok(vec![]);
        }
        // A read-only read leaves an older space unmigrated, and its items have no time.
        let created_at = if version < 6 { "NULL" } else { "created_at" };
        let mut query = self
            .conn
            .prepare(&format!(
                "SELECT sequence,cli_session,payload,{created_at} FROM events {filter}"
            ))
            .map_err(storage)?;
        let rows = query
            .query_map(params![cursor, limit], |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<u64>>(3)?,
                ))
            })
            .map_err(storage)?;
        rows.map(|row| {
            let (sequence, session, payload, created_at) = row.map_err(storage)?;
            let mut item = stored_item(sequence, &session, &payload)?;
            item.created_at_ms = created_at;
            Ok(item)
        })
        .collect()
    }

    pub fn fold(&self, session: &str) -> Result<devora_agent::transcript::Transcript, String> {
        let next = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(sequence),0)+1 FROM events",
                [],
                |row| row.get::<_, u64>(0),
            )
            .map_err(storage)?;
        let (has_prompt, marked) = self
            .conn
            .query_row(
                "SELECT
               EXISTS(SELECT 1 FROM events WHERE cli_session=?1 AND kind='user'),
               EXISTS(SELECT 1 FROM events WHERE cli_session=?1
                 AND json_extract(payload,'$.content.System.kind')='UnfinishedFirstPrompt')",
                [session],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        let mut query = self
            .conn
            .prepare(
                "SELECT sequence,cli_session,payload FROM events
             WHERE cli_session=?1 AND (
               json_extract(payload,'$.state') IN ('Pending','Streaming') OR (
                 kind='tool' AND json_extract(payload,'$.state')='Complete'
                 AND json_extract(payload,'$.content.Tool.result') IS NULL))
             ORDER BY sequence",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([session], |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?;
        let items = rows
            .map(|row| {
                let (sequence, session, payload) = row.map_err(storage)?;
                stored_item(sequence, &session, &payload)
            })
            .collect::<Result<Vec<_>, String>>()?;
        // The latest reply in the agent's own conversation, from any of its CLI sessions: the model it continues on.
        let latest_model: Option<String> = self
            .conn
            .query_row(
                "SELECT json_extract(payload,'$.content.Assistant.model') FROM events
             WHERE kind='assistant' AND json_extract(payload,'$.parent_tool_use_id') IS NULL
               AND json_extract(payload,'$.content.Assistant.model') IS NOT NULL
             ORDER BY sequence DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        Ok(devora_agent::transcript::Transcript::restore(
            items,
            session.into(),
            next,
            has_prompt,
            marked,
            latest_model,
        ))
    }
}

fn stored_item(sequence: u64, session: &str, payload: &str) -> Result<TranscriptItem, String> {
    let item: TranscriptItem = serde_json::from_str(payload).map_err(storage)?;
    if item.sequence != sequence || item.cli_session != session {
        return Err("transcript payload identity disagrees with its row".into());
    }
    Ok(item)
}

/// Whole transcript items, each in its CLI session, in the caller's transaction. An item's first store stamps it with
/// the time, which its later updates keep, and each item gets its stored time back.
fn save_items(
    tx: &rusqlite::Transaction<'_>,
    whole: &mut [&mut TranscriptItem],
) -> Result<(), String> {
    let now = now_ms()?;
    for item in whole {
        register_session(tx, &item.cli_session)?;
        let kind = match item.content {
            TranscriptContent::User { .. } => "user",
            TranscriptContent::Assistant { .. } => "assistant",
            TranscriptContent::Thinking { .. } => "thinking",
            TranscriptContent::Tool { .. } => "tool",
            TranscriptContent::System { .. } => "system",
            TranscriptContent::Unknown { .. } => "unknown",
        };
        let stored = tx.query_row("INSERT INTO events(sequence,cli_session,kind,payload,created_at) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(sequence) DO UPDATE SET kind=excluded.kind,payload=excluded.payload WHERE events.cli_session=excluded.cli_session RETURNING created_at",
            params![item.sequence, item.cli_session, kind, serde_json::to_string(&**item).map_err(storage)?, now], |row| row.get::<_, Option<u64>>(0)).optional().map_err(storage)?;
        let Some(created_at) = stored else {
            return Err("transcript sequence belongs to another CLI session".into());
        };
        item.created_at_ms = created_at;
    }
    Ok(())
}

fn now_ms() -> Result<u64, String> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(storage)?
        .as_millis() as u64)
}

fn register_session(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), String> {
    tx.execute("INSERT OR IGNORE INTO cli_sessions(session_id,position) SELECT ?1, COALESCE(MAX(position),0)+1 FROM cli_sessions", [id]).map_err(storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    const VERSION: u32 = MIGRATOR.version();
    use devora_agent::transcript::{ItemState, SystemKind};
    use std::collections::BTreeMap;

    #[test]
    fn a_changed_model_is_stored_with_the_agent() {
        let root = tempfile::tempdir().unwrap();
        let mut db = Db::create(
            &root.path().join("space.db"),
            &Identity {
                name: "Delta".into(),
            },
            &CreationForm {
                name: "Delta".into(),
                repos: vec![],
                inputs: BTreeMap::new(),
                keep_coding_instructions: true,
                model: Some(crate::ModelChoice {
                    model: "opus".into(),
                    effort: Some("high".into()),
                }),
                command: Some("claude-gateway".into()),
                github_identity: None,
                sections: Default::default(),
            },
            "instructions",
        )
        .unwrap();
        db.finish_creation().unwrap();
        let choice = crate::ModelChoice {
            model: "sonnet".into(),
            effort: Some("high".into()),
        };
        db.set_model(&choice).unwrap();
        let form = db.load().unwrap().1;
        assert_eq!(form.model, Some(choice));
        assert_eq!(form.command.as_deref(), Some("claude-gateway"));
    }

    #[test]
    fn the_template_notice_is_kept_replaced_and_none_in_a_space_from_before_it() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("space.db");
        let mut db = created(&path);
        assert_eq!(db.template_notice().unwrap(), None);
        db.set_template_notice("told once").unwrap();
        assert_eq!(db.template_notice().unwrap().as_deref(), Some("told once"));
        db.set_template_notice("a different reason").unwrap();
        assert_eq!(
            db.template_notice().unwrap().as_deref(),
            Some("a different reason")
        );
        db.conn
            .execute_batch(
                "ALTER TABLE space ADD COLUMN role TEXT NOT NULL DEFAULT ''; DROP TABLE base_notices; ALTER TABLE space DROP COLUMN template_notice; PRAGMA user_version = 14;",
            )
            .unwrap();
        drop(db);
        let old = Db::open(&path, true).unwrap();
        assert_eq!(
            old.template_notice().unwrap(),
            None,
            "a read takes an older version as it is"
        );
        drop(old);
        let upgraded = Db::open(&path, false).unwrap();
        assert_eq!(upgraded.template_notice().unwrap(), None);
    }

    #[test]
    fn a_version_12_space_upgrades_to_running_on_its_instructions_with_its_previous_model_kept() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("space.db");
        let db = created(&path);
        db.conn
            .execute_batch(
                "UPDATE space SET previous_model='null'; ALTER TABLE space ADD COLUMN role TEXT NOT NULL DEFAULT ''; DROP TABLE base_notices; ALTER TABLE space DROP COLUMN template_notice; \
                 DROP TABLE section_texts; ALTER TABLE space DROP COLUMN refresh_cut; ALTER TABLE space DROP COLUMN refresh_handoff; \
                 ALTER TABLE space DROP COLUMN compact_on_launch; ALTER TABLE space DROP COLUMN session_instructions; \
                 ALTER TABLE space DROP COLUMN original_form; ALTER TABLE space DROP COLUMN own_inputs; \
                 PRAGMA user_version = 12;",
            )
            .unwrap();
        drop(db);

        let db = Db::open(&path, false).unwrap();
        assert_eq!(
            db.conn
                .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
                .unwrap(),
            VERSION
        );
        assert_eq!(VERSION, 17);
        // Its conversation runs on the instructions it has, so nothing is pending, and its form is from before.
        assert_eq!(db.session_instructions().unwrap(), "instructions");
        assert!(!db.own_inputs().unwrap());
        assert_eq!(db.refresh_handoff().unwrap(), None);
        assert!(!db.refresh_cut().unwrap());
        assert_eq!(
            db.section_text("profile", "intro").unwrap(),
            None,
            "it keeps no section's text yet"
        );
        // Version 12's column is untouched.
        assert_eq!(db.previous_model().unwrap(), Some(None));
    }

    fn created(path: &Path) -> Db {
        let mut db = Db::create(
            path,
            &Identity {
                name: "Delta".into(),
            },
            &CreationForm {
                name: "Delta".into(),
                repos: vec![],
                inputs: BTreeMap::new(),
                keep_coding_instructions: true,
                model: None,
                command: None,
                github_identity: None,
                sections: Default::default(),
            },
            "instructions",
        )
        .unwrap();
        db.finish_creation().unwrap();
        db
    }

    fn reply(sequence: u64, session: &str, state: ItemState, text: &str) -> TranscriptChange {
        TranscriptChange::upsert(TranscriptItem {
            sequence,
            cli_session: session.into(),
            parent_tool_use_id: None,
            state,
            content: TranscriptContent::Assistant {
                text: text.into(),
                model: None,
            },
            created_at_ms: None,
        })
    }

    fn created_at(change: &TranscriptChange) -> Option<u64> {
        let TranscriptChange::Upsert { item } = change else {
            panic!("a whole item")
        };
        item.created_at_ms
    }

    #[test]
    fn an_item_keeps_the_time_it_was_first_stored_and_items_from_before_version_6_have_none() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("space.db");
        let session = uuid::Uuid::new_v4().to_string();
        let mut db = created(&path);
        db.save_changes(None, &mut [reply(1, &session, ItemState::Streaming, "old")])
            .unwrap();
        db.conn
            .execute_batch("ALTER TABLE space ADD COLUMN role TEXT NOT NULL DEFAULT ''; DROP TABLE base_notices; ALTER TABLE space DROP COLUMN template_notice; DROP TABLE section_texts; ALTER TABLE space DROP COLUMN refresh_cut; ALTER TABLE space DROP COLUMN refresh_handoff; ALTER TABLE space DROP COLUMN compact_on_launch; ALTER TABLE space DROP COLUMN session_instructions; ALTER TABLE space DROP COLUMN original_form; ALTER TABLE space DROP COLUMN own_inputs; ALTER TABLE space DROP COLUMN previous_model; ALTER TABLE space DROP COLUMN memory_thread; ALTER TABLE space DROP COLUMN memory_over; DROP TABLE github_posted; ALTER TABLE space DROP COLUMN github_identity; DROP TABLE subscriptions; DROP TABLE notifications; ALTER TABLE events DROP COLUMN created_at; ALTER TABLE space DROP COLUMN launched_command; PRAGMA user_version = 5;")
            .unwrap();
        drop(db);
        let unmigrated = Db::open(&path, true).unwrap();
        assert_eq!(unmigrated.history(0, 500).unwrap()[0].created_at_ms, None);
        drop(unmigrated);

        let mut db = Db::open(&path, false).unwrap();
        assert_eq!(
            db.conn
                .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
                .unwrap(),
            VERSION
        );
        assert_eq!(db.history(0, 500).unwrap()[0].created_at_ms, None);
        let mut old = [reply(1, &session, ItemState::Complete, "old, completed")];
        db.save_changes(None, &mut old).unwrap();
        assert_eq!(
            created_at(&old[0]),
            None,
            "an update doesn't date an old item"
        );

        let before = now_ms();
        let mut new = [reply(2, &session, ItemState::Streaming, "new")];
        db.save_changes(None, &mut new).unwrap();
        let stamped = created_at(&new[0]).expect("a new item is stamped");
        assert!((before..=now_ms()).contains(&stamped));
        std::thread::sleep(Duration::from_millis(5));
        let mut completed = [reply(2, &session, ItemState::Complete, "new, completed")];
        db.save_changes(None, &mut completed).unwrap();
        assert_eq!(created_at(&completed[0]), Some(stamped));

        let history = db.history(0, 500).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|item| item.created_at_ms)
                .collect::<Vec<_>>(),
            [None, Some(stamped)]
        );
        assert_eq!(db.history_before(None, 500).unwrap(), history);
        let payload: String = db
            .conn
            .query_row("SELECT payload FROM events WHERE sequence=2", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(
            !payload.contains("created_at"),
            "the column alone keeps the time"
        );
    }

    // A space from before notifications gets its queue when it is next opened for writing. A batch's events leave the
    // queue for the turn they were sent as, and come back together, marked, or are dropped together.
    #[test]
    fn a_batch_of_queued_notifications_is_dropped_or_queued_again_as_one() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("space.db");
        let session = uuid::Uuid::new_v4().to_string();
        let db = created(&path);
        db.conn
            .execute_batch(
                "ALTER TABLE space ADD COLUMN role TEXT NOT NULL DEFAULT ''; DROP TABLE base_notices; ALTER TABLE space DROP COLUMN template_notice; DROP TABLE section_texts; ALTER TABLE space DROP COLUMN refresh_cut; ALTER TABLE space DROP COLUMN refresh_handoff; ALTER TABLE space DROP COLUMN compact_on_launch; ALTER TABLE space DROP COLUMN session_instructions; ALTER TABLE space DROP COLUMN original_form; ALTER TABLE space DROP COLUMN own_inputs; ALTER TABLE space DROP COLUMN previous_model; ALTER TABLE space DROP COLUMN memory_thread; ALTER TABLE space DROP COLUMN memory_over; DROP TABLE github_posted; ALTER TABLE space DROP COLUMN github_identity; DROP TABLE subscriptions; \
                 DROP TABLE notifications; PRAGMA user_version = 7;",
            )
            .unwrap();
        drop(db);
        let mut db = Db::open(&path, false).unwrap();
        for line in ["first", "second", "third"] {
            db.queue_notification(&Notification::new("PR #7", line, Some("gh pr view 7")).unwrap())
                .unwrap();
        }
        let lines = |db: &Db| {
            db.queued_notifications()
                .unwrap()
                .into_iter()
                .map(|queued| (queued.event.line().to_owned(), queued.resent))
                .collect::<Vec<_>>()
        };
        let ids = |db: &Db, count: usize| {
            db.queued_notifications()
                .unwrap()
                .iter()
                .take(count)
                .map(|queued| queued.id)
                .collect::<Vec<_>>()
        };
        let mut row = reply(1, &session, ItemState::Pending, "the batch's row");
        let sent = ids(&db, 2);
        db.save_batch_attempt(&mut row, "turn-1", &sent).unwrap();
        assert_eq!(db.history(0, 500).unwrap().len(), 1);
        assert_eq!(lines(&db), [("third".into(), false)]);
        assert_eq!(db.sent_batches().unwrap(), ["turn-1"]);

        db.requeue_batch("turn-1").unwrap();
        assert_eq!(
            lines(&db),
            [
                ("first".into(), true),
                ("second".into(), true),
                ("third".into(), false)
            ]
        );
        assert!(db.sent_batches().unwrap().is_empty());

        let sent = ids(&db, 2);
        db.save_batch_attempt(&mut row, "turn-2", &sent).unwrap();
        db.batch_delivered("turn-2").unwrap();
        assert_eq!(lines(&db), [("third".into(), false)]);
        assert!(db.sent_batches().unwrap().is_empty());
    }

    fn now_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    #[test]
    fn lifecycle_and_whole_history_commit_atomically_and_deltas_never_write() {
        let root = tempfile::tempdir().unwrap();
        let mut db = created(&root.path().join("space.db"));
        let before = db.load().unwrap().3;
        let id = uuid::Uuid::new_v4().to_string();
        let item = TranscriptItem {
            sequence: 1,
            cli_session: id.clone(),
            parent_tool_use_id: None,
            state: ItemState::Complete,
            content: TranscriptContent::System {
                kind: SystemKind::Result,
                text: "Turn completed".into(),
                detail_json: "{}".into(),
            },
            created_at_ms: None,
        };
        let mut change = TranscriptChange::upsert(item.clone());
        let resume = Resume {
            session_id: id.clone(),
            has_conversation: true,
        };
        db.conn.execute_batch("CREATE TRIGGER fail_events BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'injected history failure'); END;").unwrap();
        assert!(db
            .save_changes(Some(&resume), std::slice::from_mut(&mut change.clone()))
            .is_err());
        assert_eq!(db.load().unwrap().3.session_id, before.session_id);
        assert!(!db.load().unwrap().3.has_conversation);
        assert!(db.history(0, 500).unwrap().is_empty());
        assert_eq!(
            db.conn
                .query_row("SELECT count(*) FROM cli_sessions", [], |row| row
                    .get::<_, u64>(0))
                .unwrap(),
            0
        );
        db.conn.execute_batch("DROP TRIGGER fail_events").unwrap();
        db.save_changes(Some(&resume), std::slice::from_mut(&mut change))
            .unwrap();
        assert!(db.load().unwrap().3.has_conversation);
        let TranscriptChange::Upsert { item: saved } = &change else {
            panic!()
        };
        assert!(saved.created_at_ms.is_some());
        assert_eq!(db.history(0, 500).unwrap(), [*saved.clone()]);
        let writes = db.conn.total_changes();
        db.save_changes(
            None,
            &mut [TranscriptChange::AppendText {
                sequence: 1,
                text: "transient".into(),
            }],
        )
        .unwrap();
        assert_eq!(db.conn.total_changes(), writes);
        for sequence in 2..=4 {
            db.save_changes(
                None,
                &mut [TranscriptChange::upsert(TranscriptItem {
                    sequence,
                    cli_session: id.clone(),
                    parent_tool_use_id: None,
                    state: ItemState::Complete,
                    content: TranscriptContent::Assistant {
                        text: sequence.to_string(),
                        model: None,
                    },
                    created_at_ms: None,
                })],
            )
            .unwrap();
        }
        assert_eq!(
            db.history(1, 2)
                .unwrap()
                .iter()
                .map(|i| i.sequence)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        let other = TranscriptItem {
            sequence: 1,
            cli_session: uuid::Uuid::new_v4().to_string(),
            parent_tool_use_id: None,
            state: ItemState::Complete,
            content: TranscriptContent::Assistant {
                text: "wrong session".into(),
                model: None,
            },
            created_at_ms: None,
        };
        assert!(db
            .save_changes(None, &mut [TranscriptChange::upsert(other)])
            .is_err());
        assert_eq!(db.history(0, 500).unwrap().len(), 4);
        let mut fold = db.fold(&id).unwrap();
        assert!(
            fold.items().is_empty(),
            "completed history must not seed the fold"
        );
        let change = fold.submit("pending".into());
        let TranscriptChange::Upsert { item } = &change else {
            panic!()
        };
        assert_eq!(item.sequence, 5);
        db.save_changes(None, &mut [change]).unwrap();
        let seeded = db.fold(&id).unwrap();
        assert_eq!(seeded.items().len(), 1);
        assert_eq!(seeded.items()[0].sequence, 5);
    }

    // What a subscription's task sent just before the user removed it can still be on its way to the actor.
    #[test]
    fn a_removed_subscriptions_late_events_are_dropped_and_its_removal_tells_the_agent_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = created(&dir.path().join("space.db"));
        let asked = crate::subscriptions::Asked::read(
            &serde_json::json!({"subject":"Nightly build","command":"./check.sh"}),
            0,
        )
        .unwrap();
        let id = db.add_subscription(&asked).unwrap().id;
        let event = Notification::new("Nightly build", "tick", None).unwrap();
        assert!(db.queue_notification_from(id, &event).unwrap());
        let notice = Notification::new("Nightly build", "removed", None).unwrap();
        assert!(db.remove_subscription_telling(id, &notice).unwrap());
        assert!(!db.queue_notification_from(id, &event).unwrap());
        assert!(!db.remove_subscription_telling(id, &notice).unwrap());
        let lines: Vec<_> = db
            .inbox_queued()
            .unwrap()
            .into_iter()
            .map(|queued| queued.line)
            .collect();
        assert_eq!(lines, ["tick", "removed"]);
        // Ids aren't reused: the next subscription's isn't the removed one's.
        assert_ne!(db.add_subscription(&asked).unwrap().id, id);
    }

    // The user drops a notification that is still queued; one a batch took is on its way to the agent, and stays.
    #[test]
    fn only_a_notification_still_queued_can_be_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = created(&dir.path().join("space.db"));
        for (subject, line) in [("CI", "failed"), ("CI", "passed"), ("Timer", "due")] {
            db.queue_notification(&Notification::new(subject, line, None).unwrap())
                .unwrap();
        }
        let ids: Vec<i64> = db.inbox_queued().unwrap().iter().map(|q| q.id).collect();
        let mut row = reply(
            1,
            &uuid::Uuid::new_v4().to_string(),
            ItemState::Pending,
            "the batch's row",
        );
        db.save_batch_attempt(&mut row, "turn-1", &ids[2..])
            .unwrap();

        assert_eq!(db.drop_queued(ids[0]).unwrap().as_deref(), Some("CI"));
        assert_eq!(db.drop_queued(ids[0]).unwrap(), None, "dropped already");
        assert_eq!(db.drop_queued(ids[2]).unwrap(), None, "in a batch");
        let lines: Vec<_> = db
            .inbox_queued()
            .unwrap()
            .into_iter()
            .map(|q| q.line)
            .collect();
        assert_eq!(lines, ["passed"]);
        assert_eq!(db.sent_batches().unwrap(), ["turn-1"]);
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn form() -> CreationForm {
        CreationForm {
            name: "Delta".into(),
            repos: vec![],
            inputs: BTreeMap::new(),
            keep_coding_instructions: true,
            model: None,
            command: None,
            github_identity: None,
            sections: Default::default(),
        }
    }

    /// Every table with its columns (name, type, not null, default, primary key) and every index, which is what a
    /// schema is, whatever its SQL's text (`create` and a migration can format it differently).
    fn schema(conn: &Connection) -> Vec<String> {
        let mut names = conn
            .prepare("SELECT type, name, tbl_name FROM sqlite_master ORDER BY name")
            .unwrap();
        names
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .unwrap()
            .map(Result::unwrap)
            .map(|(kind, name, table)| {
                if kind != "table" {
                    return format!("{kind} {name} on {table}");
                }
                let mut columns = conn
                    .prepare(&format!("PRAGMA table_info('{name}')"))
                    .unwrap();
                let columns: Vec<String> = columns
                    .query_map([], |row| {
                        Ok(format!(
                            "{} {} {} {:?} {}",
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, bool>(3)?,
                            row.get::<_, Option<String>>(4)?,
                            row.get::<_, u32>(5)?
                        ))
                    })
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                format!("table {name}: {}", columns.join(", "))
            })
            .collect()
    }

    fn fresh_schema() -> Vec<String> {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fresh.db");
        let identity = Identity {
            name: "Delta".into(),
        };
        let db = Db::create(&path, &identity, &form(), "instructions").unwrap();
        schema(&db.conn)
    }

    /// A space at every past version (with a conversation, an item once there is history) opens for writing as the
    /// current version: the schema a new space gets, and its data kept.
    #[test]
    fn a_space_of_every_past_version_upgrades_to_the_current_schema_and_keeps_its_data() {
        let fresh = fresh_schema();
        for version in 1..MIGRATOR.version() {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("space.db");
            let session = "11111111-1111-1111-1111-111111111111";
            let mut conn = Connection::open(&path).unwrap();
            MIGRATOR.build(&mut conn, version).unwrap();
            // Every version so far has the role; one after 16 won't.
            conn.execute(
                "INSERT INTO space(id,name,role,form,instructions,session_id,has_conversation,ready) VALUES (0,'Delta','Developer',?1,'instructions',?2,1,1)",
                params![serde_json::to_string(&form()).unwrap(), session],
            )
            .unwrap();
            if version >= 2 {
                conn.execute_batch(&format!(
                    "INSERT INTO cli_sessions(session_id,position) VALUES ('{session}',1);
                     INSERT INTO events(sequence,cli_session,kind,payload) VALUES (1,'{session}','assistant','{{}}');"
                ))
                .unwrap();
            }
            drop(conn);

            let db = Db::open(&path, false).unwrap();
            assert_eq!(
                db.conn
                    .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
                    .unwrap(),
                MIGRATOR.version(),
                "from version {version}"
            );
            assert_eq!(schema(&db.conn), fresh, "from version {version}");
            let (identity, _, instructions, resume) = db.load().unwrap();
            assert_eq!(
                (identity.name.as_str(), instructions.as_str()),
                ("Delta", "instructions")
            );
            assert_eq!(resume.session_id, session, "from version {version}");
            assert!(resume.has_conversation, "from version {version}");
            let sessions: Vec<(String, u32)> = db
                .conn
                .prepare("SELECT session_id, position FROM cli_sessions")
                .unwrap()
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            assert_eq!(
                sessions,
                [(session.to_owned(), 1)],
                "from version {version}: the conversation's session is its history's first"
            );
            let events: u32 = db
                .conn
                .query_row("SELECT COUNT(*) FROM events", [], |row| row.get(0))
                .unwrap();
            assert_eq!(events, u32::from(version >= 2), "from version {version}");
            assert_eq!(
                db.previous_model().unwrap(),
                None,
                "from version {version}: no switch to go back from"
            );
        }
    }

    #[test]
    fn a_role_goes_from_a_space_that_had_one_in_either_place_and_a_blank_one_no_longer_refuses_it()
    {
        let base = json!({"name": "Delta", "repos": [], "keep_coding_instructions": false});
        let with = |extra: serde_json::Value| {
            let mut form = base.clone();
            form.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            form
        };
        for (stored, form) in [
            (
                "Developer",
                with(
                    json!({"role": "Developer", "inputs": {"agent.role": "Tester", "team": "core"}}),
                ),
            ),
            (" ", with(json!({"role": null, "inputs": {"team": "core"}}))),
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join("space.db");
            let mut conn = Connection::open(&path).unwrap();
            MIGRATOR.build(&mut conn, 16).unwrap();
            conn.execute(
                "INSERT INTO space(id,name,role,form,instructions,session_id,has_conversation,ready) VALUES (0,'Delta',?1,?2,'instructions','11111111-1111-1111-1111-111111111111',1,1)",
                params![stored, form.to_string()],
            )
            .unwrap();
            drop(conn);

            let db = Db::open(&path, false).unwrap();
            db.load().unwrap();
            let form: String = db
                .conn
                .query_row("SELECT form FROM space", [], |row| row.get(0))
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&form).unwrap(),
                with(json!({"inputs": {"team": "core"}})),
                "only the role went"
            );
        }
    }

    /// What `create` ran before its schema came from the Migrator, version 9's: a space it made opens and reads as
    /// one made now.
    #[test]
    fn a_space_created_before_the_migrator_opens_as_one_created_now() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("space.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(&format!(
            "BEGIN;
             CREATE TABLE space (
              id INTEGER PRIMARY KEY CHECK(id = 0),
              name TEXT NOT NULL,
              role TEXT NOT NULL,
              form TEXT NOT NULL,
              instructions TEXT NOT NULL,
              session_id TEXT NOT NULL,
              has_conversation INTEGER NOT NULL CHECK(has_conversation IN (0,1)),
              ready INTEGER NOT NULL CHECK(ready IN (0,1))
             );
             PRAGMA user_version = 1;
             {HISTORY_SCHEMA}{RESTART_SCHEMA}{CLI_SCHEMA}{THRESHOLD_SCHEMA}{CREATED_AT_SCHEMA}{COMMAND_SCHEMA}{NOTIFICATIONS_SCHEMA}{SUBSCRIPTIONS_SCHEMA}
             PRAGMA user_version = 9;
             INSERT INTO space(id,name,role,form,instructions,session_id,has_conversation,ready) VALUES (0,'Delta','Developer','{}','instructions','11111111-1111-1111-1111-111111111111',0,1);
             COMMIT;",
            serde_json::to_string(&form()).unwrap()
        ))
        .unwrap();
        drop(conn);

        let db = Db::open(&path, false).unwrap();
        assert_eq!(schema(&db.conn), fresh_schema());
        assert_eq!(db.load().unwrap().0.name, "Delta");
    }
}
