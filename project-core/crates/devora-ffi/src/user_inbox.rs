//! The user's inbox (`devora_core::user_inbox`): what agents and subscriptions sent the user, read and acted on as
//! conversations, and the events that say when it changed. Its types carry a `UserInbox` prefix in Swift, since the
//! agents' own inbox (`inbox.rs`) and other records already use the plain names.
use crate::{CoreError, DevoraCore};
use devora_core::state::Subscription;
use devora_core::user_inbox::{
    self, Conversation, Counts, Filter, List, Message, MessageKind, NewMessageDraft, ProfileCount,
    SenderKind, UserInbox, UserInboxEvent,
};
use std::path::Path;
use std::sync::Arc;

#[uniffi::remote(Enum)]
#[uniffi(name = "UserInboxSenderKind")]
pub enum SenderKind {
    Agent,
    Subscription,
    User,
    Devora,
}

#[uniffi::remote(Enum)]
#[uniffi(name = "UserInboxMessageKind")]
pub enum MessageKind {
    Question,
    Fyi,
    Suggestion,
}

#[uniffi::remote(Enum)]
#[uniffi(name = "UserInboxFilter")]
pub enum Filter {
    Inbox,
    All,
    Archived,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxPage")]
pub struct List {
    pub profile: Option<String>,
    pub filter: Filter,
    pub before: Option<i64>,
    pub limit: u32,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxConversation")]
pub struct Conversation {
    pub thread: i64,
    pub profile: String,
    pub subject: String,
    pub latest: i64,
    pub sender_kind: SenderKind,
    pub sender: String,
    pub kind: Option<MessageKind>,
    pub preview: String,
    pub latest_at_ms: i64,
    pub messages: u32,
    pub unread: bool,
    pub archived: bool,
    pub recipient: Option<String>,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxMessage")]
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
    pub recipient: Option<String>,
}

/// A conversation the user started: its thread, and why its agent wasn't told of it, when the message is stored but
/// the notification failed (the conversation exists, so the UI opens it and shows this).
#[derive(uniffi::Record)]
pub struct UserInboxStarted {
    pub thread: i64,
    pub not_told: Option<String>,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxNewMessageDraft")]
pub struct NewMessageDraft {
    pub to: String,
    pub subject: String,
    pub body: String,
}

/// A reply's draft in a conversation.
#[derive(uniffi::Record)]
pub struct UserInboxDraft {
    pub thread: i64,
    pub text: String,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxProfileCount")]
pub struct ProfileCount {
    pub profile: String,
    pub unread: u32,
}

#[uniffi::remote(Record)]
#[uniffi(name = "UserInboxCounts")]
pub struct Counts {
    pub unread: u32,
    pub by_profile: Vec<ProfileCount>,
}

#[uniffi::remote(Enum)]
pub enum UserInboxEvent {
    Changed { counts: Counts },
}

subscription! {
    /// The user inbox's events: the counts at once, then after every change, whoever made it.
    UserInboxSubscription(Subscription<UserInboxEvent>) -> UserInboxEvent;
    next_batch:
        /// The events that came since the last batch, waiting for one; an empty batch once closed.
        ;
    close:
        /// Stops the events; a pending `next_batch` returns an empty batch.
        ;
}

/// The inbox, or why there's none this run.
pub(crate) type Opened = Result<Arc<UserInbox>, String>;

/// The inbox beside the app state's file (`user-inbox.db` in its directory), or in memory with a state in memory
/// (tests). One that can't be opened is reported and stays unavailable for the run: every call answers with why, so an
/// agent's message is refused rather than kept in memory and lost at quit while the agent believes it delivered. The
/// app still starts, and the file is left as it was, for a later build or a person to read.
pub(crate) fn open(state_path: Option<&str>, log: &crate::log::AppLog) -> Opened {
    let Some(state_path) = state_path else {
        return UserInbox::in_memory()
            .map(Arc::new)
            .map_err(|error| error.to_string());
    };
    let path = Path::new(state_path).with_file_name("user-inbox.db");
    UserInbox::open(&path).map(Arc::new).map_err(|error| {
        let reason = format!(
            "the user inbox at {} couldn't be opened: {error}",
            path.display()
        );
        log.report(&format!(
            "{reason}. Until Devora restarts with it readable, agents can't message you."
        ));
        reason
    })
}

fn failed(error: user_inbox::Error) -> CoreError {
    CoreError::from(error.to_string())
}

impl DevoraCore {
    /// The inbox, or the reason it couldn't be opened, as every call's answer.
    pub(crate) fn user_inbox(&self) -> Result<&UserInbox, CoreError> {
        self.user_inbox
            .as_deref()
            .map_err(|reason| CoreError::from(reason.clone()))
    }

