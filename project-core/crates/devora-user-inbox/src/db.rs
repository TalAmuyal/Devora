//! The database: its schema as one list of steps, and the queries behind `UserInbox`.
//!
//! Every message of a thread has the same `archived`: archiving acts on the whole conversation, and a new message
//! unarchives it. So a conversation is archived when its latest message is.

use crate::{
    Conversation, Counts, Error, Filter, List, Message, MessageKind, NewMessage, NewMessageDraft,
    ProfileCount, SenderKind, BODY_LIMIT, DRAFT_LIMIT, PAGE_LIMIT, PREVIEW_CHARS, SENDER_LIMIT,
    SUBJECT_LIMIT,
};
use devora_sqlite::{Migrator, Open, Step};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

pub(crate) const MIGRATOR: Migrator = Migrator {
    steps: &[
        Step::Sql(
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
        ),
        // The user's own subscriptions (`devora-core`'s `UserSubscriptions`): what they watch and how their runs go, as
        // JSON this crate doesn't read, and the conversation their messages go to, set by the first.
        Step::Sql(
            "CREATE TABLE subscriptions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile TEXT NOT NULL,
            subject TEXT NOT NULL,
            source TEXT NOT NULL,
            once INTEGER NOT NULL,
            state TEXT NOT NULL,
            thread INTEGER,
            created_at INTEGER NOT NULL
        );",
        ),
        // The agent a conversation the user starts is for, on its first message (`NewMessage::recipient`).
        Step::Sql(
            "ALTER TABLE messages ADD COLUMN recipient TEXT CHECK (recipient IS NULL OR sender_kind = 'user');",
        ),
        // A structured subscription (`NewSubscription::structured`), and the conversation each of its keys posts to,
        // set by the key's first message (`post_keyed`).
        Step::Sql(
            "ALTER TABLE subscriptions ADD COLUMN structured INTEGER NOT NULL DEFAULT 0;
        CREATE TABLE subscription_threads (
            subscription INTEGER NOT NULL,
            key TEXT NOT NULL,
            thread INTEGER NOT NULL,
            PRIMARY KEY (subscription, key)
        );",
        ),
        // What the user is writing (`UserInbox::set_draft`, `set_new_message`): a reply's draft per conversation, and the
        // one new message, kept across a relaunch.
        Step::Sql(
            "CREATE TABLE drafts (
            thread INTEGER PRIMARY KEY,
            text TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE TABLE new_message (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            recipient TEXT NOT NULL,
            subject TEXT NOT NULL,
            body TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );",
        ),
        // The suggestion kind (`MessageKind::Suggestion`). SQLite can't change a CHECK in place, so the table is made
        // again as it now is, in one transaction with the rest of the migration. Its AUTOINCREMENT counter is carried
        // over: a thread is its first message's id, and a deleted conversation's id must never come back, since a
        // subscription's thread, a key's or a draft may still name it.
        Step::Sql(
            "CREATE TABLE messages_new (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile TEXT NOT NULL,
            thread INTEGER NOT NULL,
            sender_kind TEXT NOT NULL CHECK (sender_kind IN ('agent', 'subscription', 'user')),
            sender TEXT NOT NULL,
            kind TEXT CHECK (kind IN ('question', 'fyi', 'suggestion')),
            subject TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            read INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            recipient TEXT CHECK (recipient IS NULL OR sender_kind = 'user')
        );
        INSERT INTO messages_new (id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient)
            SELECT id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient FROM messages;
        DELETE FROM sqlite_sequence WHERE name = 'messages_new';
        INSERT INTO sqlite_sequence (name, seq) SELECT 'messages_new', seq FROM sqlite_sequence WHERE name = 'messages';
        DROP TABLE messages;
        ALTER TABLE messages_new RENAME TO messages;
        CREATE INDEX messages_list ON messages (archived, profile, created_at);
        CREATE INDEX messages_thread ON messages (thread);",
        ),
        // The conversations the user bookmarked (`UserInbox::mark_new_from`): only that they are, since the read flags
        // say where the mark is.
        Step::Sql("CREATE TABLE bookmarks (thread INTEGER PRIMARY KEY);"),
        // Devora's own sender (`SenderKind::Devora`), made again as the suggestion kind's step made it, for the same
        // reasons.
        Step::Sql(
            "CREATE TABLE messages_new (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            profile TEXT NOT NULL,
            thread INTEGER NOT NULL,
            sender_kind TEXT NOT NULL CHECK (sender_kind IN ('agent', 'subscription', 'user', 'devora')),
            sender TEXT NOT NULL,
            kind TEXT CHECK (kind IN ('question', 'fyi', 'suggestion')),
            subject TEXT NOT NULL,
            body TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            read INTEGER NOT NULL DEFAULT 0,
            archived INTEGER NOT NULL DEFAULT 0,
            recipient TEXT CHECK (recipient IS NULL OR sender_kind = 'user')
        );
        INSERT INTO messages_new (id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient)
            SELECT id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient FROM messages;
        DELETE FROM sqlite_sequence WHERE name = 'messages_new';
        INSERT INTO sqlite_sequence (name, seq) SELECT 'messages_new', seq FROM sqlite_sequence WHERE name = 'messages';
        DROP TABLE messages;
        ALTER TABLE messages_new RENAME TO messages;
        CREATE INDEX messages_list ON messages (archived, profile, created_at);
        CREATE INDEX messages_thread ON messages (thread);",
        ),
        // The conversation each of Devora's keys posts to in a profile (`UserInbox::post_from_devora_keyed`), set by
        // the key's first message.
        Step::Sql(
            "CREATE TABLE devora_threads (
            profile TEXT NOT NULL,
            key TEXT NOT NULL,
            thread INTEGER NOT NULL,
            PRIMARY KEY (profile, key)
        );",
        ),
    ],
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
        SenderKind::Devora => "devora",
    }
}

