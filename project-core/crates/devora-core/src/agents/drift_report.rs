//! The bug report Devora sends the user when an agent's Claude Code sends a message of a kind Devora knows that doesn't
//! decode (`devora_agent::session::Drift`): a title and a body to copy into a new issue, and the message as it came,
//! for the user alone. Sent once per app run for each problem (`Drift::key`), kept in memory only, so a restart may send
//! one again.

use devora_agent::session::Drift;
use serde_json::Value;

pub const SUBJECT: &str = "Claude Code sent a message Devora couldn't read: please report it";
const NEW_ISSUE: &str = "https://github.com/TalAmuyal/Devora/issues/new";
/// The most characters of the body's copy of the message and of the copy as it came, so that the whole report stays
/// within an inbox message's limit (`devora_user_inbox::BODY_LIMIT`) however large the message; the copy as it came
/// takes less when the rest leaves less room.
const SHAPE_LIMIT: usize = 1200;
const MESSAGE_LIMIT: usize = 1500;
/// The most characters of the subtype and the class of error, which the report repeats, for the same reason.
const NAME_LIMIT: usize = 120;
/// The keys whose text values name the message's shape rather than carry its content, kept in the body's copy where
/// the protocol has them (`shape`).
const SHAPE_KEYS: [&str; 3] = ["type", "subtype", "role"];

/// The report's body, in Markdown.
pub fn body(drift: &Drift, devora_version: &str, cli_version: Option<&str>) -> String {
    let class = short(&drift.error_class());
    let kind = &drift.kind;
    let subtype = drift.subtype.as_deref().map(short);
    let what = match (&subtype, drift.error.is_none()) {
        (Some(subtype), true) => {
            format!("a `{kind}` message of a subtype it doesn't know (`{subtype}`)")
        }
        (Some(subtype), false) => {
            format!("a `{kind}` message (subtype `{subtype}`) that didn't fit what Devora expects ({class})")
        }
        (None, _) => format!("a `{kind}` message that didn't fit what Devora expects ({class})"),
    };
    let title = match &subtype {
        Some(subtype) => {
            format!("Claude Code protocol drift: {kind} message, subtype {subtype} ({class})")
        }
        None => format!("Claude Code protocol drift: {kind} message ({class})"),
    };
    let report = format!(
        "Devora couldn't decode a message from Claude Code.\n\n\
         - Devora: {devora_version}\n\
         - Claude Code: {}\n\
         - Kind: {kind}\n\
         - Subtype: {}\n\
         - Decoder error: {class}\n\n\
         The message, with its text values replaced by their length:\n{}",
        cli_version.unwrap_or("unknown"),
        subtype.as_deref().unwrap_or("none"),
        cut(&pretty(&shape(&drift.message, true)), SHAPE_LIMIT),
    );
    let head = format!(
        "Devora couldn't read a message from Claude Code: {what}. Please file a bug report at <{NEW_ISSUE}> with the \
         title and body below. Look the body over before you post it: it's meant to hold nothing private.\n\n\
         **Title**\n\n{}\n\n**Body**\n\n{}\n\n\
         **The message as it came** (it may hold a session ID, paths or conversation text: don't post it publicly)\n\n",
        fenced(&title),
        fenced(&report),
    );
    // The copy as it came takes what room is left, so the report always fits; the margin is for its fences and its
    // "… N more characters" line.
    let room = devora_user_inbox::BODY_LIMIT.saturating_sub(head.chars().count() + 60);
    let message = cut(&pretty(&drift.message), MESSAGE_LIMIT.min(room));
    head + &fenced(&message)
}

