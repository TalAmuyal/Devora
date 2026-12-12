//! The agents' side of the user inbox (`devora_user_inbox`): what an agent's `message_user` and `read_message` reach
//! (`AgentMessages`, which scopes them to the agent's own conversations), and what the user writes to an agent: a
//! reply, which goes into the conversation and tells its agent (`Agents::reply`), or a new conversation with it
//! (`Agents::start`). Which agent a conversation is with is one rule, its first message's
//! (`Message::conversation_agent`): the agent that started it, or the one the user started it with.

use super::{Agents, Notification};
use devora_agent_space::user_messages::{Agent, Kind, Outgoing, Read, UserMessages};
use devora_user_inbox::{MessageKind, NewMessage, SenderKind, UserInbox};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The notification's subject, which a batch groups the user's replies under.
const REPLIES: &str = "Your user's inbox";
/// The subject of a conversation the user starts without one.
pub const NO_SUBJECT: &str = "[no subject]";

/// The user inbox as an agent's launch reaches it, or the reason it couldn't be opened, which every call answers.
pub struct AgentMessages {
    inbox: Result<Arc<UserInbox>, String>,
}

impl AgentMessages {
    pub fn new(inbox: Result<Arc<UserInbox>, String>) -> Self {
        Self { inbox }
    }

    fn inbox(&self) -> Result<&UserInbox, String> {
        self.inbox.as_deref().map_err(Clone::clone)
    }

    /// The conversation, when it is the agent's in its own profile (it started it, or the user started it with it);
    /// any other is "not found", so an agent learns nothing of another's.
    fn owned(&self, agent: &Agent, thread: i64) -> Result<Vec<devora_user_inbox::Message>, String> {
        let not_found = || format!("You have no conversation {thread} with your user.");
        let messages = self.inbox()?.thread(thread).map_err(|_| not_found())?;
        let first = &messages[0];
        if first.conversation_agent() != Some(agent.name)
            || first.profile != agent.profile.to_string_lossy()
        {
            return Err(not_found());
        }
        Ok(messages)
    }
}

impl UserMessages for AgentMessages {
    fn post(&self, agent: &Agent, message: Outgoing) -> Result<i64, String> {
        if let Some(thread) = message.thread {
            self.owned(agent, thread)?;
        }
        let id = self
            .inbox()?
            .post(NewMessage {
                profile: agent.profile.to_string_lossy().into_owned(),
                thread: message.thread,
                sender_kind: SenderKind::Agent,
                sender: agent.name.to_owned(),
                kind: Some(match message.kind {
                    Kind::Question => MessageKind::Question,
                    Kind::Fyi => MessageKind::Fyi,
                    Kind::Suggestion => MessageKind::Suggestion,
                }),
                subject: message.subject,
                body: message.body,
                recipient: None,
            })
            .map_err(|error| error.to_string())?;
        Ok(message.thread.unwrap_or(id))
    }

    fn read(&self, agent: &Agent, thread: i64) -> Result<Vec<Read>, String> {
        Ok(self
            .owned(agent, thread)?
            .into_iter()
            .map(|message| Read {
                kind: match (message.sender_kind, message.kind) {
                    (SenderKind::User, _) | (_, None) => None,
                    (_, Some(MessageKind::Question)) => Some(Kind::Question),
                    (_, Some(MessageKind::Fyi)) => Some(Kind::Fyi),
                    (_, Some(MessageKind::Suggestion)) => Some(Kind::Suggestion),
                },
                subject: message.subject,
                body: message.body,
                at_ms: message.created_at_ms,
            })
            .collect())
    }

    fn post_from_devora(&self, profile: &Path, subject: &str, body: &str) -> Result<i64, String> {
        self.inbox()?
            .post(NewMessage {
                profile: profile.to_string_lossy().into_owned(),
                thread: None,
                sender_kind: SenderKind::Devora,
                sender: devora_user_inbox::DEVORA_SENDER.into(),
                kind: Some(MessageKind::Fyi),
                subject: subject.into(),
                body: body.into(),
                recipient: None,
            })
            .map_err(|error| error.to_string())
    }
}

/// A conversation the user started: its thread, and, when the message is stored but its agent couldn't be told of it,
/// why, for the user to see in it.
#[derive(Debug, PartialEq, Eq)]
pub struct Started {
    pub thread: i64,
    pub not_told: Option<String>,
}

fn exists(profile: &Path, name: &str) -> bool {
    devora_agent_space::agent_spaces(profile).is_ok_and(|spaces| spaces.join(name).is_dir())
}