    /// What an agent's launch reaches the inbox through (`message_user`, `read_message`).
    pub(crate) fn agent_messages(&self) -> Arc<dyn devora_core::agents::UserMessages> {
        Arc::new(devora_core::agents::AgentMessages::new(
            self.user_inbox.clone(),
        ))
    }
}

#[uniffi::export]
impl DevoraCore {
    /// The user inbox's events (`UserInboxEvent`), from its counts now on.
    pub fn subscribe_user_inbox(&self) -> Result<Arc<UserInboxSubscription>, CoreError> {
        Ok(Arc::new(UserInboxSubscription {
            inner: self.user_inbox()?.subscribe().map_err(failed)?,
        }))
    }

    /// The user's reply in an agent's conversation: stored, then the agent is told, however it stands. Refused when
    /// the agent no longer exists. Returns the reply's id.
    pub async fn user_inbox_reply(&self, thread: i64, body: String) -> Result<i64, CoreError> {
        Ok(self.agents.reply(self.user_inbox()?, thread, body).await?)
    }

    /// A new conversation the user starts with the agent `agent` of the profile at `profile_path`, its subject optional
    /// ("[no subject]" when empty): stored, then the agent is told, however it stands. Refused, with nothing stored,
    /// when there's no such agent.
    pub async fn user_inbox_start(
        &self,
        profile_path: String,
        agent: String,
        subject: String,
        body: String,
    ) -> Result<UserInboxStarted, CoreError> {
        let started = self
            .agents
            .start(
                self.user_inbox()?,
                Path::new(&profile_path),
                &agent,
                subject,
                body,
            )
            .await?;
        Ok(UserInboxStarted {
            thread: started.thread,
            not_told: started.not_told,
        })
    }

    /// One page of the user inbox's conversations, newest first.
    pub fn user_inbox_list(&self, page: List) -> Result<Vec<Conversation>, CoreError> {
        self.user_inbox()?.list(&page).map_err(failed)
    }

    /// A conversation's messages, oldest first.
    pub fn user_inbox_thread(&self, thread: i64) -> Result<Vec<Message>, CoreError> {
        self.user_inbox()?.thread(thread).map_err(failed)
    }

    pub fn user_inbox_counts(&self) -> Result<Counts, CoreError> {
        self.user_inbox()?.counts().map_err(failed)
    }

    pub fn user_inbox_mark_read(&self, thread: i64) -> Result<(), CoreError> {
        self.user_inbox()?.mark_read(thread).map_err(failed)
    }

    pub fn user_inbox_mark_unread(&self, thread: i64) -> Result<(), CoreError> {
        self.user_inbox()?.mark_unread(thread).map_err(failed)
    }

    /// Bookmarks a conversation at one of its messages: it and what follows are unread until it is marked read.
    pub fn user_inbox_mark_new_from(&self, thread: i64, message: i64) -> Result<(), CoreError> {
        self.user_inbox()?
            .mark_new_from(thread, message)
            .map_err(failed)
    }

    /// The message a conversation is bookmarked at, if it is.
    pub fn user_inbox_bookmark(&self, thread: i64) -> Result<Option<i64>, CoreError> {
        self.user_inbox()?.bookmark(thread).map_err(failed)
    }

    pub fn user_inbox_set_archived(&self, thread: i64, archived: bool) -> Result<(), CoreError> {
        self.user_inbox()?
            .set_archived(thread, archived)
            .map_err(failed)
    }

    /// Deletes a conversation, for good.
    pub fn user_inbox_delete(&self, thread: i64) -> Result<(), CoreError> {
        self.user_inbox()?.delete(thread).map_err(failed)
    }

    /// Keeps the draft of a reply in the conversation, or removes it when `text` is empty; a draft may be longer than a
    /// message, since sending is what checks that.
    pub fn user_inbox_set_draft(&self, thread: i64, text: String) -> Result<(), CoreError> {
        self.user_inbox()?.set_draft(thread, &text).map_err(failed)
    }

    /// Removes the conversation's draft if it is still `text`, the reply just sent, so a newer one stays.
    pub fn user_inbox_clear_draft_if(&self, thread: i64, text: String) -> Result<bool, CoreError> {
        self.user_inbox()?
            .clear_draft_if(thread, &text)
            .map_err(failed)
    }

    pub fn user_inbox_drafts(&self) -> Result<Vec<UserInboxDraft>, CoreError> {
        Ok(self
            .user_inbox()?
            .drafts()
            .map_err(failed)?
            .into_iter()
            .map(|(thread, text)| UserInboxDraft { thread, text })
            .collect())
    }

    /// Keeps the new message being written, as typed, or removes it when it has nothing in it.
    pub fn user_inbox_set_new_message(&self, draft: NewMessageDraft) -> Result<(), CoreError> {
        self.user_inbox()?.set_new_message(&draft).map_err(failed)
    }

    pub fn user_inbox_new_message(&self) -> Result<Option<NewMessageDraft>, CoreError> {
        self.user_inbox()?.new_message().map_err(failed)
    }

    /// Deletes every archived conversation (of `profile`, or of every profile), for good, and returns how many.
    pub fn user_inbox_delete_archived(&self, profile: Option<String>) -> Result<u32, CoreError> {
        self.user_inbox()?
            .delete_archived(profile.as_deref())
            .map_err(failed)
    }
}

#[cfg(test)]
mod tests;