fn sender_kind_of(text: &str) -> rusqlite::Result<SenderKind> {
    match text {
        "agent" => Ok(SenderKind::Agent),
        "subscription" => Ok(SenderKind::Subscription),
        "user" => Ok(SenderKind::User),
        "devora" => Ok(SenderKind::Devora),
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
        MessageKind::Suggestion => "suggestion",
    })
}

fn kind_of(text: Option<String>) -> Option<MessageKind> {
    match text.as_deref() {
        Some("question") => Some(MessageKind::Question),
        Some("fyi") => Some(MessageKind::Fyi),
        Some("suggestion") => Some(MessageKind::Suggestion),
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
    let tx = conn.transaction()?;
    let id = insert(&tx, message, now_ms)?;
    tx.commit()?;
    Ok(id)
}

/// Checks and inserts a message in `tx`, the caller's transaction.
fn insert(tx: &Connection, message: &NewMessage, now_ms: i64) -> Result<i64, Error> {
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
    match (&message.recipient, message.sender_kind, message.thread) {
        (None, _, _) => {}
        (Some(recipient), SenderKind::User, None) => {
            if recipient.trim().is_empty() {
                return Err(Error::Invalid("a recipient is an agent's name".into()));
            }
            check_length("recipient", recipient, SENDER_LIMIT)?;
        }
        (Some(_), _, _) => {
            return Err(Error::Invalid(
                "only the first message of a conversation the user starts has a recipient".into(),
            ))
        }
    }
    match (message.sender_kind, message.kind) {
        (SenderKind::Agent, Some(_))
        | (SenderKind::Subscription | SenderKind::Devora, Some(MessageKind::Fyi))
        | (SenderKind::User, None) => {}
        (SenderKind::Agent, None) => {
            return Err(Error::Invalid(
                "an agent's message is a question, an FYI or a suggestion".into(),
            ))
        }
        (SenderKind::Subscription, _) => {
            return Err(Error::Invalid("a subscription's message is an FYI".into()))
        }
        (SenderKind::Devora, _) => return Err(Error::Invalid("Devora's message is an FYI".into())),
        (SenderKind::User, Some(_)) => {
            return Err(Error::Invalid("the user's reply has no kind".into()))
        }
    }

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
        None if message.sender_kind == SenderKind::User && message.recipient.is_none() => {
            return Err(Error::Invalid(
                "a conversation the user starts is with an agent: it needs a recipient".into(),
            ));
        }
        None if message.subject.trim().is_empty() => {
            return Err(Error::Invalid("a new conversation needs a subject".into()))
        }
        None => message.subject.clone(),
    };
    tx.execute(
        "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at, read, recipient)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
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
            message.recipient,
        ],
    )?;
    let id = tx.last_insert_rowid();
    match message.thread {
        Some(thread) => {
            // A new message brings an archived conversation back.
            tx.execute(
                "UPDATE messages SET archived = 0 WHERE thread = ?1",
                [thread],
            )?;
            if message.sender_kind == SenderKind::User {
                set_read(tx, thread)?;
            }
        }
        None => {
            tx.execute("UPDATE messages SET thread = id WHERE id = ?1", [id])?;
        }
    }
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
                (SELECT m.kind FROM messages m WHERE m.thread = latest.thread AND m.kind IS NOT NULL
                 ORDER BY m.id DESC LIMIT 1), substr(latest.body, 1, {PREVIEW_CHARS}), latest.created_at,
                (SELECT COUNT(*) FROM messages m WHERE m.thread = latest.thread),
                EXISTS (SELECT 1 FROM messages m WHERE m.thread = latest.thread AND m.read = 0),
                latest.archived, first.recipient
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
                recipient: row.get(12)?,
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
        recipient: row.get(11)?,
    })
}

