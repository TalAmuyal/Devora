use super::*;
use futures_lite::future::block_on;

const DEVORA: &str = "/profiles/devora";
const WORK: &str = "/profiles/work";

fn from_agent(profile: &str, agent: &str, subject: &str, kind: MessageKind) -> NewMessage {
    NewMessage {
        profile: profile.into(),
        thread: None,
        sender_kind: SenderKind::Agent,
        sender: agent.into(),
        kind: Some(kind),
        subject: subject.into(),
        body: format!("{subject}, in full."),
        recipient: None,
    }
}

fn reply(profile: &str, thread: i64, body: &str) -> NewMessage {
    NewMessage {
        profile: profile.into(),
        thread: Some(thread),
        sender_kind: SenderKind::User,
        sender: "You".into(),
        kind: None,
        subject: String::new(),
        body: body.into(),
        recipient: None,
    }
}

fn answer(profile: &str, thread: i64, agent: &str, body: &str) -> NewMessage {
    NewMessage {
        profile: profile.into(),
        thread: Some(thread),
        sender_kind: SenderKind::Agent,
        sender: agent.into(),
        kind: Some(MessageKind::Fyi),
        subject: String::new(),
        body: body.into(),
        recipient: None,
    }
}

fn page(filter: Filter) -> List {
    List {
        profile: None,
        filter,
        before: None,
        limit: 50,
    }
}

fn subjects(inbox: &UserInbox, list: &List) -> Vec<String> {
    inbox
        .list(list)
        .unwrap()
        .into_iter()
        .map(|row| row.subject)
        .collect()
}

fn invalid(result: Result<i64, Error>) -> String {
    match result {
        Err(Error::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_new_file_gets_the_schema_and_a_reopen_keeps_every_message() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Devora Sapphire").join("user-inbox.db");
    let thread = {
        let inbox = UserInbox::open(&path).unwrap();
        let thread = inbox
            .post(from_agent(
                DEVORA,
                "Bravo",
                "PR #45 is signed off",
                MessageKind::Fyi,
            ))
            .unwrap();
        inbox.post(reply(DEVORA, thread, "Thanks.")).unwrap();
        inbox.set_archived(thread, true).unwrap();
        thread
    };

    let inbox = UserInbox::open(&path).unwrap();

    let messages = inbox.thread(thread).unwrap();
    assert_eq!(
        messages.iter().map(|m| m.body.as_str()).collect::<Vec<_>>(),
        ["PR #45 is signed off, in full.", "Thanks."]
    );
    assert!(messages.iter().all(|m| m.archived));
    let conn = Connection::open(&path).unwrap();
    let version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 9);
}

#[test]
fn a_database_from_a_newer_build_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    drop(UserInbox::open(&path).unwrap());
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 10)
        .unwrap();

    let error = UserInbox::open(&path)
        .err()
        .expect("a newer schema can't be read");

    assert!(error.to_string().contains("schema version 10"), "{error}");
}

#[test]
fn a_message_breaking_a_rule_is_refused_and_nothing_is_stored() {
    let inbox = UserInbox::in_memory().unwrap();
    let good = from_agent(DEVORA, "Bravo", "Subject", MessageKind::Question);

    let long_body = NewMessage {
        body: "x".repeat(BODY_LIMIT + 1),
        ..good.clone()
    };
    assert!(invalid(inbox.post(long_body)).contains("4096"));
    assert!(
        inbox
            .post(NewMessage {
                body: "x".repeat(BODY_LIMIT),
                ..good.clone()
            })
            .is_ok(),
        "the limit itself is allowed"
    );
    assert!(invalid(inbox.post(NewMessage {
        body: " \n".into(),
        ..good.clone()
    }))
    .contains("body"));
    assert!(invalid(inbox.post(NewMessage {
        subject: "s".repeat(SUBJECT_LIMIT + 1),
        ..good.clone()
    }))
    .contains("subject"));
    assert!(invalid(inbox.post(NewMessage {
        subject: " ".into(),
        ..good.clone()
    }))
    .contains("subject"));
    assert!(invalid(inbox.post(NewMessage {
        sender: String::new(),
        ..good.clone()
    }))
    .contains("sender"));
    assert!(invalid(inbox.post(NewMessage {
        sender: "n".repeat(SENDER_LIMIT + 1),
        ..good.clone()
    }))
    .contains("sender"));
    assert!(invalid(inbox.post(NewMessage {
        profile: "work".into(),
        ..good.clone()
    }))
    .contains("profile"));
    assert!(invalid(inbox.post(NewMessage {
        kind: None,
        ..good.clone()
    }))
    .contains("an FYI or a suggestion"));
    let subscription = NewMessage {
        sender_kind: SenderKind::Subscription,
        sender: "Nightly build".into(),
        ..good.clone()
    };
    assert!(invalid(inbox.post(subscription.clone())).contains("FYI"));
    assert!(
        invalid(inbox.post(NewMessage {
            kind: Some(MessageKind::Suggestion),
            ..subscription.clone()
        }))
        .contains("FYI"),
        "only an agent suggests"
    );
    assert!(inbox
        .post(NewMessage {
            kind: Some(MessageKind::Fyi),
            ..subscription
        })
        .is_ok());

    assert_eq!(
        inbox.list(&page(Filter::All)).unwrap().len(),
        2,
        "only the two that kept the rules"
    );
}

#[test]
fn a_reply_goes_into_its_thread_takes_its_subject_and_is_read() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();

    let id = inbox.post(reply(DEVORA, thread, "#329, please.")).unwrap();

    let messages = inbox.thread(thread).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[0].id, thread,
        "oldest first, the first one naming the thread"
    );
    assert_eq!(messages[1].id, id);
    assert_eq!(messages[1].subject, "What next?");
    assert_eq!(
        (messages[1].sender_kind, messages[1].kind, messages[1].read),
        (SenderKind::User, None, true)
    );
}

#[test]
fn a_reply_needs_a_thread_of_its_own_profile() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();

    assert!(matches!(
        inbox.post(reply(DEVORA, thread + 100, "?")),
        Err(Error::NoThread(_))
    ));
    assert!(invalid(inbox.post(reply(WORK, thread, "?"))).contains("belongs to"));
    assert!(invalid(inbox.post(NewMessage {
        thread: None,
        ..reply(DEVORA, thread, "Hi")
    }))
    .contains("needs a recipient"));
    let first_reply = inbox.post(reply(DEVORA, thread, "#329.")).unwrap();
    assert!(
        matches!(
            inbox.post(reply(DEVORA, first_reply, "?")),
            Err(Error::NoThread(_))
        ),
        "a thread is named by its first message"
    );
}

