use super::*;
use crate::test_support;
use devora_core::user_inbox::NewMessage;
use futures_lite::future::block_on;

const PROFILE: &str = "/profiles/devora";

fn post(core: &DevoraCore, subject: &str, kind: MessageKind) -> i64 {
    core.user_inbox()
        .unwrap()
        .post(NewMessage {
            profile: PROFILE.into(),
            thread: None,
            sender_kind: SenderKind::Agent,
            sender: "Bravo".into(),
            kind: Some(kind),
            subject: subject.into(),
            body: format!("{subject}, in full."),
            recipient: None,
        })
        .unwrap()
}

fn page(filter: Filter) -> List {
    List {
        profile: None,
        filter,
        before: None,
        limit: 50,
    }
}

fn unread(core: &DevoraCore) -> u32 {
    core.user_inbox_counts().unwrap().unread
}

#[test]
fn the_conversations_are_read_and_acted_on_through_the_core() {
    let (core, _log) = test_support::core();
    let question = post(&core, "What next?", MessageKind::Question);
    let fyi = post(&core, "Signed off", MessageKind::Fyi);

    let rows = core.user_inbox_list(page(Filter::Inbox)).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.thread).collect::<Vec<_>>(),
        [fyi, question]
    );
    assert_eq!(
        core.user_inbox_thread(question).unwrap()[0].kind,
        Some(MessageKind::Question)
    );
    assert_eq!(unread(&core), 2);

    core.user_inbox_mark_read(question).unwrap();
    assert_eq!(unread(&core), 1);
    core.user_inbox_mark_unread(question).unwrap();
    assert_eq!(unread(&core), 2);
    core.user_inbox_set_archived(fyi, true).unwrap();
    assert_eq!(
        core.user_inbox_list(page(Filter::Archived)).unwrap()[0].thread,
        fyi
    );
    assert_eq!(
        core.user_inbox_delete_archived(Some(PROFILE.into()))
            .unwrap(),
        1
    );
    core.user_inbox_delete(question).unwrap();

    assert!(core.user_inbox_list(page(Filter::All)).unwrap().is_empty());
    let error = core.user_inbox_thread(question).unwrap_err();
    assert!(error.to_string().contains("no conversation"), "{error}");
}

#[test]
fn a_subscriber_hears_the_counts_then_every_change() {
    let (core, _log) = test_support::core();
    let events = core.subscribe_user_inbox().unwrap();
    let counts = |n: u32| UserInboxEvent::Changed {
        counts: Counts {
            unread: n,
            by_profile: if n == 0 {
                vec![]
            } else {
                vec![ProfileCount {
                    profile: PROFILE.into(),
                    unread: n,
                }]
            },
        },
    };
    assert_eq!(block_on(events.next_batch(10)).unwrap(), [counts(0)]);

    let thread = post(&core, "What next?", MessageKind::Question);
    core.user_inbox_mark_read(thread).unwrap();

    assert_eq!(
        block_on(events.next_batch(10)).unwrap(),
        [counts(1), counts(0)]
    );
    events.close().unwrap();
    assert!(block_on(events.next_batch(10)).unwrap().is_empty());
}

#[test]
fn with_a_state_file_the_inbox_is_its_neighbour() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("Devora Sapphire").join("state.db");
    let core = DevoraCore::new(
        Some("/nonexistent/config.json".into()),
        Some(state.to_string_lossy().into_owned()),
        crate::log::test_log(),
    )
    .unwrap();

    let thread = post(&core, "Kept", MessageKind::Fyi);

    let beside =
        UserInbox::open(&dir.path().join("Devora Sapphire").join("user-inbox.db")).unwrap();
    assert_eq!(beside.thread(thread).unwrap()[0].subject, "Kept");
}

#[test]
fn an_inbox_that_cant_be_opened_is_reported_left_as_it_is_and_refuses_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("user-inbox.db");
    std::fs::write(&file, "not a database").unwrap();
    let log = crate::log::test_log();
    let errors = log.errors().unwrap();

    let core = DevoraCore::new(
        Some("/nonexistent/config.json".into()),
        Some(dir.path().join("state.db").to_string_lossy().into_owned()),
        log,
    )
    .expect("the app starts all the same");

    let reported = block_on(errors.next_batch(10)).unwrap();
    assert!(
        reported
            .iter()
            .any(|e| e.contains("couldn't be opened") && e.contains("agents can't message you")),
        "{reported:?}"
    );
    let refusals = [
        core.subscribe_user_inbox().err(),
        core.user_inbox_list(page(Filter::Inbox)).err(),
        core.user_inbox_thread(1).err(),
        core.user_inbox_counts().err(),
        core.user_inbox_mark_read(1).err(),
        core.user_inbox_mark_unread(1).err(),
        core.user_inbox_set_archived(1, true).err(),
        core.user_inbox_delete(1).err(),
        core.user_inbox_delete_archived(None).err(),
        core.user_inbox_set_draft(1, "Hi".into()).err(),
        core.user_inbox_clear_draft_if(1, "Hi".into()).err(),
        core.user_inbox_drafts().err(),
        core.user_inbox_set_new_message(NewMessageDraft::default())
            .err(),
        core.user_inbox_new_message().err(),
    ];
    for refusal in refusals {
        let reason = refusal.expect("refused").to_string();
        assert!(
            reason.contains("user-inbox.db couldn't be opened"),
            "{reason}"
        );
    }
    assert!(
        core.user_inbox().is_err(),
        "nothing is kept anywhere, not even in memory"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "not a database");
}

#[test]
fn the_drafts_and_the_new_message_outlive_the_core() {
    let dir = tempfile::tempdir().unwrap();
    let state = Some(dir.path().join("state.db").to_string_lossy().into_owned());
    let core = DevoraCore::new(
        Some("/nonexistent/config.json".into()),
        state.clone(),
        crate::log::test_log(),
    )
    .unwrap();
    let thread = post(&core, "Review", MessageKind::Question);
    core.user_inbox_set_draft(thread, "Looks good".into())
        .unwrap();
    let draft = NewMessageDraft {
        to: "Echo".into(),
        subject: "Notes".into(),
        body: "Draft them.".into(),
    };
    core.user_inbox_set_new_message(draft.clone()).unwrap();
    drop(core);

    let core = DevoraCore::new(
        Some("/nonexistent/config.json".into()),
        state,
        crate::log::test_log(),
    )
    .unwrap();
    let drafts = core.user_inbox_drafts().unwrap();
    assert_eq!(
        drafts
            .iter()
            .map(|d| (d.thread, d.text.as_str()))
            .collect::<Vec<_>>(),
        [(thread, "Looks good")]
    );
    assert_eq!(core.user_inbox_new_message().unwrap(), Some(draft));
    assert!(core
        .user_inbox_clear_draft_if(thread, "Looks good".into())
        .unwrap());
    core.user_inbox_delete(thread).unwrap();
    assert!(core.user_inbox_drafts().unwrap().is_empty());
}