pub(crate) fn thread(conn: &Connection, thread: i64) -> Result<Vec<Message>, Error> {
    let mut statement = conn.prepare(
        "SELECT id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient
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
    let tx = conn.transaction()?;
    if set_read(&tx, thread)? == 0 {
        return Err(Error::NoThread(thread));
    }
    tx.commit()?;
    Ok(())
}

/// Marks the conversation read, its bookmark gone, in the caller's transaction; returns how many messages it has.
fn set_read(tx: &Connection, thread: i64) -> Result<usize, Error> {
    let messages = tx.execute("UPDATE messages SET read = 1 WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM bookmarks WHERE thread = ?1", [thread])?;
    Ok(messages)
}

pub(crate) fn mark_new_from(conn: &mut Connection, thread: i64, message: i64) -> Result<(), Error> {
    let tx = conn.transaction()?;
    let in_thread: Option<i64> = tx
        .query_row(
            "SELECT thread FROM messages WHERE id = ?1",
            [message],
            |row| row.get(0),
        )
        .optional()?;
    match in_thread {
        None if !thread_exists(&tx, thread)? => return Err(Error::NoThread(thread)),
        Some(found) if found == thread => {}
        _ => {
            return Err(Error::Invalid(format!(
                "message {message} isn't in conversation {thread}"
            )))
        }
    }
    let others_from_it: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE thread = ?1 AND id >= ?2 AND sender_kind != 'user')",
        [thread, message],
        |row| row.get(0),
    )?;
    if !others_from_it {
        return Err(Error::Invalid(format!(
            "conversation {thread} has nothing but the user's own messages from message {message} on"
        )));
    }
    tx.execute(
        "UPDATE messages SET read = (id < ?2 OR sender_kind = 'user') WHERE thread = ?1",
        [thread, message],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO bookmarks (thread) VALUES (?1)",
        [thread],
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn bookmark(conn: &Connection, thread: i64) -> Result<Option<i64>, Error> {
    if !thread_exists(conn, thread)? {
        return Err(Error::NoThread(thread));
    }
    Ok(conn.query_row(
        "SELECT MIN(id) FROM messages
         WHERE thread = ?1 AND read = 0 AND sender_kind != 'user' AND EXISTS (SELECT 1 FROM bookmarks WHERE thread = ?1)",
        [thread],
        |row| row.get(0),
    )?)
}

fn thread_exists(conn: &Connection, thread: i64) -> Result<bool, Error> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE thread = ?1)",
        [thread],
        |row| row.get(0),
    )?)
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
    let tx = conn.transaction()?;
    if tx.execute("DELETE FROM messages WHERE thread = ?1", [thread])? == 0 {
        return Err(Error::NoThread(thread));
    }
    tx.execute("DELETE FROM drafts WHERE thread = ?1", [thread])?;
    tx.execute("DELETE FROM bookmarks WHERE thread = ?1", [thread])?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn delete_archived(conn: &mut Connection, profile: Option<&str>) -> Result<u32, Error> {
    let tx = conn.transaction()?;
    let threads: u32 = tx.query_row(
        "SELECT COUNT(DISTINCT thread) FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1)",
        [profile],
        |row| row.get(0),
    )?;
    tx.execute(
        "DELETE FROM drafts WHERE thread IN
            (SELECT thread FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1))",
        [profile],
    )?;
    tx.execute(
        "DELETE FROM bookmarks WHERE thread IN
            (SELECT thread FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1))",
        [profile],
    )?;
    tx.execute(
        "DELETE FROM messages WHERE archived = 1 AND (?1 IS NULL OR profile = ?1)",
        [profile],
    )?;
    tx.commit()?;
    Ok(threads)
}