#[test]
fn the_list_has_a_row_per_conversation_as_its_latest_message_shows_it() {
    let inbox = UserInbox::in_memory().unwrap();
    let question = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox
        .post(from_agent(
            WORK,
            "Ada",
            "Migration stopped",
            MessageKind::Fyi,
        ))
        .unwrap();
    inbox
        .post(reply(DEVORA, question, "#329, please."))
        .unwrap();

    let rows = inbox.list(&page(Filter::Inbox)).unwrap();

    assert_eq!(
        rows.iter()
            .map(|row| row.subject.as_str())
            .collect::<Vec<_>>(),
        ["What next?", "Migration stopped"],
        "newest first"
    );
    let row = &rows[0];
    assert_eq!(
        (
            row.thread,
            row.messages,
            row.sender_kind,
            row.sender.as_str()
        ),
        (question, 2, SenderKind::User, "You")
    );
    assert_eq!(row.preview, "#329, please.");
    assert_eq!(
        row.kind,
        Some(MessageKind::Question),
        "a reply has no kind: the conversation keeps the question's"
    );
    assert!(!row.unread, "the reply read it");
    assert!(rows[1].unread);
}

#[test]
fn a_reply_leaves_the_kind_the_agents_latest_message_gave_the_conversation() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox
        .post(answer(DEVORA, thread, "Vitus", "Never mind, found it."))
        .unwrap();
    inbox.post(reply(DEVORA, thread, "Good.")).unwrap();

    let rows = inbox.list(&page(Filter::Inbox)).unwrap();

    assert_eq!(rows[0].kind, Some(MessageKind::Fyi));
}

#[test]
fn the_preview_is_the_start_of_the_body() {
    let inbox = UserInbox::in_memory().unwrap();
    let body = format!("{}{}", "é".repeat(PREVIEW_CHARS), "and the rest");
    inbox
        .post(NewMessage {
            body,
            ..from_agent(DEVORA, "Bravo", "Long", MessageKind::Fyi)
        })
        .unwrap();

    let row = inbox.list(&page(Filter::Inbox)).unwrap().remove(0);

    assert_eq!(
        row.preview,
        "é".repeat(PREVIEW_CHARS),
        "cut in characters, not bytes"
    );
}

#[test]
fn the_list_pages_by_its_last_row_and_filters_by_profile() {
    let inbox = UserInbox::in_memory().unwrap();
    for n in 1..=5 {
        let profile = if n % 2 == 0 { WORK } else { DEVORA };
        inbox
            .post(from_agent(
                profile,
                "Bravo",
                &format!("m{n}"),
                MessageKind::Fyi,
            ))
            .unwrap();
    }

    let first = inbox
        .list(&List {
            limit: 2,
            ..page(Filter::Inbox)
        })
        .unwrap();
    let second = inbox
        .list(&List {
            limit: 2,
            before: Some(first[1].latest),
            ..page(Filter::Inbox)
        })
        .unwrap();
    let devora = List {
        profile: Some(DEVORA.into()),
        ..page(Filter::Inbox)
    };

    assert_eq!(
        first.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(),
        ["m5", "m4"]
    );
    assert_eq!(
        second
            .iter()
            .map(|r| r.subject.as_str())
            .collect::<Vec<_>>(),
        ["m3", "m2"]
    );
    assert_eq!(subjects(&inbox, &devora), ["m5", "m3", "m1"]);
}

#[test]
fn archiving_keeps_the_read_state_and_the_filters_follow_it() {
    let inbox = UserInbox::in_memory().unwrap();
    let unread = inbox
        .post(from_agent(DEVORA, "Bravo", "Unread", MessageKind::Fyi))
        .unwrap();
    let read = inbox
        .post(from_agent(DEVORA, "Bravo", "Read", MessageKind::Fyi))
        .unwrap();
    inbox
        .post(from_agent(DEVORA, "Bravo", "Kept", MessageKind::Fyi))
        .unwrap();
    inbox.mark_read(read).unwrap();

    inbox.set_archived(unread, true).unwrap();
    inbox.set_archived(read, true).unwrap();

    assert_eq!(subjects(&inbox, &page(Filter::Inbox)), ["Kept"]);
    assert_eq!(
        subjects(&inbox, &page(Filter::Archived)),
        ["Read", "Unread"]
    );
    assert_eq!(
        subjects(&inbox, &page(Filter::All)),
        ["Kept", "Read", "Unread"]
    );
    let archived = inbox.list(&page(Filter::Archived)).unwrap();
    assert_eq!(
        archived
            .iter()
            .map(|r| (r.unread, r.archived))
            .collect::<Vec<_>>(),
        [(false, true), (true, true)]
    );

    inbox.set_archived(unread, false).unwrap();
    let restored = inbox.list(&page(Filter::Inbox)).unwrap();
    assert!(
        restored.iter().find(|r| r.thread == unread).unwrap().unread,
        "restored as unread as it was archived"
    );
}

#[test]
fn a_new_message_brings_an_archived_conversation_back() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox.post(reply(DEVORA, thread, "#329.")).unwrap();
    inbox.set_archived(thread, true).unwrap();

    inbox
        .post(answer(DEVORA, thread, "Vitus", "On it."))
        .unwrap();

    assert_eq!(subjects(&inbox, &page(Filter::Inbox)), ["What next?"]);
    assert!(inbox.thread(thread).unwrap().iter().all(|m| !m.archived));
}

#[test]
fn reading_is_per_conversation_and_mark_unread_marks_the_latest_message_not_the_users() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox.post(reply(DEVORA, thread, "#329.")).unwrap();
    let answer_id = inbox
        .post(answer(DEVORA, thread, "Vitus", "On it."))
        .unwrap();
    inbox.post(reply(DEVORA, thread, "Thanks.")).unwrap();

    inbox.mark_read(thread).unwrap();
    assert!(inbox.thread(thread).unwrap().iter().all(|m| m.read));

    inbox.mark_unread(thread).unwrap();
    let unread = inbox
        .thread(thread)
        .unwrap()
        .into_iter()
        .filter(|m| !m.read)
        .map(|m| m.id)
        .collect::<Vec<_>>();
    assert_eq!(unread, [answer_id]);
    assert!(inbox.list(&page(Filter::Inbox)).unwrap()[0].unread);
}

#[test]
fn an_action_on_a_conversation_that_isnt_there_says_so() {
    let inbox = UserInbox::in_memory().unwrap();

    for result in [
        inbox.mark_read(7),
        inbox.mark_unread(7),
        inbox.set_archived(7, true),
        inbox.delete(7),
    ] {
        assert!(matches!(result, Err(Error::NoThread(7))), "{result:?}");
    }
    assert!(matches!(inbox.thread(7), Err(Error::NoThread(7))));
}

