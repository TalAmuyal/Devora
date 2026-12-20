//! The shared, thread-safe home of one [`State`], and the batched event subscriptions the UIs pull from (ADR-010).

use crate::feed::{feed, Feed, Subscription};
use crate::persist::Db;
use crate::{
    AgentInbox, AppState, Chat, ChatCommand, ChatEvent, ChatSpend, Command, Event, RunningAgents,
    SpendReport, State, StateError, Usage,
};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// One [`State`] shared between threads: commands are applied one at a time, and their events reach every open [`Subscription`] in the order they were applied.
#[derive(Default)]
pub struct Store {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    state: State,
    subscribers: Vec<Feed<Event>>,
    pause_subscribers: Vec<Feed<bool>>,
    /// Where every change is committed before it takes effect; `None` for an in-memory store.
    db: Option<Db>,
    chats: Vec<Chat>,
    running_agents: RunningAgents,
    inboxes: Vec<AgentInbox>,
    chat_subscribers: Vec<Feed<ChatEvent>>,
    /// An in-memory store's spend ledger (`crate::spend`), made at its first use; a persistent store keeps it in `db`.
    memory_ledger: Option<rusqlite::Connection>,
}

impl Store {
    /// An in-memory store, starting empty and forgotten when dropped.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the store persisted in the SQLite database at `path`, creating it (and its directory) if needed.
    ///
    /// The state is restored as the last committed command left it, except that a tab still creating a workspace becomes [`crate::SessionKind::CreationFailed`] with the reason "interrupted".
    /// Each app passes its own path, since apps never share a state database (ADR-008).
    /// The store holds the database until it is dropped: opening it while another store, in this process or another, holds it fails with [`StateError::InUse`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StateError> {
        let (db, state) = Db::open(path.as_ref())?;
        Ok(Self {
            inner: Mutex::new(Inner {
                state,
                subscribers: Vec::new(),
                db: Some(db),
                ..Inner::default()
            }),
        })
    }

    /// Applies a command and returns its events; open subscriptions receive the same events.
    ///
    /// A persistent store commits the change before the events go out.
    /// If that fails, the command takes no effect and returns [`StateError::Storage`].
    pub fn dispatch(&self, command: Command) -> Result<Vec<Event>, StateError> {
        let inner = &mut *lock(&self.inner);
        // Applied to a copy, which replaces the state only once committed, so memory never runs ahead of the disk.
        let mut next = inner.state.clone();
        let events = next.apply(command)?;
        if events.is_empty() {
            return Ok(events);
        }
        if let Some(db) = &mut inner.db {
            db.save(&next)?;
        }
        inner.state = next;
        if let Some(paused) = events.iter().find_map(|event| match event {
            Event::GlobalPauseChanged { paused } => Some(*paused),
            _ => None,
        }) {
            inner.pause_subscribers.retain(|feed| feed.push(&[paused]));
        }
        inner.subscribers.retain(|feed| feed.push(&events));
        Ok(events)
    }

    /// The live projection is held in memory. Token patches never rewrite app-state SQLite.
    pub fn dispatch_chat(&self, command: ChatCommand) -> Result<(), StateError> {
        let inner = &mut *lock(&self.inner);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);
        let events = crate::chat::apply(
            &mut inner.chats,
            &mut inner.running_agents,
            &mut inner.inboxes,
            command,
            now_ms,
        )?;
        inner.chat_subscribers.retain(|feed| feed.push(&events));
        Ok(())
    }

    pub fn chat_snapshot(&self) -> Vec<Chat> {
        lock(&self.inner).chats.clone()
    }

    /// Each chat's tab with whether a turn runs and whether a question waits, without copying transcripts.
    pub fn chat_activity(&self) -> Vec<(u64, bool, bool)> {
        lock(&self.inner)
            .chats
            .iter()
            .map(|chat| (chat.tab, chat.turn_running, !chat.questions.is_empty()))
            .collect()
    }

    pub fn running_agents(&self) -> RunningAgents {
        lock(&self.inner).running_agents.clone()
    }

    /// Snapshot and registration share the same lock as updates.
    pub fn subscribe_chats(&self) -> Subscription<ChatEvent> {
        let mut inner = lock(&self.inner);
        let (feed, subscription) = feed();
        feed.push(&[ChatEvent::Snapshot {
            chats: inner.chats.clone(),
            running: inner.running_agents.clone(),
            inboxes: inner.inboxes.clone(),
        }]);
        inner.chat_subscribers.push(feed);
        subscription
    }

    /// Commits opaque recovery bookkeeping before the caller claims a workspace on disk.
    /// This is not rendered app state and emits no events; in-memory stores do not restore.
    pub fn record_creation(&self, session_id: u64, descriptor: &str) -> Result<(), StateError> {
        if let Some(db) = &mut lock(&self.inner).db {
            db.record_creation(session_id, descriptor)?;
        }
        Ok(())
    }

    /// Recovery entries survive tab removal and restart until explicitly cleared.
    pub fn pending_creations(&self) -> Result<Vec<(u64, String)>, StateError> {
        match &lock(&self.inner).db {
            Some(db) => db.pending_creations(),
            None => Ok(Vec::new()),
        }
    }

    /// Clears an entry only after its owner has completed or recovered the creation.
    pub fn clear_creation(&self, session_id: u64) -> Result<(), StateError> {
        if let Some(db) = &mut lock(&self.inner).db {
            db.clear_creation(session_id)?;
        }
        Ok(())
    }

    /// Counts what a result says its session spent since the ledger last counted it (`crate::spend::record`).
    /// This is bookkeeping, not rendered app state, so it emits no events: the caller reads it back with [`Store::spend`].
    pub fn record_spend(&self, report: &SpendReport) -> Result<(), StateError> {
        let inner = &mut *lock(&self.inner);
        crate::spend::record(ledger(inner)?, report).map_err(spend_error)
    }

    /// What `agent` and every agent of `profile_path` spent on `day` (the user's local date, "2026-12-12") and in its month; None while the ledger has no count of the agent's sessions.
    pub fn spend(
        &self,
        profile_path: &str,
        agent: &str,
        day: &str,
    ) -> Result<Option<ChatSpend>, StateError> {
        let inner = &mut *lock(&self.inner);
        crate::spend::read(ledger(inner)?, profile_path, agent, day).map_err(spend_error)
    }

    /// Adds one use of `key`, of the kind `kind` ("palette"), on `day` (the user's local date, "2026-12-12"); bookkeeping like the spend ledger, so it emits no events.
    pub fn record_use(&self, kind: &str, key: &str, day: &str) -> Result<(), StateError> {
        let inner = &mut *lock(&self.inner);
        crate::usage::record(ledger(inner)?, kind, key, day).map_err(usage_error)
    }

    /// Every key of `kind` with a count, summed over the windows ending on `today` (`crate::usage::read`).
    pub fn usage(&self, kind: &str, today: &str) -> Result<Vec<Usage>, StateError> {
        let inner = &mut *lock(&self.inner);
        crate::usage::read(ledger(inner)?, kind, today).map_err(usage_error)
    }

    /// Forgets every use of `kind`.
    pub fn reset_usage(&self, kind: &str) -> Result<(), StateError> {
        let inner = &mut *lock(&self.inner);
        crate::usage::reset(ledger(inner)?, kind).map_err(usage_error)
    }

    pub fn snapshot(&self) -> AppState {
        lock(&self.inner).state.snapshot().clone()
    }

    #[cfg(test)]
    pub(crate) fn state(&self) -> State {
        lock(&self.inner).state.clone()
    }

    /// Integrations receive the current hold followed by committed changes.
    /// Each integration chooses its graceful work boundary.
    pub fn subscribe_global_pause(&self) -> Subscription<bool> {
        let mut inner = lock(&self.inner);
        let (feed, subscription) = feed();
        feed.push(&[inner.state.snapshot().global_paused]);
        inner.pause_subscribers.push(feed);
        subscription
    }

    pub fn global_paused(&self) -> bool {
        lock(&self.inner).state.snapshot().global_paused
    }

    /// Opens a subscription whose first event is an [`Event::Snapshot`] of the current state, followed by every event from later commands.
    ///
    /// Taking the snapshot and registering happen under one lock, so no event is missed or seen twice.
    pub fn subscribe(&self) -> Subscription<Event> {
        let mut inner = lock(&self.inner);
        let (feed, subscription) = feed();
        feed.push(&[Event::Snapshot {
            state: inner.state.snapshot().clone(),
        }]);
        inner.subscribers.push(feed);
        subscription
    }
}

