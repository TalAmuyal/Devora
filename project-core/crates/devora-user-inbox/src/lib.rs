//! The user's inbox: what agents and the user's subscriptions send the user, and the user's replies, across every
//! profile, in a database of its own (`user-inbox.db`, beside the app state's `state.db`, which stays the UI's layout).
//!
//! - **A message** belongs to a profile (its canonical path) and to a thread, the conversation it is part of, named by
//!   the id of the thread's first message. It has a sender (an agent, a subscription, or the user, whose replies are
//!   kept so a conversation shows both sides) and, unless it's the user's, a kind: a question, an FYI, or an agent's
//!   suggestion.
//! - **The user starts a conversation with an agent** of its profile: its first message is the user's and names the
//!   agent as its recipient. Only such a message has a recipient, so a conversation's agent is its first message's
//!   sender or recipient.
//! - **A conversation is what the user acts on:** the list shows one row per thread (its latest message), unread while
//!   any message in it is; reading, archiving and deleting act on the whole thread. Read and archived are two flags,
//!   so archiving keeps the read state. A new message in an archived thread brings it back to the inbox.
//! - **The user can bookmark a conversation** at one of its messages ("New" from there): that message and every later
//!   one are unread, the earlier ones read, and the bookmark keeps them so when the conversation is opened, until it is
//!   marked read. Only that it is bookmarked is stored: the read flags say where.
//! - **The user's reply marks its conversation read,** bookmark included, in the same write: whoever replies has dealt
//!   with what came before, and what comes after the reply is unread.
//! - **Deletion is permanent,** and messages are kept until the user deletes them, a removed profile's included.
//! - **What the user is writing is kept** across a relaunch: a reply's draft per conversation, which goes with it, and the
//!   new message, as typed. Their limits are only to bound a row; sending is what checks a message's.
//! - **Every change is announced** to the subscribers ([`UserInbox::subscribe`]) with the unread counts, whoever made
//!   it, so a UI re-reads what it shows rather than polling.
//!
//! Only the app's process writes to the database (agents' tools run in it, ADR-009).

mod db;

use devora_state::{feed, Feed, Subscription};
use rusqlite::Connection;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// The longest subject, sender name and body, in characters.
pub const SUBJECT_LIMIT: usize = 200;
pub const SENDER_LIMIT: usize = 100;
pub const BODY_LIMIT: usize = 4096;
/// The longest draft (a reply's, or the new message's subject or body), in characters: only to bound the row, since a
/// draft over the limits above is text being cut down, and the send is what refuses it.
pub const DRAFT_LIMIT: usize = 262_144;
/// The longest preview a list row carries, in characters.
pub const PREVIEW_CHARS: usize = 200;
/// The most rows one page of the list holds.
pub const PAGE_LIMIT: u32 = 200;
/// The sender name of Devora's own messages (`SenderKind::Devora`).
pub const DEVORA_SENDER: &str = "Devora";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SenderKind {
    Agent,
    Subscription,
    User,
    /// Devora itself, as in a bug report it asks the user to file: a conversation that is no agent's.
    Devora,
}

/// What a message asks of the user: an answer (`Question`), nothing (`Fyi`), or nothing, being what misled an agent
/// (`Suggestion`, an agent's only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKind {
    Question,
    Fyi,
    Suggestion,
}

/// A message to store: a new conversation's first (no `thread`), or one more in an existing thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewMessage {
    /// The canonical path of the profile it belongs to; a reply takes its thread's.
    pub profile: String,
    pub thread: Option<i64>,
    pub sender_kind: SenderKind,
    /// The agent's name or the subscription's subject; for the user's own replies, "You".
    pub sender: String,
    /// Required from an agent or a subscription (a subscription's is always an FYI), absent from the user.
    pub kind: Option<MessageKind>,
    pub subject: String,
    pub body: String,
    /// The agent a conversation the user starts is for, in `profile`: set on that first message only.
    pub recipient: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: i64,
    pub profile: String,
    pub thread: i64,
    pub sender_kind: SenderKind,
    pub sender: String,
    pub kind: Option<MessageKind>,
    pub subject: String,
    pub body: String,
    pub created_at_ms: i64,
    pub read: bool,
    pub archived: bool,
    /// The agent, when this is the first message of a conversation the user started.
    pub recipient: Option<String>,
}

impl Message {
    /// Whose conversation this is, when it is a thread's first message: the agent that started it, or the one the user
    /// started it with, in `profile`; a subscription's or Devora's is no agent's. The one rule for which agent a conversation is
    /// with, for what it may read and answer and for who a reply goes to.
    pub fn conversation_agent(&self) -> Option<&str> {
        match self.sender_kind {
            SenderKind::Agent => Some(&self.sender),
            SenderKind::User => self.recipient.as_deref(),
            SenderKind::Subscription | SenderKind::Devora => None,
        }
    }
}

/// Which conversations the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// Those not archived: the default.
    Inbox,
    All,
    Archived,
}