#[test]
fn delete_takes_the_whole_conversation_for_good() {
    let inbox = UserInbox::in_memory().unwrap();
    inbox
        .post(from_agent(DEVORA, "Bravo", "Other", MessageKind::Fyi))
        .unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    let last = inbox.post(reply(DEVORA, thread, "#329.")).unwrap();

    inbox.delete(thread).unwrap();

    assert!(matches!(inbox.thread(thread), Err(Error::NoThread(_))));
    assert_eq!(subjects(&inbox, &page(Filter::All)), ["Other"]);
    let next = inbox
        .post(from_agent(DEVORA, "Bravo", "Next", MessageKind::Fyi))
        .unwrap();
    assert!(
        next > last,
        "the newest messages were deleted, and still their ids aren't reused"
    );
}

#[test]
fn delete_archived_deletes_only_the_archived_of_the_profile_asked_for() {
    let inbox = UserInbox::in_memory().unwrap();
    let devora_archived = inbox
        .post(from_agent(DEVORA, "Bravo", "D archived", MessageKind::Fyi))
        .unwrap();
    inbox.post(reply(DEVORA, devora_archived, "Seen.")).unwrap();
    let work_archived = inbox
        .post(from_agent(WORK, "Ada", "W archived", MessageKind::Fyi))
        .unwrap();
    inbox
        .post(from_agent(DEVORA, "Bravo", "D kept", MessageKind::Fyi))
        .unwrap();
    inbox.set_archived(devora_archived, true).unwrap();
    inbox.set_archived(work_archived, true).unwrap();

    assert_eq!(
        inbox.delete_archived(Some(DEVORA)).unwrap(),
        1,
        "conversations, not messages"
    );
    assert_eq!(
        subjects(&inbox, &page(Filter::All)),
        ["D kept", "W archived"]
    );

    assert_eq!(inbox.delete_archived(None).unwrap(), 1);
    assert_eq!(subjects(&inbox, &page(Filter::All)), ["D kept"]);
}

#[test]
fn the_counts_are_unread_conversations_not_archived_per_profile() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox
        .post(answer(DEVORA, thread, "Vitus", "And another thing."))
        .unwrap();
    inbox
        .post(from_agent(WORK, "Ada", "Stopped", MessageKind::Fyi))
        .unwrap();
    let archived = inbox
        .post(from_agent(WORK, "Ada", "Archived", MessageKind::Fyi))
        .unwrap();
    inbox.set_archived(archived, true).unwrap();

    let counts = inbox.counts().unwrap();

    assert_eq!(
        counts.unread, 2,
        "a conversation counts once, however many unread messages it has"
    );
    assert_eq!(
        counts.by_profile,
        [
            ProfileCount {
                profile: DEVORA.into(),
                unread: 1
            },
            ProfileCount {
                profile: WORK.into(),
                unread: 1
            }
        ]
    );
}

#[test]
fn a_subscriber_hears_the_counts_at_once_then_after_every_change_and_never_after_a_refusal() {
    let inbox = UserInbox::in_memory().unwrap();
    let events = inbox.subscribe().unwrap();
    let unread = |n: u32| UserInboxEvent::Changed {
        counts: Counts {
            unread: n,
            by_profile: if n == 0 {
                vec![]
            } else {
                vec![ProfileCount {
                    profile: DEVORA.into(),
                    unread: n,
                }]
            },
        },
    };
    assert_eq!(block_on(events.next_batch(10)), [unread(0)]);

    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();
    inbox.post(reply(DEVORA, thread, "#329.")).unwrap();
    inbox.mark_read(thread).unwrap();
    inbox.mark_unread(thread).unwrap();
    inbox.set_archived(thread, true).unwrap();
    inbox.set_archived(thread, false).unwrap();
    inbox.post(reply(WORK, thread, "?")).unwrap_err();
    inbox.delete(thread).unwrap();
    inbox.delete_archived(None).unwrap();

    assert_eq!(
        block_on(events.next_batch(20)),
        [
            unread(1),
            unread(0),
            unread(0),
            unread(1),
            unread(0),
            unread(1),
            unread(0),
            unread(0)
        ]
    );
}

#[test]
fn a_closed_subscription_is_dropped() {
    let inbox = UserInbox::in_memory().unwrap();
    let events = inbox.subscribe().unwrap();
    events.close();

    inbox
        .post(from_agent(DEVORA, "Bravo", "After", MessageKind::Fyi))
        .unwrap();

    assert!(inbox.lock().subscribers.is_empty());
}

fn subscription(profile: &str, subject: &str) -> NewSubscription {
    NewSubscription {
        profile: profile.into(),
        subject: subject.into(),
        source: r#"{"Command":{"command":"/bin/true","wait":60}}"#.into(),
        once: false,
        state: "{}".into(),
        structured: false,
    }
}

#[test]
fn an_inbox_from_before_subscriptions_keeps_its_messages_and_gains_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let mut conn = Connection::open(&path).unwrap();
    db::MIGRATOR.build(&mut conn, 1).unwrap();
    drop(conn);
    let thread = {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at)
             VALUES (?1, 1, 'agent', 'Bravo', 'fyi', 'Kept', 'Kept, in full.', 1)",
            [DEVORA],
        )
        .unwrap();
        1
    };

    let inbox = UserInbox::open(&path).unwrap();

    assert_eq!(inbox.thread(thread).unwrap()[0].body, "Kept, in full.");
    let id = inbox
        .add_subscription(&subscription(DEVORA, "Nightly"), 20)
        .unwrap();
    assert_eq!(inbox.subscriptions().unwrap()[0].id, id);
}

#[test]
fn a_subscriptions_messages_share_its_conversation_until_the_user_deletes_it() {
    let inbox = UserInbox::in_memory().unwrap();
    let id = inbox
        .add_subscription(&subscription(DEVORA, " Nightly "), 20)
        .unwrap();
    let first = inbox
        .post_from_subscription(id, "Published.")
        .unwrap()
        .unwrap();
    let second = inbox
        .post_from_subscription(id, "Published again.")
        .unwrap()
        .unwrap();
    let messages = inbox.thread(first).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].id, second);
    assert_eq!(messages[0].subject, "Nightly");
    assert_eq!(messages[0].sender, format!("Subscription #{id}"));
    assert_eq!(messages[0].sender_kind, SenderKind::Subscription);
    assert_eq!(messages[0].kind, Some(MessageKind::Fyi));
    assert_eq!(inbox.subscriptions().unwrap()[0].thread, Some(first));

    // An archived one comes back with the next message.
    inbox.set_archived(first, true).unwrap();
    inbox.post_from_subscription(id, "Third.").unwrap();
    assert!(!inbox.thread(first).unwrap()[0].archived);

    // A deleted one is started again, and that one is kept.
    inbox.delete(first).unwrap();
    let restarted = inbox.post_from_subscription(id, "After.").unwrap().unwrap();
    assert_ne!(restarted, first);
    assert_eq!(inbox.thread(restarted).unwrap().len(), 1);
    assert_eq!(inbox.subscriptions().unwrap()[0].thread, Some(restarted));
    inbox.post_from_subscription(id, "And again.").unwrap();
    assert_eq!(inbox.thread(restarted).unwrap().len(), 2);
}

