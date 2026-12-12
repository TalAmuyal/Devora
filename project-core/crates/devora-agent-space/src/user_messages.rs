//! An agent's messages to the user, through Devora's user inbox (`devora-core`'s, `devora-user-inbox`): the
//! `message_user` and `read_message` tools, what they check and what they answer.
//!
//! The inbox belongs to the core; the space reaches it through [`UserMessages`], which the host hands each launch in
//! `LaunchContext` (as it hands the keychain), so this crate stays independent of the core. The host scopes every call
//! to the agent asking: a conversation is the agent's when it started it, or the user started it with the agent, in
//! its own profile; any other is "not found".
//! The agent is known by its name, so one deleted and created again under the same name in the same profile has the
//! old one's conversations, which is acceptable since re-creating it is the user's own act.
//!
//! A message's body is Markdown, kept as written (the inbox shows it as plain text until it renders Markdown); its
//! subject is one line. The user's reply, or a conversation the user starts, reaches the agent as a notification
//! naming the conversation (`devora-core`'s `Agents::reply` and `Agents::start`), and the agent reads it with
//! `read_message`, since a message is longer than a notification's line.

use crate::notifications::one_line;
use devora_agent::session::tools::Tool;
use serde_json::{json, Value};
use std::path::Path;

/// The longest subject and body, in characters: the inbox's own limits.
pub const SUBJECT_LIMIT: usize = 200;
pub const BODY_LIMIT: usize = 4096;

/// Who asks: the agent, by its canonical profile and its name.
pub struct Agent<'a> {
    pub profile: &'a Path,
    pub name: &'a str,
}

/// What an agent's message asks of the user: an answer, nothing, or nothing, being what misled the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Question,
    Fyi,
    Suggestion,
}

/// What an agent sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outgoing {
    /// The conversation it follows up, or none for a new one.
    pub thread: Option<i64>,
    pub kind: Kind,
    pub subject: String,
    pub body: String,
}

/// One message of a conversation, as the agent reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// None for the user's own.
    pub kind: Option<Kind>,
    pub subject: String,
    pub body: String,
    pub at_ms: i64,
}

/// The user inbox, as an agent's launch reaches it.
pub trait UserMessages: Send + Sync {
    /// Stores an agent's message and returns its conversation's id.
    fn post(&self, agent: &Agent, message: Outgoing) -> Result<i64, String>;
    /// One of the agent's conversations, oldest first.
    fn read(&self, agent: &Agent, thread: i64) -> Result<Vec<Read>, String>;
    /// Stores an FYI from Devora itself, in `profile`, in a conversation that is no agent's, and returns its id.
    fn post_from_devora(&self, profile: &Path, subject: &str, body: &str) -> Result<i64, String>;
}

/// For a launch with no user inbox (one whose host has none): every call says so.
pub struct Unavailable;

impl UserMessages for Unavailable {
    fn post(&self, _: &Agent, _: Outgoing) -> Result<i64, String> {
        Err("Devora's user inbox isn't available to this launch.".into())
    }

    fn read(&self, _: &Agent, _: i64) -> Result<Vec<Read>, String> {
        Err("Devora's user inbox isn't available to this launch.".into())
    }

    fn post_from_devora(&self, _: &Path, _: &str, _: &str) -> Result<i64, String> {
        Err("Devora's user inbox isn't available to this launch.".into())
    }
}

pub(crate) fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "message_user".into(),
            description: format!(
                "Send your user a message, into their inbox in Devora, where they read and answer it whenever they \
                 can. Use it for a decision or a question only your user can answer, or for something they should \
                 know (a result, a blocker, work that's ready for them); not for progress they didn't ask for. \
                 `kind` is `question` when you wait for an answer, `suggestion` for what is misleading or can be \
                 improved, `fyi` otherwise. Use `suggestion` when something in your instructions, a CLAUDE.md, or the \
                 code misled you and your user should know: what misled you, the wording you suggest, and what it \
                 might break. A suggestion needs no answer. Keep `subject` short (one line, \
                 at most {SUBJECT_LIMIT} characters); `body` is Markdown, with links, at most {BODY_LIMIT} \
                 characters, and should stand on its own: your user may read it hours later, away from your chat. \
                 Without `thread` it starts a conversation; with the `thread` of one of yours (one you started, or \
                 one your user started with you) it adds your next message to it. It answers with the \
                 conversation's thread. When your user replies or writes to you, Devora tells you by a \
                 notification, and `read_message` reads it."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": ["question", "fyi", "suggestion"], "description": "`question` when you wait for an answer, `suggestion` for what is misleading or can be improved, `fyi` otherwise."},
                    "subject": {"type": "string", "description": "One short line: what it is about."},
                    "body": {"type": "string", "description": "The message, in Markdown."},
                    "thread": {"type": "integer", "description": "One of your conversations (yours or one your user started with you), to follow it up."},
                },
                "required": ["kind", "subject", "body"],
            }),
        },
        Tool {
            name: "read_message".into(),
            description: "Read one of your conversations with your user, oldest first: your messages and theirs, \
                          each with its time. A notification that your user replied or wrote to you names the \
                          `thread`."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {"thread": {"type": "integer", "description": "The conversation's thread."}},
                "required": ["thread"],
            }),
        },
    ]
}

