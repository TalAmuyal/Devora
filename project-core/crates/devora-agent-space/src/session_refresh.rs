//! `refresh_session`: the agent ends its session at a good stopping point, and Devora starts a new one, on its current
//! instructions, from the handoff the agent wrote (ADR-012).
//!
//! - **The call:** refused while the agent's background tasks or subagents run (it names them: they would end with the
//!   session), or while the agent is stopping, and for a handoff that is empty or over [`HANDOFF_LIMIT`]. Otherwise the
//!   handoff is stored (`space.refresh_handoff`) and the call answered; the session ends once the running turn does,
//!   as a pause ends it, with no compaction after it, and the registry launches the agent again.
//!   A subagent's call never reaches it: the session's hook refuses a subagent's call of any of Devora's tools
//!   (`devora_agent::session::tools`).
//! - **The cut:** the launch that finds a stored handoff starts a new conversation (`Space::start_refreshed_session`),
//!   as clearing one does: the old transcript stays, under a row that says so ([`SESSION_RESTARTED`]), and the new
//!   session runs on the stored instructions, which ends a pending change (`crate::refresh`). The cut is made once
//!   (`space.refresh_cut`): a launch after a crash sends the handoff again into the session it started.
//! - **The first turn:** the handoff, with what Devora knows mechanically (the agent's subscriptions, which cover the
//!   pull requests it watches, and the user's last few messages word for word, each with its time and cut at
//!   [`USER_MESSAGE_LIMIT`]), as a system row showing the handoff. The memory core comes from its hook, as at any
//!   start. Its row keeps the whole prompt, for the user to see what the new session started from. It is the new
//!   session's first turn: no restart notice goes before it (nothing ran in the background, by
//!   the refusal, and a new conversation owes none). A crash before its result leaves the handoff stored, so the next
//!   launch sends it again.
//! - **Meanwhile:** a prompt the user sends while the session ends is refused, saying the agent is starting a new
//!   session ([`STARTING`]); the chat keeps the draft.

use crate::Space;
use devora_agent::protocol::BackgroundTask;
use devora_agent::session::tools::Tool;
use devora_agent::transcript::{SystemKind, TranscriptContent, TranscriptItem};
use serde_json::{json, Value};

/// The handoff's largest size, in bytes.
pub const HANDOFF_LIMIT: usize = 8 * 1024;

/// How many of the user's last messages the new session gets, word for word.
const USER_MESSAGES: usize = 3;
/// The longest of the user's messages the new session gets whole, in bytes; a longer one is cut there.
pub const USER_MESSAGE_LIMIT: usize = 2 * 1024;

/// Why a prompt sent while the session ends for a new one is refused.
pub(crate) const STARTING: &str =
    "This agent is starting a new session. Send your message again in a moment.";

/// The details of the transcript's cut where the session was refreshed (a `SessionRestarted` row, which the chat shows
/// as a divider).
pub const SESSION_RESTARTED: &str =
    "The agent started a new session from its handoff. It no longer has what's above.";

pub(crate) fn tool() -> Tool {
    Tool {
        name: "refresh_session".into(),
        description: format!(
            "End this session and start a new one, on your current instructions, from a handoff you write. Use it at a \
             good stopping point: between items, when your context is well used, or when Devora tells you your \
             instructions changed. Don't use it mid-item, or while you wait for a reply that needs what you have in \
             context. Before you call it, take a short sweep, as before a compaction: do the loose ends that are \
             quick, and write down where it belongs what you learned that isn't yet. `handoff` (at most {} KB) is all \
             the new session gets from this one, besides your memory core and what Devora adds (your subscriptions, \
             and your user's last few messages): what you're working on, its state, what you wait for, and the next \
             step. Devora refuses while your background tasks or subagents run, since they would end with the \
             session: finish or stop them first.",
            HANDOFF_LIMIT / 1024
        ),
        input_schema: json!({
            "type": "object",
            "properties": {"handoff": {"type": "string", "description": "What the new session needs to carry on."}},
            "required": ["handoff"],
        }),
    }
}