#[test]
fn a_removed_subscription_posts_nothing_and_what_it_posted_stays() {
    let inbox = UserInbox::in_memory().unwrap();
    let id = inbox
        .add_subscription(&subscription(DEVORA, "Nightly"), 20)
        .unwrap();
    let thread = inbox
        .post_from_subscription(id, "Published.")
        .unwrap()
        .unwrap();
    assert!(inbox.remove_subscription(id).unwrap());
    assert!(!inbox.remove_subscription(id).unwrap());
    assert_eq!(inbox.post_from_subscription(id, "Late.").unwrap(), None);
    assert_eq!(inbox.thread(thread).unwrap().len(), 1);
}

#[test]
fn a_subscription_needs_a_profile_and_a_subject_and_room() {
    let inbox = UserInbox::in_memory().unwrap();
    let refused =
        |new: NewSubscription, limit| inbox.add_subscription(&new, limit).unwrap_err().to_string();
    assert!(refused(subscription("devora", "Nightly"), 20).contains("profile"));
    assert!(refused(subscription(DEVORA, "  "), 20).contains("subject"));
    inbox
        .add_subscription(&subscription(DEVORA, "One"), 1)
        .unwrap();
    assert!(refused(subscription(DEVORA, "Two"), 1).contains("1 subscriptions"));
    assert_eq!(inbox.subscriptions().unwrap().len(), 1);
}

fn to_agent(profile: &str, agent: &str, subject: &str, body: &str) -> NewMessage {
    NewMessage {
        profile: profile.into(),
        thread: None,
        sender_kind: SenderKind::User,
        sender: "You".into(),
        kind: None,
        subject: subject.into(),
        body: body.into(),
        recipient: Some(agent.into()),
    }
}

#[test]
fn the_user_starts_a_conversation_with_an_agent_and_its_answer_comes_in_unread() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(to_agent(
            DEVORA,
            "Bravo",
            "Release notes",
            "Could you draft them?",
        ))
        .unwrap();

    let first = &inbox.thread(thread).unwrap()[0];
    assert_eq!(
        (
            first.sender_kind,
            first.sender.as_str(),
            first.recipient.as_deref()
        ),
        (SenderKind::User, "You", Some("Bravo"))
    );
    assert_eq!(first.conversation_agent(), Some("Bravo"));
    let rows = inbox.list(&page(Filter::Inbox)).unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (
            row.sender.as_str(),
            row.recipient.as_deref(),
            row.kind,
            row.unread
        ),
        ("You", Some("Bravo"), None, false),
        "the user's own message, read, with no kind"
    );

    inbox
        .post(answer(DEVORA, thread, "Bravo", "Drafted."))
        .unwrap();
    let row = &inbox.list(&page(Filter::Inbox)).unwrap()[0];
    assert_eq!(
        (
            row.sender.as_str(),
            row.recipient.as_deref(),
            row.unread,
            row.messages
        ),
        ("Bravo", Some("Bravo"), true, 2)
    );
    assert_eq!(inbox.thread(thread).unwrap()[1].recipient, None);
}

#[test]
fn only_the_users_first_message_has_a_recipient_and_nothing_breaking_that_is_stored() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Vitus",
            "What next?",
            MessageKind::Question,
        ))
        .unwrap();

    let refused = [
        NewMessage {
            recipient: Some("Bravo".into()),
            ..from_agent(DEVORA, "Vitus", "Mine", MessageKind::Fyi)
        },
        NewMessage {
            recipient: Some("Bravo".into()),
            ..reply(DEVORA, thread, "And you?")
        },
        NewMessage {
            recipient: Some("Vitus".into()),
            ..answer(DEVORA, thread, "Vitus", "Me too.")
        },
        to_agent(DEVORA, "  ", "Release notes", "Draft them."),
        to_agent(
            DEVORA,
            &"B".repeat(SENDER_LIMIT + 1),
            "Release notes",
            "Draft them.",
        ),
        to_agent(DEVORA, "Bravo", " ", "Draft them."),
        NewMessage {
            recipient: None,
            ..to_agent(DEVORA, "Bravo", "Release notes", "Draft them.")
        },
    ];
    for message in refused {
        let refusal = invalid(inbox.post(message.clone()));
        assert!(!refusal.is_empty(), "{message:?}");
    }
    assert_eq!(inbox.thread(thread).unwrap().len(), 1);
    assert_eq!(inbox.list(&page(Filter::All)).unwrap().len(), 1);
}

#[test]
fn the_database_itself_refuses_a_recipient_on_a_message_that_isnt_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    drop(UserInbox::open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    let insert = |sender_kind: &str| {
        conn.execute(
            "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at, recipient)
             VALUES ('/p', 0, ?1, 'Vitus', 'fyi', 's', 'b', 0, 'Bravo')",
            [sender_kind],
        )
    };
    assert!(insert("agent").is_err());
    assert!(insert("subscription").is_err());
}

#[test]
fn an_inbox_from_before_recipients_keeps_its_messages_with_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let mut conn = Connection::open(&path).unwrap();
    let tx = conn.transaction().unwrap();
    devora_sqlite::Migrator {
        steps: &db::MIGRATOR.steps[..2],
    }
    .migrate(&tx, 0)
    .unwrap();
    tx.execute(
        "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at)
         VALUES (?1, 1, 'agent', 'Vitus', 'question', 'What next?', 'Anything?', 5)",
        [DEVORA],
    )
    .unwrap();
    tx.commit().unwrap();
    drop(conn);

    let inbox = UserInbox::open(&path).unwrap();
    let messages = inbox.thread(1).unwrap();
    assert_eq!(
        (
            messages[0].subject.as_str(),
            messages[0].recipient.as_deref()
        ),
        ("What next?", None)
    );
    assert_eq!(messages[0].conversation_agent(), Some("Vitus"));
    assert_eq!(inbox.list(&page(Filter::Inbox)).unwrap()[0].recipient, None);
}