/// A panic while a lock was held can't leave the state half-applied (a command is applied to a copy, and an unfinished transaction rolls back), nor a queue (an item is pushed or taken whole), so a poisoned lock is still safe to use.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ledger(inner: &mut Inner) -> Result<&mut rusqlite::Connection, StateError> {
    if let Some(db) = &mut inner.db {
        return Ok(db.ledger());
    }
    if inner.memory_ledger.is_none() {
        let conn = rusqlite::Connection::open_in_memory().map_err(spend_error)?;
        conn.execute_batch(crate::spend::SCHEMA)
            .map_err(spend_error)?;
        conn.execute_batch(crate::usage::SCHEMA)
            .map_err(usage_error)?;
        inner.memory_ledger = Some(conn);
    }
    Ok(inner.memory_ledger.as_mut().expect("made above"))
}

fn usage_error(error: rusqlite::Error) -> StateError {
    StateError::Storage {
        message: format!("couldn't update the usage counts: {error}"),
    }
}

fn spend_error(error: rusqlite::Error) -> StateError {
    StateError::Storage {
        message: format!("couldn't update the spend ledger: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionKind;
    use futures_lite::future::{block_on, poll_once};
    use std::pin::pin;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn recovery_journal_survives_restart_and_clears_only_explicitly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        let store = Store::open(&path).unwrap();
        let subscription = store.subscribe();
        subscription.try_next_batch(100);
        store.record_creation(42, "descriptor").unwrap();
        assert!(subscription.try_next_batch(100).is_empty());
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.pending_creations().unwrap(),
            [(42, "descriptor".into())]
        );
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.pending_creations().unwrap().len(), 1);
        store.clear_creation(42).unwrap();
        store.clear_creation(42).unwrap();
        drop(store);
        assert!(Store::open(&path)
            .unwrap()
            .pending_creations()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn an_in_memory_store_needs_no_recovery() {
        let store = Store::new();
        store.record_creation(42, "descriptor").unwrap();
        assert!(store.pending_creations().unwrap().is_empty());
        store.clear_creation(42).unwrap();
    }

    fn open_shell(store: &Store, title: &str) -> Vec<Event> {
        store
            .dispatch(Command::OpenSession {
                title: title.into(),
                kind: SessionKind::Shell,
                profile_path: None,
            })
            .unwrap()
    }

    #[test]
    fn a_subscription_starts_with_a_snapshot_then_receives_every_event_in_order() {
        let store = Store::new();
        open_shell(&store, "before");
        let subscription = store.subscribe();
        let opened = open_shell(&store, "after");

        let batch = subscription.try_next_batch(100);
        let mut expected = vec![Event::Snapshot {
            state: batch_snapshot(&batch),
        }];
        expected.extend(opened);
        assert_eq!(batch, expected);
        assert_eq!(
            batch_snapshot(&batch).window.tabs.len(),
            1,
            "the snapshot predates the second command"
        );
        assert_eq!(subscription.try_next_batch(100), vec![]);
    }

    fn batch_snapshot(batch: &[Event]) -> AppState {
        match &batch[0] {
            Event::Snapshot { state } => state.clone(),
            other => panic!("expected a snapshot first, got {other:?}"),
        }
    }

    #[test]
    fn batches_hold_at_most_max_events_and_at_least_one() {
        let store = Store::new();
        let subscription = store.subscribe();
        open_shell(&store, "a");
        open_shell(&store, "b");

        assert_eq!(
            subscription.try_next_batch(0).len(),
            1,
            "max 0 still takes one event"
        );
        assert_eq!(subscription.try_next_batch(2).len(), 2);
        assert_eq!(subscription.try_next_batch(100).len(), 2);
    }

    #[test]
    fn rejected_and_no_op_commands_reach_no_subscriber() {
        let store = Store::new();
        let subscription = store.subscribe();
        subscription.try_next_batch(100);
        assert!(store.dispatch(Command::ActivateTab { tab: 1 }).is_err());
        store.dispatch(Command::ActivateNext).unwrap();
        assert_eq!(subscription.try_next_batch(100), vec![]);
    }

    /// Awaits `next_batch` on another thread, and returns once that wait is known to be pending.
    fn await_next_batch_on_another_thread(
        subscription: &Arc<Subscription<Event>>,
    ) -> thread::JoinHandle<Vec<Event>> {
        let (pending_tx, pending_rx) = mpsc::channel();
        let subscription = subscription.clone();
        let waiter = thread::spawn(move || {
            block_on(async {
                let mut next = pin!(subscription.next_batch(100));
                assert!(poll_once(next.as_mut()).await.is_none());
                pending_tx.send(()).unwrap();
                next.await
            })
        });
        pending_rx.recv().unwrap();
        waiter
    }

    #[test]
    fn a_pending_next_batch_wakes_on_dispatch() {
        let store = Store::new();
        let subscription = Arc::new(store.subscribe());
        block_on(subscription.next_batch(100));

        let waiter = await_next_batch_on_another_thread(&subscription);
        let expected = open_shell(&store, "a");
        assert_eq!(waiter.join().unwrap(), expected);
    }

    #[test]
    fn close_wakes_a_pending_next_batch_with_an_empty_batch() {
        let store = Store::new();
        let subscription = Arc::new(store.subscribe());
        block_on(subscription.next_batch(100));

        let waiter = await_next_batch_on_another_thread(&subscription);
        subscription.close();
        assert_eq!(waiter.join().unwrap(), vec![]);
    }

    #[test]
    fn a_closed_subscription_receives_nothing_and_is_forgotten() {
        let store = Store::new();
        let kept = store.subscribe();
        let closed = store.subscribe();
        closed.close();
        drop(store.subscribe());
        open_shell(&store, "a");

        assert_eq!(closed.try_next_batch(100), vec![]);
        assert_eq!(kept.try_next_batch(100).len(), 3);
        assert_eq!(lock(&store.inner).subscribers.len(), 1);
    }

    #[test]
    fn dispatch_returns_the_events_and_snapshot_reflects_them() {
        let store = Store::new();
        let events = open_shell(&store, "a");
        assert_eq!(events.len(), 2);
        assert_eq!(store.snapshot().window.tabs[0].title, "a");
    }
}

#[cfg(test)]
mod chat_tests {
    use super::*;
    use crate::ChatUpdate;

    #[test]
    fn chat_restores_and_keeps_only_the_latest_window_for_snapshots_and_subscribers() {
        let store = Store::new();
        store
            .dispatch_chat(ChatCommand::Start {
                tab: 1,
                generation: 1,
            })
            .unwrap();
        let item = |sequence| crate::TranscriptItem {
            sequence,
            cli_session: "session".into(),
            parent_tool_use_id: None,
            state: crate::ItemState::Complete,
            content: crate::TranscriptContent::Assistant {
                text: sequence.to_string(),
                model: None,
            },
            created_at_ms: None,
        };
        store
            .dispatch_chat(ChatCommand::Update {
                tab: 1,
                generation: 1,
                update: ChatUpdate::Restore {
                    items: (1..=650).map(item).collect(),
                },
            })
            .unwrap();
        assert_eq!(store.chat_snapshot()[0].items[0].sequence, 451);
        for sequence in 651..=1000 {
            store
                .dispatch_chat(ChatCommand::Update {
                    tab: 1,
                    generation: 1,
                    update: ChatUpdate::Transcript {
                        change: crate::TranscriptChange::upsert(item(sequence)),
                    },
                })
                .unwrap();
        }
        let snapshot = store.chat_snapshot();
        assert_eq!(snapshot[0].items.len(), 200);
        assert_eq!(snapshot[0].items.first().unwrap().sequence, 801);
        assert_eq!(snapshot[0].items.last().unwrap().sequence, 1000);
        let events = store.subscribe_chats();
        assert_eq!(
            events.try_next_batch(1),
            vec![crate::ChatEvent::Snapshot {
                chats: snapshot,
                running: Default::default(),
                inboxes: vec![],
            }]
        );
    }

    #[test]
    fn live_frames_have_atomic_snapshots_reject_old_generations_and_never_write_sqlite() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.db");
        let store = Store::open(&path).unwrap();
        let database = std::fs::read(&path).unwrap();
        let wal_path = root.path().join("state.db-wal");
        let wal = std::fs::read(&wal_path).unwrap_or_default();
        store
            .dispatch_chat(ChatCommand::Start {
                tab: 1,
                generation: 10,
            })
            .unwrap();
        let events = store.subscribe_chats();
        let item = crate::TranscriptItem {
            sequence: 1,
            cli_session: "session".into(),
            parent_tool_use_id: None,
            state: crate::ItemState::Streaming,
            content: crate::TranscriptContent::Assistant {
                text: String::new(),
                model: None,
            },
            created_at_ms: None,
        };
        store
            .dispatch_chat(ChatCommand::Update {
                tab: 1,
                generation: 10,
                update: ChatUpdate::Transcript {
                    change: crate::TranscriptChange::upsert(item),
                },
            })
            .unwrap();
        for _ in 0..100 {
            store
                .dispatch_chat(ChatCommand::Update {
                    tab: 1,
                    generation: 10,
                    update: ChatUpdate::Transcript {
                        change: crate::TranscriptChange::AppendText {
                            sequence: 1,
                            text: "x".into(),
                        },
                    },
                })
                .unwrap();
        }
        let batch = events.try_next_batch(200);
        assert!(
            matches!(&batch[0], ChatEvent::Snapshot { chats, .. } if chats.len() == 1 && chats[0].items.is_empty())
        );
        assert_eq!(batch.len(), 102);
        assert_eq!(store.chat_snapshot()[0].items.len(), 1);
        assert!(
            matches!(&store.chat_snapshot()[0].items[0].content, crate::TranscriptContent::Assistant { text, .. } if text.len() == 100)
        );
        assert_eq!(std::fs::read(&path).unwrap(), database);
        assert_eq!(std::fs::read(&wal_path).unwrap_or_default(), wal);
        store
            .dispatch_chat(ChatCommand::Update {
                tab: 1,
                generation: 10,
                update: ChatUpdate::Generation { generation: 11 },
            })
            .unwrap();
        assert!(store
            .dispatch_chat(ChatCommand::Update {
                tab: 1,
                generation: 10,
                update: ChatUpdate::Transcript {
                    change: crate::TranscriptChange::AppendText {
                        sequence: 1,
                        text: "stale".into()
                    }
                }
            })
            .is_err());
        assert_eq!(store.chat_snapshot()[0].items.len(), 1);
        assert!(
            matches!(&store.chat_snapshot()[0].items[0].content, crate::TranscriptContent::Assistant { text, .. } if text.len() == 100)
        );
        events.close();
        store.dispatch_chat(ChatCommand::Close { tab: 1 }).unwrap();
        assert!(store.chat_snapshot().is_empty());
        drop(store);
        assert!(Store::open(&path).unwrap().chat_snapshot().is_empty());
    }
}

