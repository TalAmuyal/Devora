//! An agent's reply in a comment thread (`reply_to_comment`), posted by Devora's run: only where one of the user's own
//! comments mentions the agent, starting with the agent's name, with the tool the artifact's sharing calls for.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{json, Value};

use crate::comments;
use crate::{run, Call, Cli, Outcome};

/// The longest each of a reply's runs may take.
const LIMIT: Duration = Duration::from_secs(180);

/// Reads the thread and the artifact's sharing, checks the user's mention of `agent`, then posts `text` as its reply,
/// and answers what the connector said, or why it was refused.
pub fn reply(
    cli: &Cli,
    agent: &str,
    slug: &str,
    thread: &str,
    text: &str,
    stop: &AtomicBool,
) -> Result<String, String> {
    let read = run(
        cli,
        vec![Call::read_thread(slug, thread), Call::get_artifact(slug)],
        LIMIT,
        stop,
    )
    .map_err(|error| error.to_string())?;
    let comments = comments::parse_thread(&answered(&read[0])?)?;
    if !comments::may_reply(&comments, agent) {
        return Err(format!(
            "You can't reply in this thread: only in one where the user's own comment mentions you as @{agent}."
        ));
    }
    let sharing: Value = crate::json_answer(&answered(&read[1])?)?;
    let mut input = json!({
        "slug": slug,
        "thread": thread,
        "text": format!("{}{text}", comments::reply_mark(agent)),
        // The user's own @mention of the agent is their request (ADR-016).
        "asked_in": "chat",
    });
    // `reply_comment` refuses an artifact other people can open; `reply_shared_comment` takes who can.
    let tool = match sharing["read"].as_str() {
        Some("owner") => "reply_comment",
        Some(shared) => {
            input["shared_live"] = Value::String(shared.to_owned());
            "reply_shared_comment"
        }
        None => return Err("the artifact's sharing is unknown".to_owned()),
    };
    let posted =
        run(cli, vec![Call { tool, input }], LIMIT, stop).map_err(|error| error.to_string())?;
    answered(&posted[0])
}

fn answered(outcome: &Outcome) -> Result<String, String> {
    match outcome {
        Outcome::Answered(text) => Ok(text.clone()),
        Outcome::Refused(text) => Err(text.clone()),
    }
}