#[test]
fn a_subscriptions_conversation_is_no_agents() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(NewMessage {
            sender_kind: SenderKind::Subscription,
            sender: "Subscription #1".into(),
            kind: Some(MessageKind::Fyi),
            ..from_agent(DEVORA, "x", "Nightly", MessageKind::Fyi)
        })
        .unwrap();
    assert_eq!(inbox.thread(thread).unwrap()[0].conversation_agent(), None);
}

#[test]
fn a_keyed_conversation_without_a_title_keeps_its_key_whole_and_cuts_the_subscriptions_subject() {
    let inbox = UserInbox::in_memory().unwrap();
    let id = inbox
        .add_subscription(
            &NewSubscription {
                structured: true,
                ..subscription(DEVORA, &"s".repeat(SUBJECT_LIMIT))
            },
            20,
        )
        .unwrap();
    let subject = |key: &str| {
        let posted = inbox.post_keyed(id, key, None, "b").unwrap().unwrap();
        inbox.thread(posted).unwrap()[0].subject.clone()
    };
    let short = subject("435");
    assert_eq!(short.chars().count(), SUBJECT_LIMIT);
    assert!(short.ends_with("s…: 435"), "{short}");
    let longest = "k".repeat(SUBJECT_LIMIT);
    assert_eq!(
        subject(&longest),
        longest,
        "no room for the subscription's subject"
    );
}

#[test]
fn a_structured_subscriptions_keys_each_have_a_conversation_until_the_user_deletes_it() {
    let inbox = UserInbox::in_memory().unwrap();
    let id = inbox
        .add_subscription(
            &NewSubscription {
                structured: true,
                ..subscription(DEVORA, "Mentions")
            },
            20,
        )
        .unwrap();
    assert!(inbox.subscriptions().unwrap()[0].structured);
    let first = inbox
        .post_keyed(id, "435", Some("Structured subscription command"), "First.")
        .unwrap()
        .unwrap();
    let other = inbox
        .post_keyed(id, "403", None, "Other.")
        .unwrap()
        .unwrap();
    // A later title is discarded: the conversation keeps its first subject.
    let again = inbox
        .post_keyed(id, "435", Some("Renamed"), "Second.")
        .unwrap()
        .unwrap();
    // Keys are compared exactly.
    let spaced = inbox
        .post_keyed(id, " 435", None, "Spaced.")
        .unwrap()
        .unwrap();

    let messages = inbox.thread(first).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].id, again);
    assert!(messages
        .iter()
        .all(|message| message.subject == "Structured subscription command"));
    assert_eq!(messages[1].sender, format!("Subscription #{id}"));
    assert_eq!(messages[1].kind, Some(MessageKind::Fyi));
    assert_eq!(inbox.thread(other).unwrap()[0].subject, "Mentions: 403");
    assert_eq!(inbox.thread(spaced).unwrap()[0].subject, "Mentions:  435");
    // The subscription's own conversation isn't started by keyed messages.
    assert_eq!(inbox.subscriptions().unwrap()[0].thread, None);

    // An archived one comes back with the next message; a deleted one is started again.
    inbox.set_archived(first, true).unwrap();
    inbox.post_keyed(id, "435", None, "Third.").unwrap();
    assert!(!inbox.thread(first).unwrap()[0].archived);
    inbox.delete(first).unwrap();
    let restarted = inbox
        .post_keyed(id, "435", Some("Started again"), "After.")
        .unwrap()
        .unwrap();
    assert_eq!(inbox.thread(restarted).unwrap()[0].subject, "Started again");

    // A removal forgets the keys; what was posted stays.
    assert!(inbox.remove_subscription(id).unwrap());
    assert_eq!(inbox.post_keyed(id, "435", None, "Late.").unwrap(), None);
    assert_eq!(inbox.thread(restarted).unwrap().len(), 1);
    assert_eq!(
        inbox
            .lock()
            .conn
            .query_row("SELECT COUNT(*) FROM subscription_threads", [], |row| row
                .get::<_, i64>(
                0
            ))
            .unwrap(),
        0
    );
}

#[test]
fn a_replys_draft_is_kept_until_cleared_and_a_newer_one_outlives_the_send_it_came_from() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let inbox = UserInbox::open(&path).unwrap();
    let first = inbox
        .post(from_agent(DEVORA, "Bravo", "Review", MessageKind::Question))
        .unwrap();
    let second = inbox
        .post(from_agent(WORK, "Ada", "Plan", MessageKind::Fyi))
        .unwrap();
    inbox.set_draft(first, "Looks good").unwrap();
    inbox.set_draft(second, "Later").unwrap();
    inbox.set_draft(second, "Later, after lunch").unwrap();
    drop(inbox);

    let inbox = UserInbox::open(&path).unwrap();
    assert_eq!(
        inbox.drafts().unwrap(),
        [
            (first, "Looks good".to_string()),
            (second, "Later, after lunch".to_string())
        ]
    );
    assert!(
        !inbox.clear_draft_if(first, "Looks").unwrap(),
        "a newer draft stays"
    );
    assert!(inbox.clear_draft_if(first, "Looks good").unwrap());
    inbox.set_draft(second, "").unwrap();
    assert!(inbox.drafts().unwrap().is_empty(), "an empty draft is none");
}