/// The message with every text value replaced by its length, except those that name its shape: the `SHAPE_KEYS` of a
/// `protocol` object, which are the message, its `message` and the items of their `content`. Anywhere else (a tool's
/// input, a tool result) such a key is data like any other.
fn shape(value: &Value, protocol: bool) -> Value {
    match value {
        Value::String(text) => Value::String(format!("<{} chars>", text.chars().count())),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| shape(item, protocol)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    let key = key.as_str();
                    let shaped = match value {
                        Value::String(_) if protocol && SHAPE_KEYS.contains(&key) => value.clone(),
                        _ => shape(value, protocol && matches!(key, "message" | "content")),
                    };
                    (key.to_owned(), shaped)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// A name the report repeats, cut to `NAME_LIMIT` characters.
fn short(name: &str) -> String {
    match name.char_indices().nth(NAME_LIMIT) {
        Some((at, _)) => format!("{}…", &name[..at]),
        None => name.to_owned(),
    }
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

/// `text`'s first `limit` characters, and how many more there were, so that a cut copy can't pass for a whole one.
fn cut(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_owned();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}\n… {} more characters", total - limit)
}

/// `text` as a code block, fenced longer than any run of backticks in it, so that none closes it early.
fn fenced(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat((longest + 1).max(3));
    format!("{fence}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn drift(subtype: Option<&str>, error: Option<&str>, message: Value) -> Drift {
        Drift {
            kind: message["type"].as_str().unwrap().into(),
            subtype: subtype.map(str::to_owned),
            error: error.map(str::to_owned),
            message,
        }
    }

    #[test]
    fn the_body_keeps_the_shape_and_only_the_full_copy_has_the_text() {
        let message = json!({
            "type": "user",
            "message": {"role": "user", "content": [
                {"type": "text", "text": "my secret plan"},
                {"type": "tool_use", "input": {"type": "my secret type", "role": "admin"}},
            ]},
            "session_id": "e384f9bd",
            "n": 3,
        });
        let error = "invalid type: string \"my secret plan\", expected u64 at line 1 column 9";
        let report = body(&drift(None, Some(error), message), "1.2.3", Some("2.1.330"));
        let (public, private) = report.split_once("**The message as it came**").unwrap();
        assert!(
            public.contains(&format!("<{NEW_ISSUE}>")),
            "it says where to file it, as a link"
        );
        assert!(public.contains(
            "```\nClaude Code protocol drift: user message (invalid type: string, expected u64)\n```"
        ));
        for shown in [
            "- Devora: 1.2.3",
            "- Claude Code: 2.1.330",
            "- Subtype: none",
            "\"text\": \"<14 chars>\"",
            "\"session_id\": \"<8 chars>\"",
            "\"role\": \"user\"",
            "\"type\": \"text\"",
            "\"n\": 3",
        ] {
            assert!(public.contains(shown), "{shown} in {public}");
        }
        assert!(
            public.contains("\"type\": \"<14 chars>\""),
            "a tool's input is data: {public}"
        );
        assert!(
            !public.contains("secret") && !public.contains("e384f9bd") && !public.contains("admin"),
            "{public}"
        );
        assert!(private.contains("\"text\": \"my secret plan\""));
    }

    #[test]
    fn a_large_message_is_cut_visibly_and_the_report_fits_in_the_inbox() {
        let message =
            json!({"type": "system", "subtype": "huge", "items": vec!["x".repeat(50); 400]});
        let report = body(&drift(Some("huge"), None, message), "1.2.3", None);
        assert!(
            report.chars().count() <= devora_user_inbox::BODY_LIMIT,
            "{}",
            report.chars().count()
        );
        assert_eq!(
            report.matches(" more characters\n```").count(),
            2,
            "{report}"
        );
        assert!(report.contains("of a subtype it doesn't know (`huge`)"));
        assert!(report.contains("- Claude Code: unknown"));
    }

    #[test]
    fn a_long_subtype_and_error_still_fit_in_the_inbox() {
        let subtype = "s".repeat(5000);
        let message =
            json!({"type": "system", "subtype": subtype, "items": vec!["x".repeat(50); 400]});
        let unknown = format!(
            "unknown variant `v`, expected one of {}",
            "`a`, ".repeat(2000)
        );
        let missing = format!("missing field `{}`", "f".repeat(3000));
        for error in [unknown, missing] {
            let report = body(
                &drift(Some(&subtype), Some(&error), message.clone()),
                "1.2.3",
                Some("2.1.330"),
            );
            assert!(
                report.chars().count() <= devora_user_inbox::BODY_LIMIT,
                "{}",
                report.chars().count()
            );
        }
    }

    #[test]
    fn backticks_in_the_message_dont_close_its_block() {
        let message = json!({"type": "assistant", "text": "```rust\nfn main() {}\n```"});
        let report = body(
            &drift(None, Some("missing field `message`"), message),
            "1",
            None,
        );
        assert!(report.contains("````\n{"), "{report}");
    }

    #[test]
    fn drifts_are_one_problem_by_kind_subtype_and_class_of_error() {
        let message = json!({"type": "system", "subtype": "init"});
        let missing = |at: &str| {
            drift(
                Some("init"),
                Some(&format!("missing field `session_id`{at}")),
                message.clone(),
            )
        };
        assert_eq!(missing("").key(), missing(" at line 1 column 40").key());
        let other = drift(Some("init"), Some("missing field `model`"), message.clone());
        assert_ne!(missing("").key(), other.key());
        assert_ne!(
            drift(Some("a"), None, message.clone()).key(),
            drift(Some("b"), None, message).key()
        );
    }
}