impl Agents {
    /// The user's reply in an agent's conversation: stored in it, then its agent is told by a notification, whether it
    /// runs, is paused or its tab is closed. Returns the reply's id. An agent that no longer exists gets no reply, and
    /// nothing is stored.
    pub async fn reply(&self, inbox: &UserInbox, thread: i64, body: String) -> Result<i64, String> {
        let messages = inbox.thread(thread).map_err(|error| error.to_string())?;
        let first = &messages[0];
        let Some(name) = first.conversation_agent().map(str::to_owned) else {
            return Err("Only an agent's conversation can be answered.".into());
        };
        let (profile, subject) = (PathBuf::from(&first.profile), first.subject.clone());
        if !exists(&profile, &name) {
            return Err(format!(
                "{name} no longer exists, so it can't get your reply."
            ));
        }
        let id = inbox
            .post(NewMessage {
                profile: first.profile.clone(),
                thread: Some(thread),
                sender_kind: SenderKind::User,
                sender: "You".into(),
                kind: None,
                subject: String::new(),
                body,
                recipient: None,
            })
            .map_err(|error| error.to_string())?;
        let line = format!(
            "The user replied to “{subject}” (thread #{thread}). Read it with read_message."
        );
        let told = match Notification::new(REPLIES, &line, None) {
            Ok(event) => self.notify(&profile, &name, event).await,
            Err(error) => Err(error),
        };
        told.map_err(|error| {
            format!("Your reply is in the conversation, but {name} couldn't be told of it: {error}")
        })?;
        Ok(id)
    }

    /// A new conversation the user starts with the agent `name` of `profile` (a profile's path), its subject optional:
    /// stored, with the agent as its recipient, then the agent is told, as for a reply. Refused, with nothing stored, when there is no
    /// such agent; a message stored whose agent couldn't be told is still started, and says why (`Started::not_told`).
    pub async fn start(
        &self,
        inbox: &UserInbox,
        profile: &Path,
        name: &str,
        subject: String,
        body: String,
    ) -> Result<Started, String> {
        let profile = profile
            .canonicalize()
            .unwrap_or_else(|_| profile.to_owned());
        // The name comes as the user typed it: one that isn't an agent's (`..`, a path) never reaches the disk.
        if devora_agent_space::validate_name(name).is_err() || !exists(&profile, name) {
            return Err(format!("There's no agent named {name} in this profile."));
        }
        // One line, as an agent's subject is (`message_user`): it heads the list's row and the agent's notification.
        // One the user left empty is "[no subject]", what the list's row and the agent read.
        let subject = match devora_agent_space::one_line(&subject, usize::MAX) {
            subject if subject.is_empty() => NO_SUBJECT.to_owned(),
            subject => subject,
        };
        let thread = inbox
            .post(NewMessage {
                profile: profile.to_string_lossy().into_owned(),
                thread: None,
                sender_kind: SenderKind::User,
                sender: "You".into(),
                kind: None,
                subject: subject.clone(),
                body,
                recipient: Some(name.to_owned()),
            })
            .map_err(|error| error.to_string())?;
        let line = format!(
            "The user wrote to you: “{subject}” (thread #{thread}). Read it with read_message, and answer with message_user on thread {thread}."
        );
        let told = match Notification::new(REPLIES, &line, None) {
            Ok(event) => self.notify(&profile, name, event).await,
            Err(error) => Err(error),
        };
        Ok(Started {
            thread,
            not_told: told.err().map(|error| {
                format!("Your message is in the conversation, but {name} couldn't be told of it: {error}")
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An agent's suggestion is stored as one, and the agent reads it back as its own, with the user's reply after it.
    #[test]
    fn an_agent_reads_its_suggestion_and_the_users_reply() {
        let inbox = Arc::new(UserInbox::in_memory().unwrap());
        let messages = AgentMessages::new(Ok(inbox.clone()));
        let agent = Agent {
            profile: Path::new("/profiles/work"),
            name: "Ada",
        };
        let thread = messages
            .post(
                &agent,
                Outgoing {
                    thread: None,
                    kind: Kind::Suggestion,
                    subject: "The stash rule".into(),
                    body: "Say when a tagged stash is fine.".into(),
                },
            )
            .unwrap();
        assert_eq!(
            inbox.thread(thread).unwrap()[0].kind,
            Some(MessageKind::Suggestion)
        );
        inbox
            .post(NewMessage {
                profile: "/profiles/work".into(),
                thread: Some(thread),
                sender_kind: SenderKind::User,
                sender: "You".into(),
                kind: None,
                subject: "The stash rule".into(),
                body: "Agreed.".into(),
                recipient: None,
            })
            .unwrap();

        let read = messages.read(&agent, thread).unwrap();

        assert_eq!(
            read.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [Some(Kind::Suggestion), None]
        );
    }
}
