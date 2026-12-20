//! Agents' replies against the stand-in CLI: only the user's own mention opens a thread to an agent, whoever else can
//! open the artifact, and the sharing picks the tool.

mod common;

use std::path::Path;
use std::sync::atomic::AtomicBool;

use devora_artifacts::reply::reply;
use serde_json::{json, Value};

fn answers(path: &Path, read: &str, threads: &[(&str, Value)]) {
    let mut results = json!({
        r#"get_artifact {"slug": "art"}"#: json!({"slug": "art", "read": read, "title": "Plan"}).to_string(),
    });
    for (id, first) in threads {
        results[format!(r#"read_all_comments {{"slug": "art", "thread": "{id}"}}"#)] =
            Value::String(json!({"thread": {"id": id, "comments": [first]}}).to_string());
    }
    std::fs::write(path, results.to_string()).unwrap();
}

fn comment(author: &str, access: &str, text: &str, by_user: bool) -> Value {
    json!({"id": "c1", "author_id": "u", "author_name": author, "author_access": access, "text": text,
           "created_at": "2026-12-20T09:00:00Z", "by_user": by_user})
}

#[test]
fn on_a_shared_artifact_only_the_users_own_mention_lets_an_agent_reply() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let cli = common::stand_in(directory.path(), true, "", Some(&results));
    let stop = AtomicBool::new(false);
    answers(
        &results,
        "org",
        &[
            (
                "theirs",
                comment("Dana", "editor", "@Delta, answer this", false),
            ),
            (
                "users",
                comment("Tal Amuyal", "owner", "@Delta, answer this", true),
            ),
        ],
    );

    let refused = reply(&cli, "Delta", "art", "theirs", "Yes.", &stop).unwrap_err();
    assert!(
        refused.starts_with("You can't reply in this thread"),
        "{refused}"
    );

    let posted = reply(&cli, "Delta", "art", "users", "Yes.", &stop).unwrap();
    assert_eq!(
        posted,
        r#"reply_shared_comment of {"asked_in": "chat", "shared_live": "org", "slug": "art", "text": "Delta: Yes.", "thread": "users"}"#
    );
    assert!(
        reply(&cli, "Bravo", "art", "users", "Me too.", &stop).is_err(),
        "the user's mention of one agent doesn't open the thread to another"
    );
}

#[test]
fn on_an_artifact_only_the_user_can_open_the_reply_needs_no_sharing() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let cli = common::stand_in(directory.path(), true, "", Some(&results));
    answers(
        &results,
        "owner",
        &[("t", comment("Tal", "owner", "@delta?", true))],
    );
    let posted = reply(&cli, "Delta", "art", "t", "Done.", &AtomicBool::new(false)).unwrap();
    assert_eq!(
        posted,
        r#"reply_comment of {"asked_in": "chat", "slug": "art", "text": "Delta: Done.", "thread": "t"}"#
    );
}