#[test]
fn a_draft_needs_a_conversation_that_takes_a_reply_and_may_be_far_longer_than_a_message() {
    let inbox = UserInbox::in_memory().unwrap();
    assert!(matches!(inbox.set_draft(7, "Hi"), Err(Error::NoThread(7))));
    let nightly = inbox
        .post(NewMessage {
            sender_kind: SenderKind::Subscription,
            sender: "Subscription #1".into(),
            kind: Some(MessageKind::Fyi),
            ..from_agent(DEVORA, "x", "Nightly", MessageKind::Fyi)
        })
        .unwrap();
    assert!(matches!(
        inbox.set_draft(nightly, "Hi"),
        Err(Error::Invalid(message)) if message.contains("takes no reply")
    ));

    let thread = inbox
        .post(from_agent(DEVORA, "Bravo", "Review", MessageKind::Question))
        .unwrap();
    let long = "x".repeat(BODY_LIMIT + 1);
    inbox.set_draft(thread, &long).unwrap();
    assert_eq!(inbox.drafts().unwrap(), [(thread, long.clone())]);
    let refused = inbox.post(reply(DEVORA, thread, &long)).map(|_| ());
    assert!(
        matches!(refused, Err(Error::Invalid(_))),
        "sending it is refused"
    );
    assert!(matches!(
        inbox.set_draft(thread, &"x".repeat(DRAFT_LIMIT + 1)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(inbox.drafts().unwrap(), [(thread, long)], "unchanged");
}

#[test]
fn deleting_a_conversation_takes_its_draft_with_it() {
    let inbox = UserInbox::in_memory().unwrap();
    let kept = inbox
        .post(from_agent(DEVORA, "Bravo", "Kept", MessageKind::Fyi))
        .unwrap();
    let deleted = inbox
        .post(from_agent(DEVORA, "Bravo", "Deleted", MessageKind::Fyi))
        .unwrap();
    let archived_here = inbox
        .post(from_agent(DEVORA, "Bravo", "Archived", MessageKind::Fyi))
        .unwrap();
    let archived_elsewhere = inbox
        .post(from_agent(WORK, "Ada", "Archived", MessageKind::Fyi))
        .unwrap();
    for thread in [kept, deleted, archived_here, archived_elsewhere] {
        inbox.set_draft(thread, "Draft").unwrap();
    }
    inbox.set_archived(archived_here, true).unwrap();
    inbox.set_archived(archived_elsewhere, true).unwrap();

    inbox.delete(deleted).unwrap();
    assert_eq!(inbox.delete_archived(Some(DEVORA)).unwrap(), 1);

    let threads: Vec<i64> = inbox
        .drafts()
        .unwrap()
        .into_iter()
        .map(|(t, _)| t)
        .collect();
    assert_eq!(threads, [kept, archived_elsewhere]);
    assert!(matches!(inbox.delete(deleted), Err(Error::NoThread(_))));
}

#[test]
fn the_new_message_is_kept_as_typed_until_emptied() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let inbox = UserInbox::open(&path).unwrap();
    assert_eq!(inbox.new_message().unwrap(), None);
    let draft = NewMessageDraft {
        to: "Nobody (Gone)".into(),
        subject: "s".repeat(SUBJECT_LIMIT + 1),
        body: "Draft them.".into(),
    };
    inbox.set_new_message(&draft).unwrap();
    drop(inbox);

    let inbox = UserInbox::open(&path).unwrap();
    assert_eq!(
        inbox.new_message().unwrap().as_ref(),
        Some(&draft),
        "as typed, past a send's limits too"
    );
    inbox.set_new_message(&NewMessageDraft::default()).unwrap();
    assert_eq!(inbox.new_message().unwrap(), None);
}

#[test]
fn an_inbox_from_before_drafts_keeps_its_messages_and_gains_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let mut conn = Connection::open(&path).unwrap();
    let tx = conn.transaction().unwrap();
    devora_sqlite::Migrator {
        steps: &db::MIGRATOR.steps[..4],
    }
    .migrate(&tx, 0)
    .unwrap();
    tx.execute(
        "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at)
         VALUES (?1, 1, 'agent', 'Vitus', 'question', 'What next?', 'Anything?', 5)",
        [DEVORA],
    )
    .unwrap();
    tx.commit().unwrap();
    drop(conn);

    let inbox = UserInbox::open(&path).unwrap();
    assert_eq!(inbox.thread(1).unwrap()[0].subject, "What next?");
    assert!(inbox.drafts().unwrap().is_empty());
    inbox.set_draft(1, "Soon").unwrap();
    assert_eq!(inbox.drafts().unwrap(), [(1, "Soon".to_string())]);
}

#[test]
fn devoras_own_message_is_an_fyi_in_no_agents_conversation() {
    let inbox = UserInbox::in_memory().unwrap();
    let from_devora = |kind| NewMessage {
        sender_kind: SenderKind::Devora,
        sender: "Devora".into(),
        ..from_agent(WORK, "-", "Please report it", kind)
    };
    let thread = inbox.post(from_devora(MessageKind::Fyi)).unwrap();
    let first = &inbox.thread(thread).unwrap()[0];
    assert_eq!(first.sender_kind, SenderKind::Devora);
    assert_eq!(
        first.conversation_agent(),
        None,
        "no agent may read it, nor is told of a reply"
    );
    assert!(inbox.post(from_devora(MessageKind::Question)).is_err());
}

#[test]
fn an_agents_suggestion_is_kept_and_listed_as_one() {
    let inbox = UserInbox::in_memory().unwrap();
    let thread = inbox
        .post(from_agent(
            DEVORA,
            "Bravo",
            "The stash rule",
            MessageKind::Suggestion,
        ))
        .unwrap();
    assert_eq!(
        inbox.thread(thread).unwrap()[0].kind,
        Some(MessageKind::Suggestion)
    );
    let row = &inbox.list(&page(Filter::Inbox)).unwrap()[0];
    assert_eq!(row.kind, Some(MessageKind::Suggestion));
    assert!(row.unread, "a suggestion is a message like any other");
}

/// A version-5 file, as the build before suggestions left it: messages of every sender, a conversation the user
/// started, flags, drafts and a new message, and the newest conversation deleted.
fn version_5_inbox(path: &std::path::Path) -> i64 {
    let mut conn = Connection::open(path).unwrap();
    db::MIGRATOR.build(&mut conn, 5).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO messages (id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient) VALUES
            (1, '{DEVORA}', 1, 'agent', 'Bravo', 'question', 'Which font?', 'SF Mono?', 1, 1, 1, NULL),
            (2, '{DEVORA}', 1, 'user', 'You', NULL, 'Which font?', 'SF Mono.', 2, 1, 1, NULL),
            (3, '{WORK}', 3, 'user', 'You', NULL, 'Hello', 'A question for you.', 3, 1, 0, 'Ada'),
            (4, '{WORK}', 4, 'subscription', 'Subscription #1', 'fyi', 'Nightly', 'Published.', 4, 0, 0, NULL),
            (5, '{WORK}', 5, 'agent', 'Ada', 'fyi', 'Deleted', 'Gone.', 5, 0, 0, NULL);
         DELETE FROM messages WHERE thread = 5;
         INSERT INTO drafts (thread, text, updated_at) VALUES (1, 'A reply in progress', 6);
         INSERT INTO new_message (id, recipient, subject, body, updated_at) VALUES (1, 'Ada', 'Plan', 'Draft body', 7);"
    ))
    .unwrap();
    5
}

