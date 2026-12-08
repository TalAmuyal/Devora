//! A structured subscription's lines (`UserSource::Command::structured`): each is one JSON object, `{"key", "body"}` and
//! an optional `"title"`, which goes to its key's own conversation (`devora_user_inbox::UserInbox::post_keyed`).
//!
//! - `key` and `body` are required, non-empty strings; `title` is an optional string, used only by a key's first
//!   message, to name its conversation. Other fields are ignored.
//! - A key is compared exactly, as the JSON gives it: case and spaces count, so `"42"` and `" 42"` are two keys.
//! - A title is made one line and cut to the inbox's subject limit with "…"; a body over the inbox's limit is cut,
//!   with a last line saying so. A key over the subject limit is refused, since cutting it could merge two keys.
//! - A line is read as the command printed it, up to the runner's read limit of one line (`watch::LINE_LIMIT`, room for
//!   a body at its limit however it is escaped); a longer one is refused as too long, since what is left of it isn't
//!   JSON.
//! - A line that isn't one ([`Refused`]) is posted to the subscription's own conversation as it came, with a note
//!   saying why ([`Refused::note`]), rather than dropped.

use devora_agent_space::watch::{Printed, LINE_LIMIT};
use devora_user_inbox::{BODY_LIMIT, SUBJECT_LIMIT};
use serde_json::Value;

/// A structured line, as posted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Keyed {
    pub key: String,
    pub title: Option<String>,
    pub body: String,
}

/// Why a line isn't a structured message, as its note says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refused(String);

impl Refused {
    /// The message posted to the subscription's own conversation in the line's place, cut as a body is.
    pub fn note(&self, line: &str) -> String {
        cut_body(&format!(
            "Not a structured message ({}); posted as it came.\n\n{line}",
            self.0
        ))
    }
}

pub(super) fn parse(printed: &Printed) -> Result<Keyed, Refused> {
    if printed.cut {
        return Err(Refused(format!(
            "the line is over {} KB",
            LINE_LIMIT / 1024
        )));
    }
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(&printed.line) else {
        return Err(Refused("not JSON".into()));
    };
    let text = |name: &str| -> Result<Option<&str>, Refused> {
        match fields.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(Refused(format!("\"{name}\" isn't text"))),
        }
    };
    let key = text("key")?.ok_or_else(|| Refused("missing \"key\"".into()))?;
    if key.chars().count() > SUBJECT_LIMIT {
        return Err(Refused("\"key\" is too long".into()));
    }
    let body = text("body")?.ok_or_else(|| Refused("missing \"body\"".into()))?;
    let title = text("title")?.map(one_line);
    Ok(Keyed {
        key: key.to_owned(),
        title,
        body: cut_body(body),
    })
}

/// A title as a subject: its lines joined, cut to the limit with "…".
fn one_line(title: &str) -> String {
    let joined = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= SUBJECT_LIMIT {
        return joined;
    }
    joined.chars().take(SUBJECT_LIMIT - 1).collect::<String>() + "…"
}

/// A body within the inbox's limit, cut with a last line saying so.
fn cut_body(body: &str) -> String {
    let length = body.chars().count();
    if length <= BODY_LIMIT {
        return body.to_owned();
    }
    let note = format!("\n[Cut: the body was {length} characters.]");
    let kept = BODY_LIMIT - note.chars().count();
    body.chars().take(kept).collect::<String>() + &note
}

#[cfg(test)]
mod tests {
    use super::*;

    fn whole(line: &str) -> Printed {
        Printed {
            line: line.to_owned(),
            cut: false,
        }
    }

    fn refused(line: &str) -> String {
        parse(&whole(line)).unwrap_err().0
    }

    #[test]
    fn a_line_with_a_key_and_a_body_is_keyed_and_its_title_is_optional() {
        assert_eq!(
            parse(&whole(
                r#"{"key":"435","title":"Structured\n subscriptions","body":"You were mentioned.","extra":1}"#
            )),
            Ok(Keyed {
                key: "435".into(),
                title: Some("Structured subscriptions".into()),
                body: "You were mentioned.".into(),
            })
        );
        assert_eq!(
            parse(&whole(r#"{"key":" 435","body":"b","title":""}"#)).unwrap(),
            Keyed {
                key: " 435".into(),
                title: None,
                body: "b".into(),
            },
            "a key as it came; an empty title is none"
        );
    }

    #[test]
    fn a_line_that_isnt_a_structured_message_says_why() {
        assert_eq!(refused("plain text"), "not JSON");
        assert_eq!(refused(r#"["key","body"]"#), "not JSON");
        assert_eq!(refused(r#"{"body":"b"}"#), r#"missing "key""#);
        assert_eq!(refused(r#"{"key":"","body":"b"}"#), r#"missing "key""#);
        assert_eq!(refused(r#"{"key":"k","title":"t"}"#), r#"missing "body""#);
        assert_eq!(refused(r#"{"key":42,"body":"b"}"#), r#""key" isn't text"#);
        assert_eq!(
            refused(r#"{"key":"k","body":"b","title":7}"#),
            r#""title" isn't text"#
        );
        let long = format!(
            r#"{{"key":"{}","body":"b"}}"#,
            "k".repeat(SUBJECT_LIMIT + 1)
        );
        assert_eq!(refused(&long), r#""key" is too long"#);
        let cut = Printed {
            line: format!(r#"{{"key":"k","body":"{}"#, "b".repeat(100)),
            cut: true,
        };
        assert_eq!(
            parse(&cut).unwrap_err().0,
            "the line is over 64 KB",
            "too long, rather than not JSON"
        );
        assert_eq!(
            Refused("not JSON".into()).note("plain text"),
            "Not a structured message (not JSON); posted as it came.\n\nplain text"
        );
        let note = Refused("not JSON".into()).note(&"x".repeat(LINE_LIMIT as usize));
        assert_eq!(note.chars().count(), BODY_LIMIT, "within the inbox's limit");
    }

    #[test]
    fn a_long_title_and_a_long_body_are_cut_to_the_inboxs_limits() {
        let line = serde_json::json!({
            "key": "k",
            "title": "t".repeat(SUBJECT_LIMIT + 5),
            "body": "b".repeat(BODY_LIMIT + 5),
        })
        .to_string();
        let keyed = parse(&whole(&line)).unwrap();
        let title = keyed.title.unwrap();
        assert_eq!(title.chars().count(), SUBJECT_LIMIT);
        assert!(title.ends_with('…'));
        assert_eq!(keyed.body.chars().count(), BODY_LIMIT);
        assert!(keyed.body.ends_with(&format!(
            "\n[Cut: the body was {} characters.]",
            BODY_LIMIT + 5
        )));
    }
}