/// The handoff of a call, or why it's refused.
pub(crate) fn asked(
    arguments: &Value,
    background: &[BackgroundTask],
    stopping: bool,
) -> Result<String, String> {
    if stopping {
        return Err("Your session is already ending: Devora is pausing you.".into());
    }
    if !background.is_empty() {
        let running: Vec<String> = background
            .iter()
            .map(|task| format!("{} ({})", task.description, task.task_type))
            .collect();
        return Err(format!(
            "These still run, and would end with your session: {}. Finish or stop them, then call refresh_session again.",
            running.join(", ")
        ));
    }
    let handoff = arguments["handoff"].as_str().unwrap_or_default().trim();
    if handoff.is_empty() {
        return Err(
            "refresh_session needs a `handoff`: what your new session needs to carry on.".into(),
        );
    }
    if handoff.len() > HANDOFF_LIMIT {
        return Err(format!(
            "Your handoff is {} bytes, over the {HANDOFF_LIMIT} a handoff may have: shorten it, and point at files for the rest.",
            handoff.len()
        ));
    }
    Ok(handoff.to_owned())
}

/// What the agent is told when its user asks it to refresh its session (`SpaceHandle::ask_session_refresh`): queued as
/// any notification, so it arrives once the agent is idle, and the agent still picks the stopping point.
pub const USER_ASKS_SUBJECT: &str = "Your user";
pub const USER_ASKS_LINE: &str =
    "Your user asks you to refresh your session: use refresh_session soon, at a good stopping point.";

pub(crate) fn users_ask() -> Result<crate::notifications::Notification, String> {
    crate::notifications::Notification::new(USER_ASKS_SUBJECT, USER_ASKS_LINE, None)
}

/// What the call answers once the handoff is stored.
pub(crate) const ANSWERED: &str =
    "Devora ends this session once this turn ends, and starts your next one from your handoff. Finish your reply briefly, and don't start anything new.";

/// The row of the new session's first turn.
pub(crate) fn row(handoff: &str) -> String {
    format!(
        "Started the new session from the agent's handoff ({:.1} KB)",
        handoff.len() as f64 / 1024.0
    )
}

/// The row's detail: the turn, and its whole prompt, which the chat shows when the row is opened.
pub(crate) fn detail(id: &str, prompt: &str) -> Value {
    json!({"turn": id, "prompt": prompt})
}

impl Space {
    /// At a launch: when the agent asked for a new session, starts it (the module's cut) and returns the first turn's
    /// handoff and prompt; the handoff stays stored until that turn is sent.
    pub(crate) fn start_refreshed_session(&mut self) -> Result<Option<(String, String)>, String> {
        let Some(handoff) = self.db.refresh_handoff()? else {
            return Ok(None);
        };
        if !self.db.refresh_cut()? {
            if self.resume.has_conversation {
                self.start_new_conversation(SystemKind::SessionRestarted, SESSION_RESTARTED)?;
            }
            self.db.set_refresh_cut()?;
            // An ask still waiting would have the new session refresh again.
            self.db.withdraw_queued(USER_ASKS_SUBJECT, USER_ASKS_LINE)?;
        }
        let prompt = prompt(
            &handoff,
            &crate::subscriptions::listed(&self.db.subscriptions()?),
            &users_last(&self.history()?),
        );
        Ok(Some((handoff, prompt)))
    }
}

/// One of the user's prompts: its text, and when it was sent (Unix milliseconds), when that's known.
struct UsersMessage {
    text: String,
    sent_at: Option<u64>,
}

/// The user's last few prompts, oldest first, from the history (the ended session's, since the new one has none yet).
fn users_last(history: &[TranscriptItem]) -> Vec<UsersMessage> {
    let mut users: Vec<UsersMessage> = history
        .iter()
        .rev()
        .filter_map(|item| match &item.content {
            TranscriptContent::User { text, .. } => Some(UsersMessage {
                text: text.clone(),
                sent_at: item.created_at_ms,
            }),
            _ => None,
        })
        .take(USER_MESSAGES)
        .collect();
    users.reverse();
    users
}

/// `text` cut to at most `limit` bytes, at a character's boundary, and whether it was cut.
fn cut(text: &str, limit: usize) -> (&str, bool) {
    if text.len() <= limit {
        return (text, false);
    }
    let end = (0..=limit)
        .rev()
        .find(|&end| text.is_char_boundary(end))
        .unwrap_or(0);
    (&text[..end], true)
}

