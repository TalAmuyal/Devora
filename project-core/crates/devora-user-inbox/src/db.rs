//! The database: its schema as one list of steps, and the queries behind `UserInbox`.
//!
//! Every message of a thread has the same `archived`: archiving acts on the whole conversation, and a new message
//! unarchives it. So a conversation is archived when its latest message is.

use crate::{
    Conversation, Counts, Error, Filter, List, Message, MessageKind, NewMessage, ProfileCount,
    SenderKind, BODY_LIMIT, PAGE_LIMIT, PREVIEW_CHARS, SENDER_LIMIT, SUBJECT_LIMIT,
};
use devora_sqlite::{Migrator, Open, Step};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

const MIGRATOR: Migrator = Migrator {
    steps: &[Step::Sql(
        "CREATE TABLE messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile TEXT NOT NULL,
            thread INTEGER NOT NULL,
            sender_kind TEXT NOT NULL CHECK (sender_kind IN ('agent', 'subscription', 'user')),
            sender TEXT NOT NULL,
            kind TEXT CHECK (kind IN ('question', 'fyi')),
            subject TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            read INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX messages_list ON messages (archived, profile, created_at);
        CREATE INDEX messages_thread ON messages (thread);",
    )],
};

pub(crate) fn open(path: &Path) -> Result<Connection, Error> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|error| Error::Db(format!("can't create {}: {error}", dir.display())))?;
    }
    migrated(devora_sqlite::open(
        path,
        Open {
            read_only: false,
            exclusive: false,
        },
    )?)
}

pub(crate) fn in_memory() -> Result<Connection, Error> {
    migrated(Connection::open_in_memory()?)
}

fn migrated(mut conn: Connection) -> Result<Connection, Error> {
    let tx = conn.transaction()?;
    MIGRATOR.migrate(&tx, 0)?;
    tx.commit()?;
    Ok(conn)
}

fn sender_kind_text(kind: SenderKind) -> &'static str {
    match kind {
        SenderKind::Agent => "agent",
        SenderKind::Subscription => "subscription",
        SenderKind::User => "user",
    }
}

fn sender_kind_of(text: &str) -> rusqlite::Result<SenderKind> {
    match text {
        "agent" => Ok(SenderKind::Agent),
        "subscription" => Ok(SenderKind::Subscription),
        "user" => Ok(SenderKind::User),
        other => Err(rusqlite::Error::InvalidColumnType(
            0,
            other.into(),
            rusqlite::types::Type::Text,
        )),
    }
}

fn kind_text(kind: Option<MessageKind>) -> Option<&'static str> {
    kind.map(|kind| match kind {
        MessageKind::Question => "question",
        MessageKind::Fyi => "fyi",
    })
}

fn kind_of(text: Option<String>) -> Option<MessageKind> {
    match text.as_deref() {
        Some("question") => Some(MessageKind::Question),
        Some("fyi") => Some(MessageKind::Fyi),
        _ => None,
    }
}

fn check_length(what: &str, text: &str, limit: usize) -> Result<(), Error> {
    let length = text.chars().count();
    if length > limit {
        return Err(Error::Invalid(format!(
            "the {what} is {length} characters, more than the {limit} allowed"
        )));
    }
    Ok(())
}

pub(crate) fn post(conn: &mut Connection, message: &NewMessage, now_ms: i64) -> Result<i64, Error> {
    if !message.profile.starts_with('/') {
        return Err(Error::Invalid(format!(
            "the profile must be a profile's path, not {:?}",
            message.profile
        )));
    }
    if message.sender.trim().is_empty() {
        return Err(Error::Invalid("a message needs a sender".into()));
    }
    check_length("sender", &message.sender, SENDER_LIMIT)?;
    check_length("subject", &message.subject, SUBJECT_LIMIT)?;
    if message.body.trim().is_empty() {
        return Err(Error::Invalid("a message needs a body".into()));
    }
    check_length("body", &message.body, BODY_LIMIT)?;
    match (message.sender_kind, message.kind) {
        (SenderKind::Agent, Some(_))
        | (SenderKind::Subscription, Some(MessageKind::Fyi))
        | (SenderKind::User, None) => {}
        (SenderKind::Agent, None) => {
            return Err(Error::Invalid(
                "an agent's message is a question or an FYI".into(),
            ))
        }
        (SenderKind::Subscription, _) => {
            return Err(Error::Invalid("a subscription's message is an FYI".into()))
        }
        (SenderKind::User, Some(_)) => {
            return Err(Error::Invalid("the user's reply has no kind".into()))
        }
    }

    let tx = conn.transaction()?;
    let subject = match message.thread {
        Some(thread) => {
            let (profile, subject): (String, String) = tx
                .query_row(
                    "SELECT profile, subject FROM messages WHERE id = ?1 AND thread = ?1",
                    [thread],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?
                .ok_or(Error::NoThread(thread))?;
            if profile != message.profile {
                return Err(Error::Invalid(format!(
                    "conversation {thread} belongs to {profile}, not {}",
                    message.profile
                )));
            }
            // A reply names its thread's subject unless it gives its own.
            if message.subject.trim().is_empty() {
                subject
            } else {
                message.subject.clone()
            }
        }
        None if message.sender_kind == SenderKind::User => {
            return Err(Error::Invalid(
                "the user replies in a conversation; starting one isn't possible yet".into(),
            ));
        }
        None if message.subject.trim().is_empty() => {
            return Err(Error::Invalid("a new conversation needs a subject".into()))
        }
        None => message.subject.clone(),
    };
    tx.execute(
        "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at, read)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            message.profile,
            message.thread.unwrap_or(0),
            sender_kind_text(message.sender_kind),
            message.sender,
            kind_text(message.kind),
            subject,
            message.body,
            now_ms,
            // The user has read what they wrote.
            message.sender_kind == SenderKind::User,
        ],
    )?;
    let id = tx.last_insert_rowid();
    match message.thread {
        // A new message brings an archived conversation back.
        Some(thread) => tx.execute(
            "UPDATE messages SET archived = 0 WHERE thread = ?1",
            [thread],
        )?,
        None => tx.execute("UPDATE messages SET thread = id WHERE id = ?1", [id])?,
    };
    tx.commit()?;
    Ok(id)
}