/// A `message_user` call's arguments, checked.
pub(crate) fn outgoing(arguments: &Value) -> Result<Outgoing, String> {
    let kind = match arguments["kind"].as_str() {
        Some("question") => Kind::Question,
        Some("fyi") => Kind::Fyi,
        Some("suggestion") => Kind::Suggestion,
        _ => return Err("message_user needs a `kind`: `question`, `fyi` or `suggestion`.".into()),
    };
    let subject = one_line(
        arguments["subject"].as_str().unwrap_or_default(),
        usize::MAX,
    );
    if subject.is_empty() {
        return Err("message_user needs a `subject`, one short line.".into());
    }
    let length = subject.chars().count();
    if length > SUBJECT_LIMIT {
        return Err(format!(
            "The subject is {length} characters; keep it to {SUBJECT_LIMIT}."
        ));
    }
    let body = arguments["body"].as_str().unwrap_or_default();
    if body.trim().is_empty() {
        return Err("message_user needs a `body`.".into());
    }
    let length = body.chars().count();
    if length > BODY_LIMIT {
        return Err(format!(
            "The body is {length} characters; keep it to {BODY_LIMIT}."
        ));
    }
    let thread = match &arguments["thread"] {
        Value::Null => None,
        thread => Some(
            thread
                .as_i64()
                .ok_or("`thread` is a conversation's number, as message_user answered it.")?,
        ),
    };
    Ok(Outgoing {
        thread,
        kind,
        subject,
        body: body.to_owned(),
    })
}

pub(crate) fn sent(thread: i64, outgoing: &Outgoing) -> String {
    if outgoing.thread.is_some() {
        format!("Added to your conversation with your user (thread {thread}).")
    } else {
        format!(
            "Sent to your user's inbox as a new conversation (thread {thread}). Follow it up with `thread: {thread}`; \
             when your user replies, Devora tells you, and `read_message` reads it."
        )
    }
}

pub(crate) fn thread_of(arguments: &Value) -> Result<i64, String> {
    arguments["thread"]
        .as_i64()
        .ok_or_else(|| "read_message needs a `thread`, the conversation's number.".into())
}

/// A conversation as the agent reads it.
pub(crate) fn conversation(thread: i64, messages: &[Read]) -> String {
    let subject = messages.first().map_or("", |first| first.subject.as_str());
    let mut text = format!("Conversation {thread} with your user: “{subject}”.");
    for (index, message) in messages.iter().enumerate() {
        let at = devora_app::log::local_minute(message.at_ms)
            .unwrap_or_else(|| format!("{} ms", message.at_ms));
        let who = match message.kind {
            // The first message is the user's when they started the conversation.
            None if index == 0 => "Your user wrote",
            None => "Your user replied",
            Some(Kind::Question) => "You asked",
            Some(Kind::Suggestion) => "You suggested",
            Some(Kind::Fyi) => "You wrote",
        };
        text.push_str(&format!("\n\n{who}, {at}:\n{}", message.body));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_needs_a_kind_a_one_line_subject_and_a_body_within_their_limits() {
        let good = json!({"kind": "question", "subject": "Which\nfont?", "body": "**SF Mono**, or *smaller*?"});
        assert_eq!(
            outgoing(&good).unwrap(),
            Outgoing {
                thread: None,
                kind: Kind::Question,
                subject: "Which font?".into(),
                body: "**SF Mono**, or *smaller*?".into(),
            },
            "the subject is one line; the body is kept as written"
        );
        let with = |key: &str, value: Value| {
            let mut arguments = good.clone();
            arguments[key] = value;
            outgoing(&arguments)
        };
        assert!(with("kind", json!("decision"))
            .unwrap_err()
            .contains("`kind`"));
        assert!(with("subject", json!(" \n "))
            .unwrap_err()
            .contains("`subject`"));
        assert!(with("subject", json!("s".repeat(SUBJECT_LIMIT + 1)))
            .unwrap_err()
            .contains("200"));
        assert!(with("body", json!("")).unwrap_err().contains("`body`"));
        assert!(with("body", json!("b".repeat(BODY_LIMIT + 1)))
            .unwrap_err()
            .contains("4096"));
        assert!(with("body", json!("b".repeat(BODY_LIMIT))).is_ok());
        assert!(with("thread", json!("twelve"))
            .unwrap_err()
            .contains("`thread`"));
        assert_eq!(with("thread", json!(12)).unwrap().thread, Some(12));
        assert_eq!(
            with("kind", json!("suggestion")).unwrap().kind,
            Kind::Suggestion
        );
    }

    #[test]
    fn a_conversation_reads_as_both_sides_oldest_first() {
        let read = |kind, body: &str| Read {
            kind,
            subject: "Which font?".into(),
            body: body.into(),
            at_ms: 1_764_935_000_000,
        };

        let text = conversation(
            12,
            &[
                read(Some(Kind::Question), "SF Mono?"),
                read(None, "Yes."),
                read(Some(Kind::Fyi), "Done."),
                read(Some(Kind::Suggestion), "Say “SF Mono” in the guide."),
            ],
        );

        let at = devora_app::log::local_minute(1_764_935_000_000).unwrap();
        assert_eq!(
            text,
            format!(
                "Conversation 12 with your user: “Which font?”.\n\nYou asked, {at}:\nSF Mono?\n\nYour user replied, {at}:\nYes.\n\nYou wrote, {at}:\nDone.\n\nYou suggested, {at}:\nSay “SF Mono” in the guide."
            )
        );
    }
}