fn prompt(handoff: &str, subscriptions: &str, users: &[UsersMessage]) -> String {
    let mut prompt = format!(
        "Devora: you ended your last session with refresh_session; this is your new one, on your current \
         instructions. Your handoff:\n\n{handoff}\n\nWhat Devora knows besides:\n\n{subscriptions}"
    );
    if !users.is_empty() {
        prompt.push_str("\n\nYour user's last messages to you, word for word, oldest first:");
        for message in users {
            let (text, was_cut) = cut(&message.text, USER_MESSAGE_LIMIT);
            prompt.push_str("\n\n");
            if let Some(at) = message.sent_at {
                prompt.push_str(&format!("Sent {}:\n", crate::subscriptions::rfc3339(at)));
            }
            prompt.push_str(
                &text
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            if was_cut {
                prompt.push_str(&format!(
                    "\n[Cut here: the message is longer than {} KB. Ask your user for the rest if you need it.]",
                    USER_MESSAGE_LIMIT / 1024
                ));
            }
        }
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(description: &str, task_type: &str) -> BackgroundTask {
        serde_json::from_value(
            json!({"task_id": "t1", "task_type": task_type, "description": description}),
        )
        .unwrap()
    }

    #[test]
    fn a_call_is_refused_while_work_would_end_with_the_session_or_without_a_usable_handoff() {
        let handoff = json!({"handoff": "  PR 612 waits for CI.  "});
        assert_eq!(asked(&handoff, &[], false).unwrap(), "PR 612 waits for CI.");

        let refused = asked(
            &handoff,
            &[
                task("npm test", "local_bash"),
                task("Review", "local_agent"),
            ],
            false,
        )
        .unwrap_err();
        assert!(
            refused.contains("npm test (local_bash), Review (local_agent)"),
            "{refused}"
        );
        assert!(asked(&handoff, &[], true).is_err(), "already stopping");
        assert!(asked(&json!({"handoff": " "}), &[], false).is_err());
        assert!(asked(&json!({}), &[], false).is_err());
        let long = json!({"handoff": "x".repeat(HANDOFF_LIMIT + 1)});
        assert!(asked(&long, &[], false).unwrap_err().contains("8193 bytes"));
        assert!(asked(&json!({"handoff": "x".repeat(HANDOFF_LIMIT)}), &[], false).is_ok());
    }

    fn message(text: &str, sent_at: Option<u64>) -> UsersMessage {
        UsersMessage {
            text: text.into(),
            sent_at,
        }
    }

    #[test]
    fn the_first_turn_quotes_the_users_last_messages_word_for_word_with_their_time() {
        let prompt = prompt(
            "Next: the inventory.",
            "You have no subscriptions.",
            &[
                message("one", Some(1_796_897_143_000)),
                message("two\nlines", None),
            ],
        );
        assert!(prompt.contains("Your handoff:\n\nNext: the inventory.\n\nWhat Devora knows besides:\n\nYou have no subscriptions."));
        assert!(
            prompt
                .ends_with("oldest first:\n\nSent 2026-12-10T10:05:43Z:\n> one\n\n> two\n> lines"),
            "{prompt}"
        );
    }

    #[test]
    fn a_long_message_of_the_users_is_cut_at_a_characters_boundary_and_says_so() {
        // "é" is two bytes, so a cut at the limit falls inside one.
        let long = format!("a{}", "é".repeat(USER_MESSAGE_LIMIT));
        let prompt = prompt(
            "Next.",
            "You have no subscriptions.",
            &[message(&long, None)],
        );
        let quoted = prompt.split("> ").nth(1).unwrap();
        let kept = quoted.split('\n').next().unwrap();
        assert_eq!(kept.len(), USER_MESSAGE_LIMIT - 1);
        assert!(kept.chars().skip(1).all(|c| c == 'é'));
        assert!(
            prompt.ends_with("[Cut here: the message is longer than 2 KB. Ask your user for the rest if you need it.]"),
            "{prompt}"
        );
        assert_eq!(cut("short", USER_MESSAGE_LIMIT), ("short", false));
    }
}