#[test]
fn an_inbox_from_before_suggestions_keeps_every_message_draft_and_id_and_takes_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let deleted = version_5_inbox(&path);

    let inbox = UserInbox::open(&path).unwrap();

    let thread = inbox.thread(1).unwrap();
    assert_eq!(
        thread
            .iter()
            .map(|m| (m.id, m.kind, m.body.as_str(), m.read, m.archived))
            .collect::<Vec<_>>(),
        [
            (1, Some(MessageKind::Question), "SF Mono?", true, true),
            (2, None, "SF Mono.", true, true)
        ]
    );
    let started = &inbox.thread(3).unwrap()[0];
    assert_eq!(started.recipient.as_deref(), Some("Ada"));
    assert_eq!(inbox.thread(4).unwrap()[0].sender, "Subscription #1");
    assert_eq!(
        inbox.drafts().unwrap(),
        [(1, "A reply in progress".to_string())]
    );
    assert_eq!(inbox.new_message().unwrap().unwrap().subject, "Plan");

    // The counter goes on from the deleted conversation's id, which never names another.
    let suggestion = inbox
        .post(from_agent(
            WORK,
            "Ada",
            "The stash rule",
            MessageKind::Suggestion,
        ))
        .unwrap();
    assert!(suggestion > deleted, "{suggestion} reused a deleted id");
}

#[test]
fn a_migrated_inbox_has_the_same_messages_table_as_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let migrated = dir.path().join("migrated.db");
    version_5_inbox(&migrated);
    drop(UserInbox::open(&migrated).unwrap());
    let new = dir.path().join("new.db");
    drop(UserInbox::open(&new).unwrap());
    let shape = |path: &std::path::Path| {
        let conn = Connection::open(path).unwrap();
        let rows = |sql: &str| -> Vec<String> {
            let mut statement = conn.prepare(sql).unwrap();
            statement
                .query_map([], |row| {
                    Ok((0..row.as_ref().column_count())
                        .map(|i| format!("{:?}", row.get::<_, rusqlite::types::Value>(i).unwrap()))
                        .collect::<Vec<_>>()
                        .join("|"))
                })
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        (
            rows("PRAGMA table_info(messages)"),
            rows("SELECT name, sql FROM sqlite_master WHERE type = 'index' AND tbl_name = 'messages' ORDER BY name"),
        )
    };
    let (columns, indexes) = shape(&migrated);
    let names = |rows: &[String]| -> Vec<String> {
        rows.iter()
            .map(|row| row.split('|').skip(1).take(5).collect::<Vec<_>>().join("|"))
            .collect()
    };
    assert_eq!(
        names(&columns),
        [
            r#"Text("id")|Text("INTEGER")|Integer(0)|Null|Integer(1)"#,
            r#"Text("profile")|Text("TEXT")|Integer(1)|Null|Integer(0)"#,
            r#"Text("thread")|Text("INTEGER")|Integer(1)|Null|Integer(0)"#,
            r#"Text("sender_kind")|Text("TEXT")|Integer(1)|Null|Integer(0)"#,
            r#"Text("sender")|Text("TEXT")|Integer(1)|Null|Integer(0)"#,
            r#"Text("kind")|Text("TEXT")|Integer(0)|Null|Integer(0)"#,
            r#"Text("subject")|Text("TEXT")|Integer(1)|Null|Integer(0)"#,
            r#"Text("body")|Text("TEXT")|Integer(1)|Null|Integer(0)"#,
            r#"Text("created_at")|Text("INTEGER")|Integer(1)|Null|Integer(0)"#,
            r#"Text("read")|Text("INTEGER")|Integer(1)|Text("0")|Integer(0)"#,
            r#"Text("archived")|Text("INTEGER")|Integer(1)|Text("0")|Integer(0)"#,
            r#"Text("recipient")|Text("TEXT")|Integer(0)|Null|Integer(0)"#,
        ],
        "today's columns, in today's order"
    );
    assert_eq!(
        indexes,
        [
            r#"Text("messages_list")|Text("CREATE INDEX messages_list ON messages (archived, profile, created_at)")"#,
            r#"Text("messages_thread")|Text("CREATE INDEX messages_thread ON messages (thread)")"#,
        ]
    );
    // And a new file, which runs the same steps, agrees.
    assert_eq!(shape(&migrated), shape(&new));

    // The kind's CHECK takes the new kind and still refuses others.
    let conn = Connection::open(&migrated).unwrap();
    let insert = |kind: &str| {
        conn.execute(
            "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at)
             VALUES ('/p', 9, 'agent', 'Ada', ?1, 's', 'b', 9)",
            [kind],
        )
    };
    assert!(insert("suggestion").is_ok());
    assert!(insert("decision").is_err());

    // The recipient's CHECK came along: only the user's message names an agent.
    assert!(conn
        .execute(
            "INSERT INTO messages (profile, thread, sender_kind, sender, kind, subject, body, created_at, recipient)
             VALUES ('/p', 9, 'agent', 'Ada', 'suggestion', 's', 'b', 9, 'Bravo')",
            [],
        )
        .is_err());
}

/// A conversation of the agent's question, the user's reply, and three answers: its thread and its message ids.
fn bookmarkable(inbox: &UserInbox) -> (i64, [i64; 5]) {
    let thread = inbox
        .post(from_agent(DEVORA, "Bravo", "Plan", MessageKind::Question))
        .unwrap();
    let mine = inbox.post(reply(DEVORA, thread, "Go on.")).unwrap();
    let a = inbox
        .post(answer(DEVORA, thread, "Bravo", "Part 1"))
        .unwrap();
    let b = inbox
        .post(answer(DEVORA, thread, "Bravo", "Part 2"))
        .unwrap();
    let c = inbox
        .post(answer(DEVORA, thread, "Bravo", "Part 3"))
        .unwrap();
    inbox.mark_read(thread).unwrap();
    (thread, [thread, mine, a, b, c])
}

fn read_flags(inbox: &UserInbox, thread: i64) -> Vec<bool> {
    inbox
        .thread(thread)
        .unwrap()
        .iter()
        .map(|m| m.read)
        .collect()
}

#[test]
fn marking_new_from_a_message_unreads_it_and_what_follows_and_reads_what_came_before() {
    let inbox = UserInbox::in_memory().unwrap();
    let (thread, [_, _, a, b, _]) = bookmarkable(&inbox);
    assert_eq!(inbox.bookmark(thread).unwrap(), None);

    inbox.mark_new_from(thread, b).unwrap();
    assert_eq!(read_flags(&inbox, thread), [true, true, true, false, false]);
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(b));
    assert_eq!(inbox.counts().unwrap().unread, 1);

    // Back to an earlier message, and on to a later one.
    inbox.mark_new_from(thread, a).unwrap();
    assert_eq!(
        read_flags(&inbox, thread),
        [true, true, false, false, false]
    );
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(a));
    inbox.mark_new_from(thread, b).unwrap();
    assert_eq!(read_flags(&inbox, thread), [true, true, true, false, false]);
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(b));
}