/// One row of the list: a conversation, as its latest message shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub thread: i64,
    pub profile: String,
    /// The thread's subject, its first message's.
    pub subject: String,
    /// The latest message's id: a page's cursor (`List::before`).
    pub latest: i64,
    pub sender_kind: SenderKind,
    pub sender: String,
    /// The kind of the latest message that has one: a user's reply has none, and leaves it as it was.
    pub kind: Option<MessageKind>,
    /// The start of the latest message's body, at most `PREVIEW_CHARS` characters.
    pub preview: String,
    pub latest_at_ms: i64,
    pub messages: u32,
    pub unread: bool,
    pub archived: bool,
    /// The agent, when the user started the conversation.
    pub recipient: Option<String>,
}

/// A page of the list, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct List {
    /// Only this profile's conversations, or every profile's.
    pub profile: Option<String>,
    pub filter: Filter,
    /// The rows older than this conversation's latest message (the previous page's last `latest`), or the newest.
    pub before: Option<i64>,
    /// At most this many, capped at `PAGE_LIMIT`.
    pub limit: u32,
}

/// A subscription of the user's to store. What it watches (`source`) and how its runs go (`state`) are its runner's JSON,
/// kept as given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSubscription {
    /// The canonical path of the profile its messages belong to.
    pub profile: String,
    pub subject: String,
    pub source: String,
    pub once: bool,
    pub state: String,
    /// Each line it reports is a keyed message (`devora-core`'s `user_subscriptions`), posted with `post_keyed`.
    pub structured: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSubscription {
    pub id: i64,
    pub profile: String,
    pub subject: String,
    pub source: String,
    pub once: bool,
    pub state: String,
    /// The conversation its messages go to, once the first has started it.
    pub thread: Option<i64>,
    pub structured: bool,
}

/// The unread conversations not archived: what the button, the tab and the profile filter count.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub unread: u32,
    /// Per profile, by path, for the profiles that have any.
    pub by_profile: Vec<ProfileCount>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileCount {
    pub profile: String,
    pub unread: u32,
}

/// The new message the user is writing to an agent, as typed: its To may name no agent, or one since deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewMessageDraft {
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// What a subscriber hears: on subscribing, then after every change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UserInboxEvent {
    Changed { counts: Counts },
}

#[derive(Debug)]
pub enum Error {
    /// The message or request breaks a rule; the text says which.
    Invalid(String),
    /// No such thread.
    NoThread(i64),
    Db(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Invalid(message) => f.write_str(message),
            Error::NoThread(thread) => write!(f, "no conversation {thread} in the user inbox"),
            Error::Db(message) => write!(f, "the user inbox's database: {message}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Error::Db(error.to_string())
    }
}

impl From<devora_sqlite::Error> for Error {
    fn from(error: devora_sqlite::Error) -> Self {
        Error::Db(error.to_string())
    }
}

pub struct UserInbox {
    inner: Mutex<Inner>,
}

struct Inner {
    conn: Connection,
    subscribers: Vec<Feed<UserInboxEvent>>,
}

impl UserInbox {
    /// Opens the inbox at `path`, creating it (and its directory) or bringing an older schema up to date.
    pub fn open(path: &Path) -> Result<Self, Error> {
        Ok(Self::with(db::open(path)?))
    }

    /// An inbox kept in memory, for a core without a state file (tests).
    pub fn in_memory() -> Result<Self, Error> {
        Ok(Self::with(db::in_memory()?))
    }

