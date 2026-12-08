use super::*;
use devora_agent_space::watch::Clock;
use devora_user_inbox::{Filter, List, MessageKind, SenderKind};

const PROFILE: &str = "/profiles/devora";

struct Fixture {
    _root: tempfile::TempDir,
    inbox: Arc<UserInbox>,
    subscriptions: UserSubscriptions,
}

fn started(inbox: Arc<UserInbox>, root: tempfile::TempDir) -> Fixture {
    let log = Arc::new(Log::open(&root.path().join("app.log")).unwrap());
    let mut environment: BTreeMap<String, String> = std::env::vars().collect();
    environment.insert("HOME".into(), root.path().display().to_string());
    let subscriptions =
        UserSubscriptions::start(inbox.clone(), async move { environment }, log).unwrap();
    Fixture {
        _root: root,
        inbox,
        subscriptions,
    }
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(UserInbox::open(&root.path().join("user-inbox.db")).unwrap());
    started(inbox, root)
}

fn command(command: &str, once: bool) -> UserSource {
    UserSource::Command {
        command: command.into(),
        every_seconds: Some(3600),
        once,
        structured: false,
    }
}

/// Waits, a look at a time, until `ready` holds; the budget is a number of looks, not a time.
async fn eventually<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    for _ in 0..500 {
        if let Some(found) = look() {
            return found;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

fn conversations(inbox: &UserInbox) -> Vec<devora_user_inbox::Conversation> {
    inbox
        .list(&List {
            profile: None,
            filter: Filter::All,
            before: None,
            limit: 50,
        })
        .unwrap()
}

#[test]
fn what_the_form_gives_is_checked() {
    let refused = |source| checked(source, 1_000).unwrap_err();
    assert!(refused(command("scripts/check.sh", false)).contains("absolute path"));
    assert!(refused(command("  ", false)).contains("Give the command"));
    assert!(refused(UserSource::Command {
        command: "/bin/true".into(),
        every_seconds: Some(1),
        once: false,
        structured: false,
    })
    .contains("5 seconds"));
    assert!(refused(UserSource::PullRequest {
        pull: "o/r#7x".into()
    })
    .contains("Not a pull request"));
    assert!(refused(UserSource::Timer { at_ms: 1_000 }).contains("passed"));
    assert_eq!(
        checked(command(" /bin/echo hi ", true), 1_000).unwrap(),
        (
            Source::Command {
                command: "/bin/echo hi".into(),
                wait: 3600
            },
            true
        )
    );
    assert_eq!(
        checked(
            UserSource::PullRequest {
                pull: "https://github.com/o/r/pull/7".into()
            },
            1_000
        )
        .unwrap(),
        (
            Source::PullRequest {
                pull: PullRequest::read("o/r#7").unwrap()
            },
            false
        )
    );
}

#[tokio::test]
async fn a_commands_lines_arrive_in_one_conversation_from_the_subscription() {
    let fixture = fixture();
    let id = fixture
        .subscriptions
        .subscribe(
            PROFILE.into(),
            " Nightly build ".into(),
            command("/bin/echo one; /bin/echo two", false),
        )
        .await
        .unwrap();
    let conversation = eventually("both lines", || {
        conversations(&fixture.inbox)
            .into_iter()
            .find(|conversation| conversation.messages == 2)
    })
    .await;
    assert_eq!(conversation.subject, "Nightly build");
    assert_eq!(conversation.profile, PROFILE);
    let messages = fixture.inbox.thread(conversation.thread).unwrap();
    assert_eq!(
        messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["one", "two"]
    );
    for message in &messages {
        assert_eq!(message.sender_kind, SenderKind::Subscription);
        assert_eq!(message.sender, format!("Subscription #{id}"));
        assert_eq!(message.kind, Some(MessageKind::Fyi));
    }
    let stored = fixture.inbox.subscriptions().unwrap();
    assert_eq!(stored[0].thread, Some(conversation.thread));
    let inbox = fixture.subscriptions.inbox().await.unwrap();
    assert_eq!(inbox.subscriptions.len(), 1);
    assert_eq!(
        inbox.subscriptions[0].watches,
        "/bin/echo one; /bin/echo two"
    );
}

#[tokio::test]
async fn a_one_off_that_succeeded_says_so_and_leaves_the_list() {
    let fixture = fixture();
    fixture
        .subscriptions
        .subscribe(
            PROFILE.into(),
            "Deploy".into(),
            command("/usr/bin/true", true),
        )
        .await
        .unwrap();
    eventually("the subscription gone", || {
        fixture
            .inbox
            .subscriptions()
            .unwrap()
            .is_empty()
            .then_some(())
    })
    .await;
    let conversation = &conversations(&fixture.inbox)[0];
    let messages = fixture.inbox.thread(conversation.thread).unwrap();
    assert_eq!(messages[0].body, "The command succeeded.");
}

#[tokio::test]
async fn a_removal_stops_the_subscription_before_its_row_goes() {
    let fixture = fixture();
    let id = fixture
        .subscriptions
        .subscribe(
            PROFILE.into(),
            "Slow".into(),
            command("/bin/sleep 1; /bin/echo late", false),
        )
        .await
        .unwrap();
    fixture.subscriptions.remove(id).await.unwrap();
    // The task has ended (`stop_and_wait`), and with the row gone a report it sent first posts nothing.
    assert!(fixture.inbox.subscriptions().unwrap().is_empty());
    assert_eq!(
        fixture.inbox.post_from_subscription(id, "late").unwrap(),
        None
    );
    assert!(conversations(&fixture.inbox).is_empty());
    let again = fixture.subscriptions.remove(id).await.unwrap_err();
    assert!(again.contains("no subscription"));
}

#[tokio::test]
async fn subscriptions_resume_after_a_restart_and_are_announced() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("user-inbox.db");
    let first = started(
        Arc::new(UserInbox::open(&path).unwrap()),
        tempfile::tempdir().unwrap(),
    );
    let events = first.subscriptions.subscribe_events();
    let at_ms = WallClock.now() + 3_600_000;
    first
        .subscriptions
        .subscribe(PROFILE.into(), "Review".into(), UserSource::Timer { at_ms })
        .await
        .unwrap();
    let mut seen = vec![];
    while !seen.iter().any(|event: &UserSubscriptionsEvent| {
        matches!(event, UserSubscriptionsEvent::Changed { summary } if summary.subscriptions == 1)
    }) {
        seen.extend(events.next_batch(10).await);
    }
    assert!(matches!(
        &seen[0],
        UserSubscriptionsEvent::Changed { summary } if summary.subscriptions == 0
    ));
    drop(first);
    let second = started(Arc::new(UserInbox::open(&path).unwrap()), root);
    let inbox = second.subscriptions.inbox().await.unwrap();
    assert_eq!(inbox.subscriptions.len(), 1);
    assert_eq!(inbox.subscriptions[0].due_at, Some(at_ms));
}

#[tokio::test]
async fn the_limit_is_an_agents() {
    let fixture = fixture();
    let at_ms = WallClock.now() + 3_600_000;
    for _ in 0..LIMIT {
        fixture
            .subscriptions
            .subscribe(PROFILE.into(), "Later".into(), UserSource::Timer { at_ms })
            .await
            .unwrap();
    }
    let refused = fixture
        .subscriptions
        .subscribe(PROFILE.into(), "Later".into(), UserSource::Timer { at_ms })
        .await
        .unwrap_err();
    assert!(refused.contains("20 subscriptions"));
}

#[tokio::test]
async fn a_stop_ends_every_subscription_and_answers() {
    let fixture = fixture();
    fixture
        .subscriptions
        .subscribe(
            PROFILE.into(),
            "Slow".into(),
            command("/bin/sleep 30", false),
        )
        .await
        .unwrap();
    fixture.subscriptions.stop().await;
    let after = fixture.subscriptions.inbox().await.unwrap_err();
    assert!(after.contains("stopped"), "{after}");
}

#[tokio::test]
async fn the_login_shell_is_asked_only_once_a_subscription_needs_it() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(UserInbox::open(&root.path().join("user-inbox.db")).unwrap());
    let log = Arc::new(Log::open(&root.path().join("app.log")).unwrap());
    let asked = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let environment = {
        let asked = asked.clone();
        let mut environment: BTreeMap<String, String> = std::env::vars().collect();
        environment.insert("HOME".into(), root.path().display().to_string());
        async move {
            asked.store(true, std::sync::atomic::Ordering::SeqCst);
            environment
        }
    };
    let subscriptions = UserSubscriptions::start(inbox, environment, log).unwrap();
    assert!(subscriptions
        .inbox()
        .await
        .unwrap()
        .subscriptions
        .is_empty());
    let refused = subscriptions
        .subscribe(PROFILE.into(), "Report".into(), command("report.sh", false))
        .await;
    assert!(refused.is_err());
    assert!(
        !asked.load(std::sync::atomic::Ordering::SeqCst),
        "no subscription asked for it yet"
    );
    let at_ms = WallClock.now() + 3_600_000;
    subscriptions
        .subscribe(PROFILE.into(), "Review".into(), UserSource::Timer { at_ms })
        .await
        .unwrap();
    assert!(asked.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn a_row_this_build_cant_read_is_listed_as_stopped_and_can_be_removed() {
    let root = tempfile::tempdir().unwrap();
    let inbox = Arc::new(UserInbox::open(&root.path().join("user-inbox.db")).unwrap());
    let id = inbox
        .add_subscription(
            &NewSubscription {
                profile: PROFILE.into(),
                subject: "From a newer build".into(),
                source: r#"{"Webhook":{"url":"https://example.com"}}"#.into(),
                once: false,
                state: serde_json::to_string(&State::default()).unwrap(),
                structured: false,
            },
            LIMIT,
        )
        .unwrap();
    let fixture = started(inbox, root);
    let listed = fixture.subscriptions.inbox().await.unwrap();
    assert_eq!(listed.subscriptions.len(), 1);
    let row = &listed.subscriptions[0];
    assert_eq!((row.id, row.subject.as_str()), (id, "From a newer build"));
    assert!(
        matches!(&row.health, SubscriptionHealth::Stopped { reason } if reason.contains("can't read")),
        "{:?}",
        row.health
    );
    fixture.subscriptions.remove(id).await.unwrap();
    assert!(fixture
        .subscriptions
        .inbox()
        .await
        .unwrap()
        .subscriptions
        .is_empty());
    assert!(fixture.inbox.subscriptions().unwrap().is_empty());
}

#[tokio::test]
async fn a_structured_commands_lines_go_to_their_keys_conversations_and_a_bad_line_to_its_own() {
    let fixture = fixture();
    let script = fixture._root.path().join("mentions.sh");
    // A body of paragraphs, longer than an agent's notification line, arrives as it was printed.
    let paragraphs = format!("Two  spaces.\n\n{}", "x".repeat(3000));
    let long = serde_json::json!({"key": "long", "body": paragraphs}).to_string();
    let over = format!(r#"{{"key":"over","body":"{}"}}"#, "y".repeat(70_000));
    std::fs::write(
        &script,
        format!(
            r#"echo '{{"key":"435","title":"Structured subscriptions","body":"First mention."}}'
echo '{{"key":"403","body":"Another task."}}'
echo 'not a structured line'
echo '{{"key":"435","title":"Ignored","body":"Second mention."}}'
cat <<'LONG'
{long}
LONG
cat <<'OVER'
{over}
OVER
exit 3
"#
        ),
    )
    .unwrap();
    let id = fixture
        .subscriptions
        .subscribe(
            PROFILE.into(),
            "Mentions".into(),
            UserSource::Command {
                command: format!("/bin/sh {}", script.display()),
                every_seconds: Some(3600),
                once: false,
                structured: true,
            },
        )
        .await
        .unwrap();
    let found = eventually("its six lines and its failure", || {
        let found = conversations(&fixture.inbox);
        (found.iter().map(|c| c.messages).sum::<u32>() == 7).then_some(found)
    })
    .await;
    let subjects = |subject: &str| {
        let conversation = found.iter().find(|c| c.subject == subject).unwrap();
        fixture
            .inbox
            .thread(conversation.thread)
            .unwrap()
            .into_iter()
            .map(|m| m.body)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        subjects("Structured subscriptions"),
        ["First mention.", "Second mention."]
    );
    assert_eq!(subjects("Mentions: 403"), ["Another task."]);
    assert_eq!(subjects("Mentions: long"), [paragraphs]);
    let own = subjects("Mentions");
    assert_eq!(own.len(), 3, "{own:?}");
    assert_eq!(
        own[0],
        "Not a structured message (not JSON); posted as it came.\n\nnot a structured line"
    );
    assert!(
        own[1].starts_with("Not a structured message (the line is over 64 KB); posted as it came.\n\n{\"key\":\"over\""),
        "{}",
        &own[1][..100]
    );
    assert!(
        own[2].starts_with("The command failed (exit code 3)."),
        "Devora's own lines aren't structured: {}",
        own[2]
    );
    let listed = fixture.subscriptions.inbox().await.unwrap();
    assert!(listed.subscriptions[0].structured);
    assert_eq!(listed.subscriptions[0].id, id);
}
