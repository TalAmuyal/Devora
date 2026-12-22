//! Agents' replies against the stand-in CLI: only the user's own mention opens a thread to an agent, whoever else can
//! open the artifact; the sharing picks the tool; and a reply is never posted twice.

mod common;

use std::path::Path;
use std::sync::atomic::AtomicBool;

use devora_artifacts::reply::{reply, Replied, TEXT_LIMIT};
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

fn agents() -> Vec<String> {
    vec!["Bravo".to_owned(), "Delta".to_owned()]
}

fn not_posted(replied: Replied) -> String {
    match replied {
        Replied::NotPosted(why) => why,
        other => panic!("{other:?}"),
    }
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

    let refused = not_posted(reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "theirs",
        "Yes.",
        false,
        &stop,
    ));
    assert!(
        refused.starts_with("You can't reply in this thread"),
        "{refused}"
    );

    assert_eq!(
        reply(&cli, "Delta", &agents(), "art", "users", "Yes.", false, &stop),
        Replied::Posted(
            r#"reply_shared_comment of {"asked_in": "chat", "shared_live": "org", "slug": "art", "text": "Delta: Yes.", "thread": "users"}"#
                .into()
        )
    );
    not_posted(reply(
        &cli,
        "Bravo",
        &agents(),
        "art",
        "users",
        "Me too.",
        false,
        &stop,
    ));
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
    assert_eq!(
        reply(&cli, "Delta", &agents(), "art", "t", "Done.", false, &AtomicBool::new(false)),
        Replied::Posted(r#"reply_comment of {"asked_in": "chat", "slug": "art", "text": "Delta: Done.", "thread": "t"}"#.into())
    );
}

/// The agent's word that the user asked it in chat opens a thread the user's rule doesn't.
#[test]
fn an_agent_the_user_asked_in_chat_replies_where_no_comment_mentions_it() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let cli = common::stand_in(directory.path(), true, "", Some(&results));
    let stop = AtomicBool::new(false);
    answers(
        &results,
        "owner",
        &[("t", comment("Tal", "owner", "Is this right?", true))],
    );
    not_posted(reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "t",
        "Yes.",
        false,
        &stop,
    ));
    assert_eq!(
        reply(&cli, "Delta", &agents(), "art", "t", "Delta: Yes.", true, &stop),
        Replied::Posted(r#"reply_comment of {"asked_in": "chat", "slug": "art", "text": "Delta: Yes.", "thread": "t"}"#.into())
    );
}

/// A thread someone else started is closed whatever the agent says, unless the user sent it to Claude: then it takes a
/// plain reply, which needs no `asked_in`.
#[test]
fn a_thread_someone_else_started_takes_a_reply_only_once_the_user_sent_it_to_claude() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let cli = common::stand_in(directory.path(), true, "", Some(&results));
    let stop = AtomicBool::new(false);
    let write = |sent: bool| {
        let first = comment("Dana", "editor", "What about this?", false);
        std::fs::write(
            &results,
            json!({
                r#"get_artifact {"slug": "art"}"#: json!({"slug": "art", "read": "org"}).to_string(),
                r#"read_all_comments {"slug": "art", "thread": "t"}"#:
                    json!({"thread": {"id": "t", "comments": [first.clone()]}}).to_string(),
                r#"read_all_comments {"slug": "art"}"#: json!({"threads": [{"id": "t", "comment_count": 1,
                    "last_comment_at": "2026-12-20T09:00:00Z", "sent_by_user": sent, "first_comment": first}]})
                    .to_string(),
            })
            .to_string(),
        )
        .unwrap();
    };

    write(false);
    let why = not_posted(reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "t",
        "Yes.",
        true,
        &stop,
    ));
    assert!(why.contains("the user didn't start it"), "{why}");

    write(true);
    assert_eq!(
        reply(&cli, "Delta", &agents(), "art", "t", "Yes.", false, &stop),
        Replied::Posted(
            r#"reply_shared_comment of {"shared_live": "org", "slug": "art", "text": "Delta: Yes.", "thread": "t"}"#
                .into()
        )
    );
}

#[test]
fn a_run_that_ends_at_the_post_is_settled_by_the_thread() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let mut cli = common::stand_in(directory.path(), true, "", Some(&results));
    let stop = AtomicBool::new(false);

    answers(
        &results,
        "owner",
        &[("t", comment("Tal", "owner", "@Delta?", true))],
    );
    cli.environment
        .insert("FAKE_CLI_DIES".into(), "after posting".into());
    let posted = reply(&cli, "Delta", &agents(), "art", "t", "Done.", false, &stop);
    assert!(
        matches!(posted, Replied::Posted(ref said) if said.starts_with("The thread shows the reply")),
        "{posted:?}"
    );

    answers(
        &results,
        "owner",
        &[("t", comment("Tal", "owner", "@Delta?", true))],
    );
    cli.environment
        .insert("FAKE_CLI_DIES".into(), "before posting".into());
    let why = not_posted(reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "t",
        "Done.",
        false,
        &stop,
    ));
    assert!(why.contains("the thread doesn't show the reply"), "{why}");
}

/// A post that landed after the run that made it was settled: the retry finds it in the thread and posts nothing.
#[test]
fn a_reply_the_thread_already_holds_isnt_posted_again() {
    let directory = tempfile::tempdir().unwrap();
    let results = directory.path().join("results.json");
    let cli = common::stand_in(directory.path(), true, "", Some(&results));
    let landed = json!({"id": "c2", "author_id": "c", "author_name": "Claude", "author_access": "owner",
                        "author_role": "assistant", "text": "Delta: Done.", "created_at": "2026-12-20T09:05:00Z",
                        "by_user": false});
    std::fs::write(
        &results,
        json!({
            r#"get_artifact {"slug": "art"}"#: json!({"slug": "art", "read": "owner"}).to_string(),
            r#"read_all_comments {"slug": "art", "thread": "t"}"#: json!({"thread": {"id": "t", "comments": [
                comment("Tal", "owner", "@Delta?", true), landed]}}).to_string(),
        })
        .to_string(),
    )
    .unwrap();
    let replied = reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "t",
        " Done. ",
        false,
        &AtomicBool::new(false),
    );
    assert!(
        matches!(replied, Replied::Posted(ref said) if said.starts_with("The thread already holds this reply")),
        "{replied:?}"
    );
}

#[test]
fn a_reply_over_the_connectors_limit_is_refused_before_anything_runs() {
    let directory = tempfile::tempdir().unwrap();
    let cli = common::stand_in(directory.path(), true, "", None);
    let why = not_posted(reply(
        &cli,
        "Delta",
        &agents(),
        "art",
        "t",
        &"x".repeat(TEXT_LIMIT),
        false,
        &AtomicBool::new(false),
    ));
    assert!(why.contains("bytes with your name"), "{why}");
}