    fn with(conn: Connection) -> Self {
        Self {
            inner: Mutex::new(Inner {
                conn,
                subscribers: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A panic while holding it leaves the connection as SQLite left it: every write is a transaction.
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The events from now on, starting with the counts as they are.
    pub fn subscribe(&self) -> Result<Subscription<UserInboxEvent>, Error> {
        let mut inner = self.lock();
        let counts = db::counts(&inner.conn)?;
        let (feed, subscription) = feed();
        feed.push(&[UserInboxEvent::Changed { counts }]);
        inner.subscribers.push(feed);
        Ok(subscription)
    }

    /// Stores a message and returns its id.
    pub fn post(&self, message: NewMessage) -> Result<i64, Error> {
        self.change(|conn| db::post(conn, &message, now_ms()))
    }

    pub fn list(&self, list: &List) -> Result<Vec<Conversation>, Error> {
        db::list(&self.lock().conn, list)
    }

    /// A conversation's messages, oldest first.
    pub fn thread(&self, thread: i64) -> Result<Vec<Message>, Error> {
        db::thread(&self.lock().conn, thread)
    }

    pub fn counts(&self) -> Result<Counts, Error> {
        db::counts(&self.lock().conn)
    }

    pub fn mark_read(&self, thread: i64) -> Result<(), Error> {
        self.change(|conn| db::mark_read(conn, thread))
    }

    /// Bookmarks the conversation at `message`: it and every later message not the user's are unread, every earlier one
    /// read. Opening the conversation keeps it unread, until [`UserInbox::mark_read`]; a message from another
    /// conversation, or a mark with only the user's own messages from it on, is refused.
    pub fn mark_new_from(&self, thread: i64, message: i64) -> Result<(), Error> {
        self.change(|conn| db::mark_new_from(conn, thread, message))
    }

    /// Where the conversation's bookmark is: its first unread message not the user's; None without a bookmark.
    pub fn bookmark(&self, thread: i64) -> Result<Option<i64>, Error> {
        db::bookmark(&self.lock().conn, thread)
    }

    /// Marks the conversation unread again: its latest message from someone other than the user. A bookmark stays, since
    /// everything from it on is unread already.
    pub fn mark_unread(&self, thread: i64) -> Result<(), Error> {
        self.change(|conn| db::mark_unread(conn, thread))
    }

    pub fn set_archived(&self, thread: i64, archived: bool) -> Result<(), Error> {
        self.change(|conn| db::set_archived(conn, thread, archived))
    }

    /// Deletes the conversation, for good.
    pub fn delete(&self, thread: i64) -> Result<(), Error> {
        self.change(|conn| db::delete(conn, thread))
    }

    /// Deletes every archived conversation (of one profile, or of all), for good, and returns how many.
    pub fn delete_archived(&self, profile: Option<&str>) -> Result<u32, Error> {
        self.change(|conn| db::delete_archived(conn, profile))
    }

    /// Keeps the draft of a reply in the conversation, or removes it when empty. Drafts aren't announced: no list shows
    /// them.
    pub fn set_draft(&self, thread: i64, text: &str) -> Result<(), Error> {
        db::set_draft(&mut self.lock().conn, thread, text, now_ms())
    }

    /// Removes the conversation's draft if it is still `text` (the reply just sent), so a newer one stays; says whether
    /// it did.
    pub fn clear_draft_if(&self, thread: i64, text: &str) -> Result<bool, Error> {
        db::clear_draft_if(&self.lock().conn, thread, text)
    }

    /// Every conversation's draft, by thread.
    pub fn drafts(&self) -> Result<Vec<(i64, String)>, Error> {
        db::drafts(&self.lock().conn)
    }

    /// Keeps the new message being written, or removes it when it has nothing in it.
    pub fn set_new_message(&self, draft: &NewMessageDraft) -> Result<(), Error> {
        db::set_new_message(&self.lock().conn, draft, now_ms())
    }

    pub fn new_message(&self) -> Result<Option<NewMessageDraft>, Error> {
        db::new_message(&self.lock().conn)
    }

    /// Stores a subscription of the user's, unless there are `limit` already, and returns its id.
    pub fn add_subscription(&self, new: &NewSubscription, limit: usize) -> Result<i64, Error> {
        db::add_subscription(&mut self.lock().conn, new, limit, now_ms())
    }

    /// The user's subscriptions, oldest first.
    pub fn subscriptions(&self) -> Result<Vec<StoredSubscription>, Error> {
        db::subscriptions(&self.lock().conn)
    }

    pub fn set_subscription_state(&self, id: i64, state: &str) -> Result<(), Error> {
        db::set_subscription_state(&self.lock().conn, id, state)
    }

    /// Removes the subscription; false when there was none by that id. What it posted stays.
    pub fn remove_subscription(&self, id: i64) -> Result<bool, Error> {
        db::remove_subscription(&mut self.lock().conn, id)
    }

    /// Posts a structured subscription's message for `key` into the key's own conversation: a new one when the key has
    /// none or the user deleted it, under `title` or, without one, "<the subscription's subject>: <key>"; else one more
    /// message under the conversation's subject. Keys are compared exactly. None when the subscription is gone.
    pub fn post_keyed(
        &self,
        id: i64,
        key: &str,
        title: Option<&str>,
        body: &str,
    ) -> Result<Option<i64>, Error> {
        self.change(|conn| db::post_keyed(conn, id, key, title, body, now_ms()))
    }

    /// Posts Devora's message for `key` in `profile` (its canonical path) into the key's own conversation, from
    /// "Devora": a new one under `title` when the key has none or the user deleted it, else one more message under the
    /// conversation's subject. Keys are compared exactly. Returns the message's id.
    pub fn post_from_devora_keyed(
        &self,
        profile: &str,
        key: &str,
        title: &str,
        body: &str,
    ) -> Result<i64, Error> {
        self.change(|conn| db::post_from_devora_keyed(conn, profile, key, title, body, now_ms()))
    }

    /// Posts what the subscription `id` reported into its conversation (a new one when it has none, or the user deleted
    /// it), and returns the message's id; None when the subscription is gone, as after its removal.
    pub fn post_from_subscription(&self, id: i64, body: &str) -> Result<Option<i64>, Error> {
        self.change(|conn| db::post_from_subscription(conn, id, body, now_ms()))
    }

    /// Makes a change, then tells every subscriber, with the counts it left.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut Connection) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut inner = self.lock();
        let result = change(&mut inner.conn)?;
        let counts = db::counts(&inner.conn)?;
        let event = [UserInboxEvent::Changed { counts }];
        inner.subscribers.retain(|feed| feed.push(&event));
        Ok(result)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

#[cfg(test)]
mod tests;