pub(crate) fn list(conn: &Connection, list: &List) -> Result<Vec<Conversation>, Error> {
    let archived = match list.filter {
        Filter::Inbox => "AND latest.archived = 0",
        Filter::All => "",
        Filter::Archived => "AND latest.archived = 1",
    };
    let sql = format!(
        "SELECT latest.thread, latest.profile, first.subject, latest.id, latest.sender_kind, latest.sender,
                COALESCE(latest.kind, first.kind), substr(latest.body, 1, {PREVIEW_CHARS}), latest.created_at,
                (SELECT COUNT(*) FROM messages m WHERE m.thread = latest.thread),
                EXISTS (SELECT 1 FROM messages m WHERE m.thread = latest.thread AND m.read = 0),
                latest.archived
         FROM messages latest JOIN messages first ON first.id = latest.thread
         WHERE latest.id = (SELECT MAX(id) FROM messages m WHERE m.thread = latest.thread)
           AND (?1 IS NULL OR latest.profile = ?1)
           AND (?2 IS NULL OR latest.id < ?2)
           {archived}
         ORDER BY latest.id DESC
         LIMIT ?3"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(
        params![list.profile, list.before, list.limit.min(PAGE_LIMIT)],
        |row| {
            Ok(Conversation {
                thread: row.get(0)?,
                profile: row.get(1)?,
                subject: row.get(2)?,
                latest: row.get(3)?,
                sender_kind: sender_kind_of(&row.get::<_, String>(4)?)?,
                sender: row.get(5)?,
                kind: kind_of(row.get(6)?),
                preview: row.get(7)?,
                latest_at_ms: row.get(8)?,
                messages: row.get(9)?,
                unread: row.get(10)?,
                archived: row.get(11)?,
            })
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn message(row: &Row) -> rusqlite::Result<Message> {
    Ok(Message {
        id: row.get(0)?,
        profile: row.get(1)?,
        thread: row.get(2)?,
        sender_kind: sender_kind_of(&row.get::<_, String>(3)?)?,
        sender: row.get(4)?,
        kind: kind_of(row.get(5)?),
        subject: row.get(6)?,
        body: row.get(7)?,
        created_at_ms: row.get(8)?,
        read: row.get(9)?,
        archived: row.get(10)?,
    })
}

pub(crate) fn thread(conn: &Connection, thread: i64) -> Result<Vec<Message>, Error> {
    let mut statement = conn.prepare(
        "SELECT id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived
         FROM messages WHERE thread = ?1 ORDER BY id",
    )?;
    let messages = statement
        .query_map([thread], message)?
        .collect::<Result<Vec<_>, _>>()?;
    if messages.is_empty() {
        return Err(Error::NoThread(thread));
    }
    Ok(messages)
}

pub(crate) fn counts(conn: &Connection) -> Result<Counts, Error> {
    let mut statement = conn.prepare(
        "SELECT profile, COUNT(DISTINCT thread) FROM messages WHERE read = 0 AND archived = 0
         GROUP BY profile ORDER BY profile",
    )?;
    let by_profile = statement
        .query_map([], |row| {
            Ok(ProfileCount {
                profile: row.get(0)?,
                unread: row.get(1)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Counts {
        unread: by_profile.iter().map(|count| count.unread).sum(),
        by_profile,
    })
}

/// Runs `sql` on a thread (its one parameter), which must exist.
fn on_thread(conn: &mut Connection, thread: i64, sql: &str) -> Result<(), Error> {
    let tx = conn.transaction()?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE thread = ?1)",
        [thread],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(Error::NoThread(thread));
    }
    tx.execute(sql, [thread])?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn mark_read(conn: &mut Connection, thread: i64) -> Result<(), Error> {
    on_thread(
        conn,
        thread,
        "UPDATE messages SET read = 1 WHERE thread = ?1",
    )
}

pub(crate) fn mark_unread(conn: &mut Connection, thread: i64) -> Result<(), Error> {
    on_thread(
        conn,
        thread,
        "UPDATE messages SET read = 0
         WHERE id = (SELECT MAX(id) FROM messages WHERE thread = ?1 AND sender_kind != 'user')",
    )
}

pub(crate) fn set_archived(
    conn: &mut Connection,
    thread: i64,
    archived: bool,
) -> Result<(), Error> {
    on_thread(
        conn,
        thread,
        if archived {
            "UPDATE messages SET archived = 1 WHERE thread = ?1"
        } else {
            "UPDATE messages SET archived = 0 WHERE thread = ?1"
        },
    )
}

pub(crate) fn delete(conn: &mut Connection, thread: i64) -> Result<(), Error> {
    on_thread(conn, thread, "DELETE FROM messages WHERE thread = ?1")
}

pub(crate) fn delete_archived(conn: &mut Connection, profile: Option<&str>) -> Result<u32, Error> {
    let tx = conn.transaction()?;
    let threads: u32 = tx.query_row(
        "SELECT COUNT(DISTINCT thread) FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1)",
        [profile],
        |row| row.get(0),
    )?;
    tx.execute(
        "DELETE FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1)",
        [profile],
    )?;
    tx.commit()?;
    Ok(threads)
}