#[test]
fn a_mark_on_the_users_own_message_starts_at_the_next_one_not_theirs() {
    let inbox = UserInbox::in_memory().unwrap();
    let (thread, [_, mine, a, ..]) = bookmarkable(&inbox);

    inbox.mark_new_from(thread, mine).unwrap();

    assert_eq!(
        read_flags(&inbox, thread),
        [true, true, false, false, false]
    );
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(a));
}

#[test]
fn a_bookmark_stays_through_the_agents_messages_and_mark_as_unread_and_goes_when_read() {
    let inbox = UserInbox::in_memory().unwrap();
    let (thread, [_, _, _, b, _]) = bookmarkable(&inbox);
    inbox.mark_new_from(thread, b).unwrap();

    inbox
        .post(answer(DEVORA, thread, "Bravo", "Part 4"))
        .unwrap();
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(b));
    inbox.mark_unread(thread).unwrap();
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(b));

    inbox.mark_read(thread).unwrap();
    assert_eq!(inbox.bookmark(thread).unwrap(), None);
    // Unread again by Mark as Unread alone, it isn't bookmarked.
    inbox.mark_unread(thread).unwrap();
    assert_eq!(inbox.bookmark(thread).unwrap(), None);
}

#[test]
fn a_reply_marks_its_conversation_read_bookmark_included_and_what_follows_it_is_unread() {
    let inbox = UserInbox::in_memory().unwrap();
    let (thread, [_, _, _, b, _]) = bookmarkable(&inbox);
    let (other, [_, _, a, ..]) = bookmarkable(&inbox);
    inbox.mark_new_from(thread, b).unwrap();
    inbox.mark_new_from(other, a).unwrap();

    // A refused reply reads nothing.
    invalid(inbox.post(reply(DEVORA, thread, " ")));
    assert_eq!(inbox.bookmark(thread).unwrap(), Some(b));

    inbox.post(reply(DEVORA, thread, "Thanks.")).unwrap();
    assert!(read_flags(&inbox, thread).iter().all(|read| *read));
    assert_eq!(inbox.bookmark(thread).unwrap(), None);
    assert_eq!(inbox.bookmark(other).unwrap(), Some(a));

    inbox
        .post(answer(DEVORA, thread, "Bravo", "Part 4"))
        .unwrap();
    assert_eq!(
        read_flags(&inbox, thread),
        [true, true, true, true, true, true, false]
    );

    // Unread without a bookmark, as Mark as Unread leaves it.
    inbox.post(reply(DEVORA, thread, "Good.")).unwrap();
    assert!(read_flags(&inbox, thread).iter().all(|read| *read));
}

#[test]
fn a_mark_outside_the_conversation_or_on_only_the_users_messages_is_refused_and_changes_nothing() {
    let inbox = UserInbox::in_memory().unwrap();
    let (thread, [first, ..]) = bookmarkable(&inbox);
    let other = inbox
        .post(from_agent(DEVORA, "Bravo", "Other", MessageKind::Fyi))
        .unwrap();
    let last_mine = inbox.post(reply(DEVORA, thread, "Last word.")).unwrap();
    inbox.mark_read(other).unwrap();

    for (on, message) in [(thread, other), (thread, last_mine), (other, first)] {
        assert!(
            matches!(inbox.mark_new_from(on, message), Err(Error::Invalid(_))),
            "{on}/{message}"
        );
    }
    assert!(matches!(
        inbox.mark_new_from(9999, 9999),
        Err(Error::NoThread(9999))
    ));
    assert!(read_flags(&inbox, thread).iter().all(|read| *read));
    assert_eq!(inbox.bookmark(thread).unwrap(), None);
    assert!(matches!(inbox.bookmark(9999), Err(Error::NoThread(9999))));
}

#[test]
fn deleting_a_conversation_deletes_its_bookmark() {
    let inbox = UserInbox::in_memory().unwrap();
    let (deleted, [.., c]) = bookmarkable(&inbox);
    inbox.mark_new_from(deleted, c).unwrap();
    let (archived, [.., c2]) = bookmarkable(&inbox);
    inbox.mark_new_from(archived, c2).unwrap();
    inbox.set_archived(archived, true).unwrap();

    inbox.delete(deleted).unwrap();
    inbox.delete_archived(None).unwrap();

    let conn = inbox.lock();
    let left: i64 = conn
        .conn
        .query_row("SELECT COUNT(*) FROM bookmarks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn an_inbox_from_before_bookmarks_keeps_its_read_state_and_takes_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("user-inbox.db");
    let mut conn = Connection::open(&path).unwrap();
    db::MIGRATOR.build(&mut conn, 6).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO messages (id, profile, thread, sender_kind, sender, kind, subject, body, created_at, read, archived, recipient) VALUES
            (1, '{DEVORA}', 1, 'agent', 'Bravo', 'suggestion', 'Plan', 'Part 1', 1, 1, 0, NULL),
            (2, '{DEVORA}', 1, 'agent', 'Bravo', 'fyi', 'Plan', 'Part 2', 2, 0, 0, NULL);"
    ))
    .unwrap();
    drop(conn);

    let inbox = UserInbox::open(&path).unwrap();

    assert_eq!(read_flags(&inbox, 1), [true, false]);
    assert_eq!(
        inbox.bookmark(1).unwrap(),
        None,
        "an unread conversation isn't a bookmark"
    );
    inbox.mark_new_from(1, 1).unwrap();
    assert_eq!(inbox.bookmark(1).unwrap(), Some(1));
}

#[test]
fn devoras_keyed_messages_keep_one_conversation_per_key_and_profile() {
    let inbox = UserInbox::in_memory().unwrap();
    let first = inbox
        .post_from_devora_keyed(DEVORA, "artifact:a", "Release checklist", "First.")
        .unwrap();
    let other_profile = inbox
        .post_from_devora_keyed(WORK, "artifact:a", "Release checklist", "Elsewhere.")
        .unwrap();
    let again = inbox
        .post_from_devora_keyed(DEVORA, "artifact:a", "Renamed", "Second.")
        .unwrap();

    let messages = inbox.thread(first).unwrap();
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].id, again);
    assert!(messages
        .iter()
        .all(|message| message.subject == "Release checklist"));
    assert_eq!(messages[1].sender_kind, SenderKind::Devora);
    assert_eq!(messages[1].sender, DEVORA_SENDER);
    assert_eq!(inbox.thread(other_profile).unwrap().len(), 1);

    inbox.delete(first).unwrap();
    let restarted = inbox
        .post_from_devora_keyed(DEVORA, "artifact:a", "Started again", "After.")
        .unwrap();
    assert_ne!(restarted, first);
    assert_eq!(inbox.thread(restarted).unwrap()[0].subject, "Started again");
}
