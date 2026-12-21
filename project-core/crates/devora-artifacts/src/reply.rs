//! An agent's reply in a comment thread (`reply_to_comment`), posted by Devora's run: a plain reply in a thread the
//! user sent to Claude, and otherwise, with `asked_in: "chat"`, in a thread the user started where the user's rule
//! opens it to the agent (`comments::may_reply`) or the agent says the user asked it in chat; starting with the
//! agent's name, with the tool the artifact's sharing calls for.
//!
//! A posted reply can't be edited or deleted, so it is never posted twice: the run asks for it once and allows it once,
//! a run that ended without saying whether it was posted is settled by reading the thread again, and a reply the
//! thread already holds (a post that landed after that read) isn't posted again.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{json, Value};

use crate::comments;
use crate::{run, Call, Cli, ConnectorError, Outcome};

/// The longest each of a reply's runs may take.
const LIMIT: Duration = Duration::from_secs(180);
/// The longest reply the connector takes, the agent's name included, in bytes.
pub const TEXT_LIMIT: usize = 4096;

/// How a reply went.
#[derive(Debug, PartialEq, Eq)]
pub enum Replied {
    /// Posted: what the connector said, or that the thread shows it.
    Posted(String),
    /// Not posted, and why: it may be tried again.
    NotPosted(String),
    /// It can't be told whether it was posted: it must not be tried again before the thread is read.
    Unknown(String),
}

/// Reads the thread and the artifact's sharing, checks that `agent` (one of the profile's `agents`) may reply there,
/// or that it says the user asked it in chat (`asked_in_chat`), then posts `text` as its reply.
#[allow(clippy::too_many_arguments)]
pub fn reply(
    cli: &Cli,
    agent: &str,
    agents: &[String],
    slug: &str,
    thread: &str,
    text: &str,
    asked_in_chat: bool,
    stop: &AtomicBool,
) -> Replied {
    let text = comments::marked_reply(agent, text);
    if text.len() > TEXT_LIMIT {
        return Replied::NotPosted(format!(
            "The reply is {} bytes with your name; the most is {TEXT_LIMIT}.",
            text.len()
        ));
    }
    let read = match run(
        cli,
        vec![
            Call::read_thread(slug, thread),
            Call::get_artifact(slug),
            Call::read_threads(slug),
        ],
        LIMIT,
        stop,
    ) {
        Ok(read) => read,
        Err(error) => return Replied::NotPosted(error.to_string()),
    };
    let comments = match answered(&read[0]).and_then(|answer| comments::parse_thread(&answer)) {
        Ok(comments) => comments,
        Err(error) => return Replied::NotPosted(error),
    };
    // A listing that can't be read leaves the thread as not sent: the stricter rule.
    let sent = answered(&read[2])
        .and_then(|answer| comments::parse_threads(&answer))
        .is_ok_and(|threads| {
            threads
                .iter()
                .any(|listed| listed.id == thread && listed.sent_by_user)
        });
    let started_by_user = comments.first().is_some_and(|first| first.by_user);
    if !sent && !started_by_user {
        return Replied::NotPosted(
            "You can't reply in this thread: the user didn't start it, or send it to Claude."
                .to_owned(),
        );
    }
    if !sent && !asked_in_chat && !comments::may_reply(&comments, agent, agents) {
        return Replied::NotPosted(format!(
            "You can't reply in this thread unless the user asked you to in chat: it is open to you only when the \
             user started it, one of the user's own comments in it mentions an agent, and you are mentioned as \
             @{agent} by the user or in an agent's reply."
        ));
    }
    if posted(&comments, &text) {
        return Replied::Posted(
            "The thread already holds this reply; it wasn't posted again.".to_owned(),
        );
    }
    let sharing = match answered(&read[1]).and_then(|answer| crate::json_answer(&answer)) {
        Ok(sharing) => sharing,
        Err(error) => return Replied::NotPosted(error),
    };
    let mut input = json!({"slug": slug, "thread": thread, "text": text});
    if !sent {
        // The user's rule, or the user's own chat message, is the request (ADR-016).
        input["asked_in"] = Value::String("chat".to_owned());
    }
    // `reply_comment` refuses an artifact other people can open; `reply_shared_comment` takes who can.
    let tool = match sharing["read"].as_str() {
        Some("owner") => "reply_comment",
        Some(shared) => {
            input["shared_live"] = Value::String(shared.to_owned());
            "reply_shared_comment"
        }
        None => return Replied::NotPosted("the artifact's sharing is unknown".to_owned()),
    };
    match run(cli, vec![Call { tool, input }], LIMIT, stop) {
        Ok(posted) => match &posted[0] {
            Outcome::Answered(answer) => Replied::Posted(answer.clone()),
            Outcome::Refused(refusal) => Replied::NotPosted(refusal.clone()),
        },
        // These end before the call can be made: the CLI didn't start, or it has no tool to make it with.
        Err(
            error @ (ConnectorError::Start(_)
            | ConnectorError::NotConnected
            | ConnectorError::ToolsMissing(_)),
        ) => Replied::NotPosted(error.to_string()),
        Err(error) => settled(cli, slug, thread, &text, &error, stop),
    }
}

/// A post whose run ended without its result: posted if the thread now has a reply from Claude with its text.
fn settled(
    cli: &Cli,
    slug: &str,
    thread: &str,
    text: &str,
    error: &ConnectorError,
    stop: &AtomicBool,
) -> Replied {
    let unknown = || {
        Replied::Unknown(format!(
            "It isn't known whether the reply was posted ({error}). Don't post it again before reading the thread \
             (`debi artifact read {slug} --thread {thread}`)."
        ))
    };
    let Ok(read) = run(cli, vec![Call::read_thread(slug, thread)], LIMIT, stop) else {
        return unknown();
    };
    match answered(&read[0]).and_then(|answer| comments::parse_thread(&answer)) {
        Ok(comments) if posted(&comments, text) => {
            Replied::Posted(format!(
                "The thread shows the reply, though its run ended early ({error})."
            ))
        }
        Ok(_) => Replied::NotPosted(format!(
            "The run ended early ({error}), and the thread doesn't show the reply yet. Read the thread again \
             (`debi artifact read {slug} --thread {thread}`) before trying again: a post in flight may still land."
        )),
        Err(_) => unknown(),
    }
}

/// Whether the thread holds `text` as a reply from Claude, any Claude's: a reply counted as posted that wasn't is only
/// a reply not sent, while one missed would be posted twice.
fn posted(comments: &[comments::Comment], text: &str) -> bool {
    comments
        .iter()
        .any(|comment| comment.claude_reply && comment.text.trim() == text)
}

fn answered(outcome: &Outcome) -> Result<String, String> {
    match outcome {
        Outcome::Answered(text) => Ok(text.clone()),
        Outcome::Refused(text) => Err(text.clone()),
    }
}