pub(crate) fn add_subscription(
    conn: &mut Connection,
    new: &crate::NewSubscription,
    limit: usize,
    now_ms: i64,
) -> Result<i64, Error> {
    if !new.profile.starts_with('/') {
        return Err(Error::Invalid(format!(
            "the profile must be a profile's path, not {:?}",
            new.profile
        )));
    }
    if new.subject.trim().is_empty() {
        return Err(Error::Invalid("a subscription needs a subject".into()));
    }
    check_length("subject", &new.subject, SUBJECT_LIMIT)?;
    let tx = conn.transaction()?;
    let count: usize = tx.query_row("SELECT COUNT(*) FROM subscriptions", [], |row| row.get(0))?;
    if count >= limit {
        return Err(Error::Invalid(format!(
            "You have {limit} subscriptions, the most there can be: remove one first."
        )));
    }
    tx.execute(
        "INSERT INTO subscriptions (profile, subject, source, once, state, created_at, structured) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![new.profile, new.subject.trim(), new.source, new.once, new.state, now_ms, new.structured],
    )?;
    let id = tx.last_insert_rowid();
    tx.commit()?;
    Ok(id)
}

pub(crate) fn subscriptions(conn: &Connection) -> Result<Vec<crate::StoredSubscription>, Error> {
    let mut statement = conn.prepare(
        "SELECT id, profile, subject, source, once, state, thread, structured FROM subscriptions ORDER BY id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(crate::StoredSubscription {
            id: row.get(0)?,
            profile: row.get(1)?,
            subject: row.get(2)?,
            source: row.get(3)?,
            once: row.get(4)?,
            state: row.get(5)?,
            thread: row.get(6)?,
            structured: row.get(7)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn set_subscription_state(conn: &Connection, id: i64, state: &str) -> Result<(), Error> {
    conn.execute(
        "UPDATE subscriptions SET state = ?2 WHERE id = ?1",
        params![id, state],
    )?;
    Ok(())
}

pub(crate) fn remove_subscription(conn: &mut Connection, id: i64) -> Result<bool, Error> {
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM subscription_threads WHERE subscription = ?1",
        [id],
    )?;
    let removed = tx.execute("DELETE FROM subscriptions WHERE id = ?1", [id])? > 0;
    tx.commit()?;
    Ok(removed)
}

/// Posts a structured subscription's message for `key` into that key's conversation: a new one, under `title` (or
/// "<the subscription's subject>: <key>"), when the key has none or the user deleted it; else one more message, under
/// the conversation's subject. None when the subscription is gone.
pub(crate) fn post_keyed(
    conn: &mut Connection,
    id: i64,
    key: &str,
    title: Option<&str>,
    body: &str,
    now_ms: i64,
) -> Result<Option<i64>, Error> {
    let tx = conn.transaction()?;
    let found = tx
        .query_row(
            "SELECT profile, subject FROM subscriptions WHERE id = ?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((profile, own_subject)) = found else {
        return Ok(None);
    };
    // The key's conversation, while it has messages; its first message's id is its thread, and its subject the
    // conversation's.
    let continued = tx
        .query_row(
            "SELECT t.thread, m.subject FROM subscription_threads t JOIN messages m ON m.id = t.thread
             WHERE t.subscription = ?1 AND t.key = ?2",
            params![id, key],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let message = NewMessage {
        profile,
        thread: None,
        sender_kind: SenderKind::Subscription,
        sender: format!("Subscription #{id}"),
        kind: Some(MessageKind::Fyi),
        subject: title.map_or_else(|| keyed_subject(&own_subject, key), str::to_owned),
        body: body.to_owned(),
        recipient: None,
    };
    let (posted, started) = post_continuing(&tx, continued, message, now_ms)?;
    if started {
        tx.execute(
            "INSERT OR REPLACE INTO subscription_threads (subscription, key, thread) VALUES (?1, ?2, ?3)",
            params![id, key, posted],
        )?;
    }
    tx.commit()?;
    Ok(Some(posted))
}

/// Posts Devora's message for `key` in `profile` into the key's own conversation: a new one under `title` when the key
/// has none or the user deleted it, else one more message under the conversation's subject.
pub(crate) fn post_from_devora_keyed(
    conn: &mut Connection,
    profile: &str,
    key: &str,
    title: &str,
    body: &str,
    now_ms: i64,
) -> Result<i64, Error> {
    let tx = conn.transaction()?;
    let continued = tx
        .query_row(
            "SELECT t.thread, m.subject FROM devora_threads t JOIN messages m ON m.id = t.thread
             WHERE t.profile = ?1 AND t.key = ?2",
            params![profile, key],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let message = NewMessage {
        profile: profile.to_owned(),
        thread: None,
        sender_kind: SenderKind::Devora,
        sender: crate::DEVORA_SENDER.to_owned(),
        kind: Some(MessageKind::Fyi),
        subject: title.to_owned(),
        body: body.to_owned(),
        recipient: None,
    };
    let (posted, started) = post_continuing(&tx, continued, message, now_ms)?;
    if started {
        tx.execute(
            "INSERT OR REPLACE INTO devora_threads (profile, key, thread) VALUES (?1, ?2, ?3)",
            params![profile, key, posted],
        )?;
    }
    tx.commit()?;
    Ok(posted)
}

/// Posts `message` into the conversation `continued` names (its first message's id and its subject, which the message
/// takes), or, with none, as a new conversation under the message's own subject, cut to the limit; the body is cut to
/// its limit too. Returns the message's id, and whether it started a conversation.
fn post_continuing(
    tx: &Connection,
    continued: Option<(i64, String)>,
    mut message: NewMessage,
    now_ms: i64,
) -> Result<(i64, bool), Error> {
    let started = continued.is_none();
    match continued {
        Some((thread, subject)) => {
            message.thread = Some(thread);
            message.subject = subject;
        }
        None => message.subject = message.subject.chars().take(SUBJECT_LIMIT).collect(),
    }
    message.body = message.body.chars().take(BODY_LIMIT).collect();
    Ok((insert(tx, &message, now_ms)?, started))
}

/// A keyed conversation's subject without a title: "<the subscription's subject>: <key>", within the limit. The key
/// tells the conversations apart, so it is kept whole and the subscription's subject is cut, with "…", to make room;
/// a key too long to leave room for any of it is the subject alone.
fn keyed_subject(own: &str, key: &str) -> String {
    let room = SUBJECT_LIMIT.saturating_sub(key.chars().count() + ": ".len());
    if own.chars().count() <= room {
        format!("{own}: {key}")
    } else if room < 2 {
        key.to_owned()
    } else {
        format!("{}…: {key}", own.chars().take(room - 1).collect::<String>())
    }
}

/// Posts what the subscription `id` reported into its conversation, or a new one when it has none or the user deleted
/// it; None when the subscription is gone, as after its removal.
pub(crate) fn post_from_subscription(
    conn: &mut Connection,
    id: i64,
    body: &str,
    now_ms: i64,
) -> Result<Option<i64>, Error> {
    let tx = conn.transaction()?;
    let found = tx
        .query_row(
            "SELECT profile, subject, thread FROM subscriptions WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()?;
    let Some((profile, subject, thread)) = found else {
        return Ok(None);
    };
    let thread = match thread {
        Some(thread) => tx
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM messages WHERE thread = ?1)",
                [thread],
                |row| row.get::<_, bool>(0),
            )?
            .then_some(thread),
        None => None,
    };
    let message = NewMessage {
        profile,
        thread,
        sender_kind: SenderKind::Subscription,
        sender: format!("Subscription #{id}"),
        kind: Some(MessageKind::Fyi),
        subject,
        body: body.chars().take(BODY_LIMIT).collect(),
        recipient: None,
    };
    let posted = insert(&tx, &message, now_ms)?;
    if thread.is_none() {
        tx.execute(
            "UPDATE subscriptions SET thread = ?2 WHERE id = ?1",
            params![id, posted],
        )?;
    }
    tx.commit()?;
    Ok(Some(posted))
}

/// A reply's draft: an empty one is removed. Only a conversation with a reply bar has one, so not a subscription's.
pub(crate) fn set_draft(
    conn: &mut Connection,
    thread: i64,
    text: &str,
    now_ms: i64,
) -> Result<(), Error> {
    check_length("draft", text, DRAFT_LIMIT)?;
    let tx = conn.transaction()?;
    let first: Option<String> = tx
        .query_row(
            "SELECT sender_kind FROM messages WHERE thread = ?1 ORDER BY id LIMIT 1",
            [thread],
            |row| row.get(0),
        )
        .optional()?;
    match first.as_deref() {
        None => return Err(Error::NoThread(thread)),
        Some("subscription") => {
            return Err(Error::Invalid(format!(
                "conversation {thread} is a subscription's, which takes no reply"
            )))
        }
        Some(_) => {}
    }
    if text.is_empty() {
        tx.execute("DELETE FROM drafts WHERE thread = ?1", [thread])?;
    } else {
        tx.execute(
            "INSERT INTO drafts (thread, text, updated_at) VALUES (?1, ?2, ?3)
            ON CONFLICT (thread) DO UPDATE SET text = excluded.text, updated_at = excluded.updated_at",
            params![thread, text, now_ms],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Removes the draft if it is still `text`, and says whether it did.
pub(crate) fn clear_draft_if(conn: &Connection, thread: i64, text: &str) -> Result<bool, Error> {
    Ok(conn.execute(
        "DELETE FROM drafts WHERE thread = ?1 AND text = ?2",
        params![thread, text],
    )? > 0)
}

pub(crate) fn drafts(conn: &Connection) -> Result<Vec<(i64, String)>, Error> {
    let mut statement = conn.prepare("SELECT thread, text FROM drafts ORDER BY thread")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The new message: one with nothing in it is removed.
pub(crate) fn set_new_message(
    conn: &Connection,
    draft: &NewMessageDraft,
    now_ms: i64,
) -> Result<(), Error> {
    check_length("recipient", &draft.to, DRAFT_LIMIT)?;
    check_length("subject", &draft.subject, DRAFT_LIMIT)?;
    check_length("body", &draft.body, DRAFT_LIMIT)?;
    if draft.to.is_empty() && draft.subject.is_empty() && draft.body.is_empty() {
        conn.execute("DELETE FROM new_message", [])?;
    } else {
        conn.execute(
            "INSERT INTO new_message (id, recipient, subject, body, updated_at) VALUES (1, ?1, ?2, ?3, ?4)
            ON CONFLICT (id) DO UPDATE SET recipient = excluded.recipient, subject = excluded.subject,
                body = excluded.body, updated_at = excluded.updated_at",
            params![draft.to, draft.subject, draft.body, now_ms],
        )?;
    }
    Ok(())
}

pub(crate) fn new_message(conn: &Connection) -> Result<Option<NewMessageDraft>, Error> {
    Ok(conn
        .query_row(
            "SELECT recipient, subject, body FROM new_message WHERE id = 1",
            [],
            |row| {
                Ok(NewMessageDraft {
                    to: row.get(0)?,
                    subject: row.get(1)?,
                    body: row.get(2)?,
                })
            },
        )
        .optional()?)
}