#[cfg(test)]
mod global_pause_tests {
    use super::*;
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    #[test]
    fn integration_finishes_its_unit_then_subscribes_until_the_hold_is_released() {
        let store = Arc::new(Store::new());
        let changes = store.subscribe_global_pause();
        assert_eq!(changes.try_next_batch(1), vec![false]);
        let (started, start) = mpsc::channel();
        let (finish, finished) = mpsc::channel();
        let (boundary, held) = mpsc::channel();
        let (next, resumed) = mpsc::channel();
        let worker_store = store.clone();
        let worker = std::thread::spawn(move || {
            started.send(()).unwrap();
            finished.recv().unwrap();
            boundary.send(()).unwrap();
            while worker_store.global_paused() {
                futures_lite::future::block_on(changes.next_batch(32));
            }
            next.send(()).unwrap();
        });
        start.recv_timeout(Duration::from_secs(2)).unwrap();
        store
            .dispatch(Command::SetGlobalPaused { paused: true })
            .unwrap();
        finish.send(()).unwrap();
        held.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(resumed.try_recv().is_err());
        store
            .dispatch(Command::SetGlobalPaused { paused: false })
            .unwrap();
        resumed.recv_timeout(Duration::from_secs(2)).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn existing_databases_default_to_running_and_hold_survives_reopen() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("state.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE meta (id INTEGER PRIMARY KEY, next_id INTEGER NOT NULL, active_tab INTEGER, active_profile TEXT); INSERT INTO meta(id,next_id) VALUES(0,0); CREATE TABLE tabs(id INTEGER PRIMARY KEY,position INTEGER,title TEXT,kind TEXT,kind_data TEXT,profile_path TEXT); CREATE TABLE panes(id INTEGER PRIMARY KEY,tab_id INTEGER,kind TEXT); PRAGMA user_version=1;").unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert!(!store.global_paused());
        assert_eq!(
            store
                .dispatch(Command::SetGlobalPaused { paused: true })
                .unwrap(),
            vec![Event::GlobalPauseChanged { paused: true }]
        );
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert!(reopened.snapshot().global_paused);
        assert_eq!(
            reopened.subscribe_global_pause().try_next_batch(1),
            vec![true]
        );
    }

    // The widget and the Workspace Hub read one fact from one place, which a relaunch starts without.
    #[test]
    fn an_agents_inbox_summary_is_published_when_it_changes_and_kept_for_the_next_snapshot() {
        let store = Store::new();
        let events = store.subscribe_chats();
        let inbox = |queued| crate::AgentInbox {
            profile_path: "/profile".into(),
            name: "vitus".into(),
            summary: crate::InboxSummary {
                subscriptions: 2,
                queued,
                attention: 0,
            },
        };
        for queued in [1, 1, 2] {
            store
                .dispatch_chat(ChatCommand::Inbox {
                    inbox: inbox(queued),
                })
                .unwrap();
        }
        assert_eq!(
            events.try_next_batch(10)[1..],
            [
                ChatEvent::Inbox { inbox: inbox(1) },
                ChatEvent::Inbox { inbox: inbox(2) }
            ]
        );
        assert!(matches!(
            &store.subscribe_chats().try_next_batch(1)[0],
            ChatEvent::Snapshot { inboxes, .. } if *inboxes == [inbox(2)]
        ));
    }
}
