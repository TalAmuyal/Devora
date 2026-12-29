use super::*;
use crate::test_support::{profile, Profile};
use devora_core::state::Command;
use futures_lite::future::{block_on, poll_once};
use serde_json::json;
use std::fs;
use std::sync::mpsc;
use std::time::Duration;

/// How long a test waits for the agent to do what it expects (an event, a report, a file). Generous: the whole binary on
/// the efficiency cores alone (`taskpolicy -c background`, as a busy runner gets) took up to 18.6 s between two chat
/// events, each test launching fake CLIs and their scripts beside the others, and a deadline costs time only when the test
/// fails anyway.
const WAIT: Duration = Duration::from_secs(60);

/// Held by the Global Pause, as the chat shows it.
fn is_held(chat: &Chat) -> bool {
    matches!(chat.pause, AgentPause::Held { .. })
}

/// Held, with Keep paused chosen.
fn is_kept(chat: &Chat) -> bool {
    matches!(
        chat.pause,
        AgentPause::Held {
            keep_paused: true,
            ..
        }
    )
}

/// Whether the pause widget shows a pause on its way.
fn requested(chat: &Chat) -> bool {
    pause_view(chat.pause.clone(), chat.phase.clone()).pause_requested
}

struct Fixture {
    profile: Profile,
    core: Arc<DevoraCore>,
    /// The log of the core the fixture started with, whose reported errors a UI shows on banners.
    log: Arc<crate::log::AppLog>,
    /// The directory holding the agents' `claude` (the fake CLI), first on their PATH.
    bin: String,
    config: String,
    /// The context window the fake reports (`DEVORA_FAKE_CONTEXT_WINDOW`), when a test sets one.
    context_window: std::sync::Mutex<Option<String>>,
    /// The file of models the fake lists beside its recording's (`DEVORA_FAKE_MODELS`), when a test sets one.
    extra_models: std::sync::Mutex<Option<String>>,
}

impl Fixture {
    fn new(persistent: bool) -> Self {
        let profile = profile(None);
        fs::write(profile.path.join("config.json"), r#"{"claude":{"default-model":"sonnet","effort":"high","sonnet-model":"profile-sonnet"}}"#).unwrap();
        let config = profile.root.path().join("global.json");
        fs::write(
            &config,
            r#"{"claude":{"default-model":"haiku","effort":"low"}}"#,
        )
        .unwrap();
        let bin = profile.root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        let program = bin.join("claude");
        let source = include_str!("../../../devora-agent/tests/support/fake_cli.py")
            .split_once('\n')
            .unwrap()
            .1;
        devora_test_programs::write_python_program(&program, source);
        let log = crate::log::test_log();
        let state = persistent.then(|| {
            profile
                .root
                .path()
                .join("state.db")
                .to_string_lossy()
                .into_owned()
        });
        let core = DevoraCore::new(
            Some(config.to_string_lossy().into_owned()),
            state,
            log.clone(),
        )
        .unwrap();
        Self {
            profile,
            core,
            log,
            bin: bin.to_string_lossy().into_owned(),
            config: config.to_string_lossy().into_owned(),
            context_window: Default::default(),
            extra_models: Default::default(),
        }
    }

    /// Puts the profile's agents over their threshold after any turn: the lowest threshold, 10%, with the fake
    /// reporting a 100,000-token window, which its recorded turn fills about 18% of.
    fn compact_after_any_turn(&self) {
        let config = self.profile.path.join("config.json");
        let mut profile: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        profile["agent"] = serde_json::json!({"compact-threshold": 10});
        fs::write(config, profile.to_string()).unwrap();
        *self.context_window.lock().unwrap() = Some("100000".into());
    }

    /// Has the fake CLI list the models with these IDs too, as a gateway lists its own: each under its ID, unnamed.
    fn offer_models(&self, ids: &[&str]) {
        let listed: Vec<serde_json::Value> = ids
            .iter()
            .map(|id| serde_json::json!({"value": id, "resolvedModel": id, "displayName": id}))
            .collect();
        let file = self.profile.root.path().join("extra-models.json");
        fs::write(&file, serde_json::Value::from(listed).to_string()).unwrap();
        *self.extra_models.lock().unwrap() = Some(file.to_string_lossy().into_owned());
    }

    /// Sets the models the User Defaults describe (`claude.models`), keeping the rest of the file.
    fn describe_models(&self, models: serde_json::Value) {
        let mut global: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&self.config).unwrap()).unwrap();
        global["claude"]["models"] = models;
        fs::write(&self.config, global.to_string()).unwrap();
    }

    fn launch(&self) -> AgentLaunch {
        let mut launch = self.base_launch();
        if let Some(window) = self.context_window.lock().unwrap().clone() {
            launch
                .environment
                .insert("DEVORA_FAKE_CONTEXT_WINDOW".into(), window);
        }
        if let Some(models) = self.extra_models.lock().unwrap().clone() {
            launch
                .environment
                .insert("DEVORA_FAKE_MODELS".into(), models);
        }
        launch
    }

    fn base_launch(&self) -> AgentLaunch {
        AgentLaunch {
            plugins: vec![],
            settings_json: r#"{"env":{"HOST_ONLY":"kept"}}"#.into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            environment: HashMap::from([
                (
                    "PATH".into(),
                    format!("{}:{}", self.bin, std::env::var("PATH").unwrap()),
                ),
                (
                    "DEVORA_FAKE_FIXTURES".into(),
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../devora-agent/tests/fixtures/claude-2.1.312")
                        .to_string_lossy()
                        .into_owned(),
                ),
                // Notifications go out a moment after the latest, not half a minute.
                ("DEVORA_TEST_MODE".into(), "1".into()),
                ("DEVORA_TEST_NOTIFICATION_QUIET_MS".into(), "50".into()),
                // Where a test cues the fake's own turns (`OWN_TURNS`).
                (
                    "DEVORA_FAKE_OWN_TURNS".into(),
                    self.own_turns().to_string_lossy().into_owned(),
                ),
                (
                    "DEVORA_FAKE_REPORT".into(),
                    self.profile
                        .root
                        .path()
                        .join("report.jsonl")
                        .to_string_lossy()
                        .into_owned(),
                ),
            ]),
        }
    }

    fn own_turns(&self) -> std::path::PathBuf {
        let cues = self.profile.root.path().join("own-turns");
        fs::create_dir_all(&cues).unwrap();
        cues
    }

    /// Cues the fake CLI to start a turn of its own (`start`) or end it (`end`).
    fn cue(&self, name: &str) {
        fs::write(self.own_turns().join(name), "").unwrap();
    }

    fn create(&self, name: &str) {
        self.create_form(AgentCreationForm {
            name: name.into(),
            repos: vec![],
            inputs: HashMap::new(),
            keep_coding_instructions: true,
            model: None,
            github_identity: None,
            intro_entry: None,
            sections: vec![],
            template: None,
        });
    }

    fn create_form(&self, form: AgentCreationForm) {
        let creation = self
            .core
            .create_agent_space(self.profile.path_string(), form)
            .unwrap();
        loop {
            let batch = block_on(creation.events.next_batch(100)).unwrap();
            assert!(!batch.is_empty());
            if batch
                .iter()
                .any(|e| matches!(e, CreationEvent::Done { .. }))
            {
                break;
            }
            assert!(
                !batch
                    .iter()
                    .any(|e| matches!(e, CreationEvent::Failed { .. } | CreationEvent::Cancelled)),
                "{batch:?}"
            );
        }
    }

    fn open(&self, name: &str) -> u64 {
        block_on(
            self.core
                .open_with(self.profile.path_string(), name.into(), self.launch()),
        )
        .unwrap()
    }

    fn wait(
        &self,
        events: &Arc<ChatSubscription>,
        mut predicate: impl FnMut(&Chat) -> bool,
    ) -> Chat {
        loop {
            if let Some(chat) = self
                .core
                .state
                .chat_snapshot()
                .into_iter()
                .find(|c| predicate(c))
            {
                return chat;
            }
            let subscription = events.clone();
            let (sent, receive) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let _ = sent.send(block_on(subscription.next_batch(100)));
            });
            let received = receive.recv_timeout(WAIT);
            if received.is_err() {
                events.close().unwrap();
            }
            worker.join().unwrap();
            assert!(
                !received.expect("chat event timed out").unwrap().is_empty(),
                "chat feed closed"
            );
        }
    }
}

/// Opens and restores with a launch the test makes, in place of the login shell's.
impl DevoraCore {
    async fn open_with(
        &self,
        profile_path: String,
        name: String,
        launch: AgentLaunch,
    ) -> Result<u64, CoreError> {
        let context = self.launch_context(launch)?;
        Ok(self
            .agents
            .open(Path::new(&profile_path), &name, context)
            .await?)
    }

    async fn restore_launched(&self, launch: AgentLaunch) -> Result<(), CoreError> {
        self.restore_with(self.launch_context(launch)?.into()).await
    }

    fn launch_context(&self, launch: AgentLaunch) -> Result<LaunchContext, CoreError> {
        launch.context(
            self.config_path.clone(),
            self.keychain.clone(),
            self.agent_messages(),
            self.agent_artifacts(),
        )
    }
}

/// A launch being read, as from a slow login shell: `answer` ends the read. Dropped, the read never ends.
struct SlowLaunch {
    launch: agents::Launch,
    answer: tokio::sync::oneshot::Sender<Result<LaunchContext, String>>,
}

impl Fixture {
    fn slow_launch(&self) -> SlowLaunch {
        let (answer, answered) = tokio::sync::oneshot::channel();
        let launch = self.core.agents.launch(async move {
            match answered.await {
                Ok(read) => read,
                Err(_) => std::future::pending().await,
            }
        });
        SlowLaunch { launch, answer }
    }

    fn open_slowly(&self, name: &str) -> (u64, SlowLaunch) {
        let slow = self.slow_launch();
        let tab = block_on(self.core.agents.open(
            Path::new(&self.profile.path_string()),
            name,
            slow.launch.clone(),
        ))
        .unwrap();
        (tab, slow)
    }

    fn agent_tabs(&self) -> Vec<u64> {
        let snapshot = self.core.snapshot().unwrap();
        snapshot.window.tabs.iter().map(|tab| tab.id).collect()
    }
}

impl Fixture {
    /// Quits and relaunches on the same app state, as a restart does; restore the agents with `restore_launched`.
    fn relaunch(&mut self) {
        let log = crate::log::test_log();
        let old = std::mem::replace(
            &mut self.core,
            DevoraCore::new(Some(self.config.clone()), None, log.clone()).unwrap(),
        );
        drop(old);
        self.core = DevoraCore::new(
            Some(self.config.clone()),
            Some(
                self.profile
                    .root
                    .path()
                    .join("state.db")
                    .to_string_lossy()
                    .into_owned(),
            ),
            log,
        )
        .unwrap();
    }

    /// How many agents the fake Claude CLI has launched: not whether it ran at all, since a lookup of the models may run
    /// it at any time, a held agent's included (no report yet is none).
    fn launches(&self) -> usize {
        if !self.report_path().exists() {
            return 0;
        }
        self.report()
            .iter()
            .filter(|entry| is_agent_start(entry))
            .count()
    }

    fn report_path(&self) -> std::path::PathBuf {
        self.profile.root.path().join("report.jsonl")
    }

    /// What the fake Claude CLI has reported, in order.
    fn report(&self) -> Vec<serde_json::Value> {
        devora_test_programs::fake_cli_report(&self.report_path())
    }

    /// Waits until the published running agents satisfy `predicate`, as `wait` does for a chat.
    fn wait_running(
        &self,
        events: &Arc<ChatSubscription>,
        mut predicate: impl FnMut(&RunningAgents) -> bool,
    ) -> RunningAgents {
        loop {
            let running = self.core.state.running_agents();
            if predicate(&running) {
                return running;
            }
            let subscription = events.clone();
            let (sent, receive) = mpsc::channel();
            let worker = std::thread::spawn(move || {
                let _ = sent.send(block_on(subscription.next_batch(100)));
            });
            let received = receive.recv_timeout(WAIT);
            if received.is_err() {
                events.close().unwrap();
            }
            worker.join().unwrap();
            assert!(
                !received
                    .expect("running agents timed out")
                    .unwrap()
                    .is_empty(),
                "chat feed closed"
            );
        }
    }
}

/// Whether a fake CLI report line is an agent's launch: not a lookup of the models Claude Code offers, which runs the
/// same CLI with no session (`--no-session-persistence`), and which showing an agent's effort may start.
fn is_agent_start(entry: &serde_json::Value) -> bool {
    entry["kind"] == "start"
        && !entry["args"]
            .as_array()
            .is_some_and(|args| args.iter().any(|arg| arg == "--no-session-persistence"))
}

fn activities(running: &RunningAgents) -> Vec<(String, AgentActivity)> {
    let mut activities: Vec<_> = running
        .running
        .iter()
        .map(|agent| (agent.name.clone(), agent.activity.clone()))
        .collect();
    activities.sort_by(|a, b| a.0.cmp(&b.0));
    activities
}

fn has_message(chat: &Chat, kind: &str) -> bool {
    chat.items.iter().any(|item| match &item.content {
        TranscriptContent::System {
            kind: SystemKind::Result,
            ..
        } => kind == "result",
        TranscriptContent::Assistant { .. } => kind == "assistant",
        TranscriptContent::Unknown { json } => {
            serde_json::from_str::<serde_json::Value>(json).unwrap()["type"] == kind
        }
        _ => false,
    })
}

#[test]
fn live_facade_owns_session_without_subscribers_and_closes_before_pause_finishes() {
    let f = Fixture::new(false);
    f.create("Delta");
    let tab = f.open("Delta");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let (first, second) = block_on(futures_lite::future::zip(
        f.core
            .open_with(f.profile.path_string(), "Delta".into(), f.launch()),
        f.core
            .open_with(f.profile.path_string(), "Delta".into(), f.launch()),
    ));
    assert_eq!(first.unwrap(), tab);
    assert_eq!(second.unwrap(), tab);
    events.close().unwrap();
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "ignore-interrupt".into()),
    )
    .unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    f.wait(&events, |c| has_message(c, "fake_stream_ready"));
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    assert!(f.core.snapshot().unwrap().window.tabs.is_empty());
    assert!(f.core.state.chat_snapshot().is_empty());
    assert!(block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Delta".into())
    )
    .is_err());
    let mut reopen =
        std::pin::pin!(f
            .core
            .open_with(f.profile.path_string(), "Delta".into(), f.launch()));
    assert!(
        block_on(poll_once(reopen.as_mut())).is_none(),
        "reopen must wait for the pausing owner"
    );
    let next_tab = block_on(reopen).unwrap();
    let next = f.wait(&events, |c| {
        c.tab == next_tab && c.phase == ChatPhase::Running
    });
    assert!(next.items.iter().any(|item| matches!(&item.content, TranscriptContent::User { text, .. } if text == "ignore-interrupt")));
    assert!(next.items.iter().any(|item| matches!(
        item.content,
        TranscriptContent::System {
            kind: SystemKind::UnfinishedFirstPrompt,
            ..
        }
    )));
    let saved =
        block_on(
            f.core
                .agent_history_before(f.profile.path_string(), "Delta".into(), None, 500),
        )
        .unwrap();
    assert_eq!(saved, next.items);
    let tail =
        block_on(
            f.core
                .agent_history_before(f.profile.path_string(), "Delta".into(), None, 2),
        )
        .unwrap();
    assert_eq!(tail, saved[saved.len() - 2..]);
    let older = block_on(f.core.agent_history_before(
        f.profile.path_string(),
        "Delta".into(),
        Some(tail[0].sequence),
        500,
    ))
    .unwrap();
    assert_eq!(older, saved[..saved.len() - 2]);

    assert_ne!(next.session_id, chat.session_id);
    assert_ne!(next.generation, chat.generation);
    assert!(block_on(
        f.core
            .send_agent_turn(next_tab, chat.generation, "old".into())
    )
    .is_err());
    block_on(
        f.core
            .send_agent_turn(next_tab, next.generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| !c.questions.is_empty());
    assert!(block_on(f.core.answer_agent_permission(
        next_tab,
        chat.generation,
        "question".into(),
        PermissionAnswer::Allow
    ))
    .is_err());
    {
        let mut answer = std::pin::pin!(f.core.answer_agent_permission(
            next_tab,
            next.generation,
            "question".into(),
            PermissionAnswer::AllowWithSuggestedRule,
        ));
        let _ = block_on(poll_once(answer.as_mut()));
        // Cancellation of the caller's wait must still retire the answered card.
    }
    f.wait(&events, |c| {
        c.questions.is_empty() && has_message(c, "result")
    });
    f.core
        .pause_agent_after_turn(next_tab, next.generation)
        .unwrap();
    f.wait(&events, |c| c.phase == ChatPhase::Paused);
    let resumed_tab = f.open("Delta");
    let resumed = f.wait(&events, |c| {
        c.tab == resumed_tab && c.phase == ChatPhase::Running
    });
    assert_eq!(resumed.session_id, next.session_id);
    f.core
        .dispatch(Command::CloseSession { tab: resumed_tab })
        .unwrap();
    block_on(f.core.shutdown_agents()).unwrap();
    // Shutdown waits for OS ownership release, independently of observation.
    let space = devora_core::agents::Agents::new(
        Arc::new(devora_core::state::Store::new()),
        Arc::new(devora_core::log::Log::open(&f.profile.root.path().join("other.log")).unwrap()),
    )
    .unwrap();
    block_on(space.delete(&f.profile.path, "Delta")).unwrap();
}

#[test]
fn permissions_interrupt_recovery_and_owning_profile_are_projected() {
    let f = Fixture::new(false);
    f.create("Bravo");
    let tab = f.open("Bravo");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "cancel-permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.questions.is_empty() && has_message(c, "result")
    });
    assert!(block_on(f.core.answer_agent_permission(
        tab,
        chat.generation,
        "question".into(),
        PermissionAnswer::Allow
    ))
    .is_err());
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "stream".into()),
    )
    .unwrap();
    f.wait(&events, |c| has_message(c, "fake_stream_ready"));
    block_on(f.core.interrupt_agent(tab, chat.generation)).unwrap();
    f.wait(&events, |c| {
        !c.turn_running
            && c.items.iter().any(|i| {
                matches!(
                    i.content,
                    TranscriptContent::System {
                        kind: SystemKind::Interruption,
                        ..
                    }
                )
            })
    });
    block_on(f.core.send_agent_turn(tab, chat.generation, "crash".into())).unwrap();
    let recovered = f.wait(&events, |c| {
        c.phase == ChatPhase::Running && c.generation != chat.generation
    });
    assert_eq!(
        recovered.session_id, chat.session_id,
        "completed conversation resumes"
    );
    assert!(block_on(f.core.send_agent_turn(tab, chat.generation, "stale".into())).is_err());
    let starts: Vec<serde_json::Value> = f
        .report()
        .into_iter()
        .filter(|v: &serde_json::Value| is_agent_start(v))
        .collect();
    let args = starts[0]["args"].as_array().unwrap();
    assert_eq!(
        args[args.iter().position(|v| v == "--model").unwrap() + 1],
        "sonnet"
    );
    let settings: serde_json::Value = serde_json::from_str(
        args[args.iter().position(|v| v == "--settings").unwrap() + 1]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        settings["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "profile-sonnet"
    );
    assert_eq!(settings["env"]["HOST_ONLY"], "kept");
    assert_eq!(
        starts[0]["cwd"],
        f.profile
            .path
            .join("agent-spaces/Bravo")
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .as_ref()
    );
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_setter_refuses_a_stale_generation_and_says_when_the_agents_shut_down() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Setter");
    let tab = f.open("Setter");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let stale = chat.generation + 1;
    // One setter of each kind: the model, whatever the runtime is doing; Stop, which needs the runtime.
    let model = block_on(f.core.set_agent_model(tab, stale, "opus".into())).unwrap_err();
    assert!(
        model.to_string().contains("agent generation is stale"),
        "{model}"
    );
    let interrupt = block_on(f.core.interrupt_agent(tab, stale)).unwrap_err();
    assert!(
        interrupt
            .to_string()
            .contains("agent generation is stale or pausing"),
        "{interrupt}"
    );
    block_on(f.core.shutdown_agents()).unwrap();
    for refused in [
        block_on(f.core.set_agent_model(tab, chat.generation, "opus".into())).unwrap_err(),
        block_on(f.core.interrupt_agent(tab, chat.generation)).unwrap_err(),
    ] {
        assert!(
            refused.to_string().contains("agents are shutting down"),
            "{refused}"
        );
    }
}

#[test]
fn a_prompt_joins_the_agents_own_turn_and_waits_for_the_users() {
    let f = Fixture::new(false);
    f.create("Own");
    let tab = f.open("Own");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.phase == ChatPhase::Running);
    f.cue("start");
    f.wait(&events, |c| c.turn_running && c.agent_turn);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "stream".into()),
    )
    .unwrap();
    let joined = f.wait(&events, |c| has_message(c, "fake_stream_ready"));
    assert!(
        joined.turn_running && !joined.agent_turn,
        "the turn is the user's now"
    );
    assert!(
        block_on(
            f.core
                .send_agent_turn(tab, chat.generation, "another".into())
        )
        .is_err(),
        "a turn the user sent takes no second prompt"
    );
    block_on(f.core.interrupt_agent(tab, chat.generation)).unwrap();
    f.wait(&events, |c| !c.turn_running);
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn persisted_tabs_restore_the_typed_transcript_and_missing_spaces_fail_on_their_tab() {
    let mut f = Fixture::new(true);
    f.create("Restored");
    let tab = f.open("Restored");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(&events, |c| has_message(c, "result"));
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    let log = crate::log::test_log();
    let old = std::mem::replace(
        &mut f.core,
        DevoraCore::new(Some(f.config.clone()), None, log.clone()).unwrap(),
    );
    drop(old);
    f.core = DevoraCore::new(
        Some(f.config.clone()),
        Some(
            f.profile
                .root
                .path()
                .join("state.db")
                .to_string_lossy()
                .into_owned(),
        ),
        log,
    )
    .unwrap();
    assert_eq!(f.core.snapshot().unwrap().window.tabs[0].id, tab);
    assert!(f.core.state.chat_snapshot().is_empty());
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    let restored = f.wait(&events, |c| c.phase == ChatPhase::Running);
    assert_eq!(restored.session_id, chat.session_id);
    assert!(has_message(&restored, "assistant"));
    let failed = f.open("Missing");
    f.wait(&events, |c| c.tab == failed && c.phase == ChatPhase::Failed);
    assert!(f
        .core
        .snapshot()
        .unwrap()
        .window
        .tabs
        .iter()
        .any(|t| t.id == failed));
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn creation_progress_cancel_failure_and_invalid_listing_use_the_facade() {
    let f = Fixture::new(false);
    fs::write(
        f.profile.path.join("config.json"),
        r#"{"prepare-command":"printf 'barrier-ready\n'; sleep 120"}"#,
    )
    .unwrap();
    let creation = f
        .core
        .create_agent_space(
            f.profile.path_string(),
            AgentCreationForm {
                name: "Cancelled".into(),
                repos: vec![f.profile.repo.to_string_lossy().into_owned()],
                inputs: HashMap::new(),
                keep_coding_instructions: true,
                model: None,
                github_identity: None,
                intro_entry: None,
                sections: vec![],
                template: None,
            },
        )
        .unwrap();
    let mut cancelled = false;
    loop {
        let batch = block_on(creation.events.next_batch(100)).unwrap();
        assert!(!batch.is_empty());
        for event in batch {
            match event {
                CreationEvent::Log { line } if line == "barrier-ready" => {
                    f.core.cancel_agent_creation(creation.id).unwrap()
                }
                CreationEvent::Cancelled => cancelled = true,
                CreationEvent::Failed { message } => panic!("{message}"),
                _ => {}
            }
        }
        if cancelled {
            break;
        }
    }
    assert!(!f.profile.path.join("agent-spaces/Cancelled").exists());
    let failed = f
        .core
        .create_agent_space(
            f.profile.path_string(),
            AgentCreationForm {
                name: "../bad".into(),
                repos: vec![],
                inputs: HashMap::new(),
                keep_coding_instructions: true,
                model: None,
                github_identity: None,
                intro_entry: None,
                sections: vec![],
                template: None,
            },
        )
        .unwrap();
    assert!(block_on(failed.events.next_batch(100))
        .unwrap()
        .iter()
        .any(|e| matches!(e, CreationEvent::Failed { .. })));
    fs::create_dir(f.profile.path.join("agent-spaces/Incomplete")).unwrap();
    let list = f.core.list_agent_spaces(f.profile.path_string()).unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].error.is_some());
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Incomplete".into()),
    )
    .unwrap();
}

#[test]
fn deferred_pause_finishes_the_turn_keeps_permissions_and_rejects_new_sends() {
    let f = Fixture::new(false);
    f.compact_after_any_turn();
    f.create("Pause");
    let tab = f.open("Pause");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.phase == ChatPhase::Running);
    assert!(f
        .core
        .pause_agent_after_turn(tab, chat.generation + 1)
        .is_err());
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "permission".into()),
    )
    .unwrap();
    let waiting = f.wait(&events, |c| !c.questions.is_empty());
    assert!(waiting.questions[0]
        .suggested_rules_json
        .as_deref()
        .unwrap()
        .contains("destination"));
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    // Repeated clicks must not replace the actor's pending completion sender.
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    let pending = f.core.state.chat_snapshot().remove(0);
    assert!(pending.pause == AgentPause::ByUser && pending.turn_running);
    assert_eq!(pending.questions.len(), 1);
    assert!(block_on(f.core.send_agent_turn(tab, chat.generation, "later".into())).is_err());
    block_on(f.core.answer_agent_permission(
        tab,
        chat.generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    let paused = f.wait(&events, |c| c.phase == ChatPhase::Paused);
    assert!(has_message(&paused, "result"));
    assert!(!requested(&paused));
    assert_eq!(paused.context.unwrap().threshold_percent, 10);
    assert!(!paused.items.iter().any(|item| matches!(
        item.content,
        TranscriptContent::System {
            kind: SystemKind::Compaction,
            ..
        }
    )));
    let prompts: Vec<serde_json::Value> = f
        .report()
        .into_iter()
        .filter(|record| record["kind"] == "user")
        .collect();
    assert_eq!(
        prompts.len(),
        1,
        "a pending Pause must win over compaction: {prompts:?}"
    );
    assert_eq!(f.open("Pause"), tab);
    let resumed = f.wait(&events, |c| c.phase == ChatPhase::Running);
    assert_eq!(resumed.session_id, paused.session_id);
    f.core
        .pause_agent_after_turn(tab, resumed.generation)
        .unwrap();
    f.wait(&events, |c| c.phase == ChatPhase::Paused);
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn accepted_turn_clears_its_draft_even_when_the_callers_wait_is_cancelled() {
    let f = Fixture::new(false);
    f.create("Draft");
    let tab = f.open("Draft");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.phase == ChatPhase::Running);
    let profile = fs::canonicalize(&f.profile.path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    f.core
        .dispatch(Command::SetAgentDraft {
            profile_path: profile,
            name: "Draft".into(),
            text: "submitted".into(),
        })
        .unwrap();
    {
        let mut turn =
            std::pin::pin!(f
                .core
                .send_agent_turn(tab, chat.generation, "submitted".into()));
        let _ = block_on(poll_once(turn.as_mut()));
    }
    let deadline = std::time::Instant::now() + WAIT;
    while !f.core.snapshot().unwrap().agent_views[0].draft.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "cancelled caller abandoned draft acknowledgement"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn deletion_retry_finishes_presentation_cleanup_after_the_directory_is_gone() {
    let f = Fixture::new(false);
    f.create("Deleted");
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Deleted".into()),
    )
    .unwrap();
    // This is the state left if filesystem deletion succeeded but its following
    // state transaction failed. Retrying must complete that remaining stage.
    let profile = fs::canonicalize(&f.profile.path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    f.core
        .dispatch(Command::SetAgentDraft {
            profile_path: profile,
            name: "Deleted".into(),
            text: "old draft".into(),
        })
        .unwrap();
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Deleted".into()),
    )
    .unwrap();
    assert!(f.core.snapshot().unwrap().agent_views.is_empty());
}

#[test]
fn global_pause_keep_choice_is_reversible_and_release_during_a_turn_honors_it() {
    for keep in [false, true] {
        let f = Fixture::new(false);
        let events = f.core.subscribe_agent_chats().unwrap();
        f.create("Choice");
        let tab = f.open("Choice");
        let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
        let generation = chat.generation;
        block_on(f.core.send_agent_turn(tab, generation, "permission".into())).unwrap();
        f.wait(&events, |c| c.tab == tab && !c.questions.is_empty());
        f.core
            .dispatch(Command::SetGlobalPaused { paused: true })
            .unwrap();
        f.wait(&events, |c| c.tab == tab && is_held(c));
        for choice in [true, false, true, keep, keep] {
            block_on(f.core.set_agent_keep_paused(tab, generation, choice)).unwrap();
            let chat = f
                .core
                .state
                .chat_snapshot()
                .into_iter()
                .find(|c| c.tab == tab)
                .unwrap();
            assert!(is_held(&chat));
            assert_eq!(is_kept(&chat), choice);
            assert_eq!(chat.phase, ChatPhase::Running);
        }
        assert!(block_on(f.core.set_agent_keep_paused(tab, generation + 1, !keep)).is_err());
        f.core
            .dispatch(Command::SetGlobalPaused { paused: false })
            .unwrap();
        assert!(block_on(f.core.set_agent_keep_paused(tab, generation, !keep)).is_err());
        let mut resume = keep.then(|| {
            Box::pin(
                f.core
                    .open_with(f.profile.path_string(), "Choice".into(), f.launch()),
            )
        });
        if let Some(resume) = resume.as_mut() {
            assert!(
                block_on(poll_once(resume.as_mut())).is_none(),
                "Resume must wait for the kept owner's graceful stop"
            );
        }
        block_on(f.core.answer_agent_permission(
            tab,
            generation,
            "question".into(),
            PermissionAnswer::Allow,
        ))
        .unwrap();
        f.wait(&events, |c| {
            c.tab == tab
                && has_message(c, "result")
                && c.phase
                    == if keep {
                        ChatPhase::Paused
                    } else {
                        ChatPhase::Running
                    }
        });
        assert_eq!(f.launches(), 1);
        if let Some(resume) = resume {
            assert_eq!(block_on(resume).unwrap(), tab);
            f.wait(&events, |c| {
                c.tab == tab && c.phase == ChatPhase::Running && c.generation > generation
            });
        }
        f.core.dispatch(Command::CloseSession { tab }).unwrap();
        assert!(block_on(f.core.set_agent_keep_paused(tab, generation, true)).is_err());
        block_on(f.core.shutdown_agents()).unwrap();
    }
}

#[test]
fn global_pause_keep_choice_can_change_after_drain_and_before_any_launch() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.create("Held");
    let tab = f.open("Held");
    let chat = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    for keep in [true, false, true, false] {
        block_on(f.core.set_agent_keep_paused(tab, chat.generation, keep)).unwrap();
    }
    assert_eq!(f.launches(), 0);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let held = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    for keep in [true, false, true] {
        block_on(f.core.set_agent_keep_paused(tab, held.generation, keep)).unwrap();
    }
    block_on(f.core.shutdown_agents()).unwrap();
    assert!(block_on(f.core.set_agent_keep_paused(tab, held.generation, false)).is_err());
}

#[test]
fn global_pause_keep_choice_restores_before_launch_and_close_wins_over_changes() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.create("RestoreChoice");
    let tab = f.open("RestoreChoice");
    let held = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.set_agent_keep_paused(tab, held.generation, true)).unwrap();
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    let old = std::mem::replace(
        &mut f.core,
        DevoraCore::new(Some(f.config.clone()), None, crate::log::test_log()).unwrap(),
    );
    drop(old);
    f.core = DevoraCore::new(
        Some(f.config.clone()),
        Some(
            f.profile
                .root
                .path()
                .join("state.db")
                .to_string_lossy()
                .into_owned(),
        ),
        crate::log::test_log(),
    )
    .unwrap();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    let restored = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && is_kept(c) && c.phase == ChatPhase::Paused
    });
    assert_eq!(f.launches(), 0);
    block_on(
        f.core
            .set_agent_keep_paused(tab, restored.generation, false),
    )
    .unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let held = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.set_agent_keep_paused(tab, held.generation, true)).unwrap();
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    assert!(block_on(f.core.set_agent_keep_paused(tab, held.generation, false)).is_err());
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn global_pause_drains_active_and_idle_agents_and_preserves_individual_pause() {
    let f = Fixture::new(false);
    f.compact_after_any_turn();
    let events = f.core.subscribe_agent_chats().unwrap();
    let mut tabs = vec![];
    for name in ["Active", "Idle", "Individual"] {
        f.create(name);
        let tab = f.open(name);
        let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
        tabs.push((tab, chat.generation));
    }
    let (active, generation) = tabs[0];
    f.core.pause_agent_after_turn(tabs[2].0, tabs[2].1).unwrap();
    f.wait(&events, |c| {
        c.tab == tabs[2].0 && c.phase == ChatPhase::Paused
    });
    block_on(
        f.core
            .send_agent_turn(active, generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == active && !c.questions.is_empty());
    let owning_profile = f
        .profile
        .path
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    f.core
        .dispatch(Command::SetAgentDraft {
            profile_path: owning_profile,
            name: "Active".into(),
            text: "kept draft".into(),
        })
        .unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.wait(&events, |c| c.tab == active && is_held(c) && requested(c));
    f.wait(&events, |c| {
        c.tab == tabs[1].0 && c.phase == ChatPhase::Paused && is_held(c)
    });
    assert_eq!(f.open("Individual"), tabs[2].0);
    let refused = block_on(
        f.core
            .send_agent_turn(active, generation, "unexpected".into()),
    )
    .unwrap_err();
    assert!(refused.to_string().contains("Globally paused"));
    assert_eq!(
        f.core.snapshot().unwrap().agent_views[0].draft,
        "kept draft"
    );
    block_on(f.core.answer_agent_permission(
        active,
        generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    let paused = f.wait(&events, |c| c.tab == active && c.phase == ChatPhase::Paused);
    assert!(has_message(&paused, "result"));
    assert!(!paused.items.iter().any(|item| matches!(
        item.content,
        TranscriptContent::System {
            kind: SystemKind::Compaction,
            ..
        }
    )));
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| {
        c.tab == active && c.phase == ChatPhase::Running && c.generation > generation
    });
    f.wait(&events, |c| {
        c.tab == tabs[1].0 && c.phase == ChatPhase::Running && c.generation > tabs[1].1
    });
    assert_eq!(
        f.core
            .state
            .chat_snapshot()
            .into_iter()
            .find(|c| c.tab == tabs[2].0)
            .unwrap()
            .phase,
        ChatPhase::Paused
    );
    assert_eq!(
        f.report()
            .iter()
            .filter(|entry| entry["kind"] == "user")
            .count(),
        1
    );
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn global_pause_survives_relaunch_and_restore_keeps_history_without_launching() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("RestoreHold");
    let tab = f.open("RestoreHold");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(&events, |c| c.tab == tab && has_message(c, "result"));
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    let report = fs::read(f.profile.root.path().join("report.jsonl")).unwrap();
    f.relaunch();
    assert!(f.core.snapshot().unwrap().global_paused);
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    // Its stored pause comes back as the hold's Keep paused choice, which the user can still change.
    let held = f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Paused && is_held(c) && is_kept(c)
    });
    assert!(has_message(&held, "assistant"));
    assert_eq!(
        fs::read(f.profile.root.path().join("report.jsonl")).unwrap(),
        report
    );
    f.create("OpenedHeld");
    let opened = f.open("OpenedHeld");
    let held = f.wait(&events, |c| {
        c.tab == opened && c.phase == ChatPhase::Paused && is_held(c)
    });
    f.core
        .pause_agent_after_turn(opened, held.generation)
        .unwrap();
    f.wait(&events, |c| {
        c.tab == opened && !is_held(c) && c.phase == ChatPhase::Paused
    });
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    // Both were individually paused, so the release leaves them paused.
    for paused in [tab, opened] {
        assert_eq!(
            f.core
                .state
                .chat_snapshot()
                .into_iter()
                .find(|c| c.tab == paused)
                .unwrap()
                .phase,
            ChatPhase::Paused
        );
    }
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn global_release_cancels_the_pending_hold_and_close_keeps_ownership_serialized() {
    let f = Fixture::new(false);
    f.create("HoldRace");
    let tab = f.open("HoldRace");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == tab && !c.questions.is_empty());
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && is_held(c) && requested(c));
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && !requested(c));
    block_on(f.core.answer_agent_permission(
        tab,
        chat.generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    let resumed = f.wait(&events, |c| {
        c.tab == tab && !c.turn_running && has_message(c, "result")
    });
    assert_eq!(resumed.generation, chat.generation);
    assert_eq!(resumed.phase, ChatPhase::Running);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Paused && is_held(c)
    });
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    let reopened = f.open("HoldRace");
    assert_ne!(reopened, tab);
    f.wait(&events, |c| {
        c.tab == reopened && c.phase == ChatPhase::Running
    });
    assert_eq!(f.core.snapshot().unwrap().window.tabs.len(), 1);
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_global_hold_is_complete_once_no_agent_runtime_is_live() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    let mut tabs = vec![];
    for name in ["Asking", "Idle"] {
        f.create(name);
        let tab = f.open(name);
        let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
        tabs.push((tab, chat.generation));
    }
    f.wait_running(&events, |r| {
        r.total == 2
            && activities(r)
                == [
                    ("Asking".into(), AgentActivity::Idle),
                    ("Idle".into(), AgentActivity::Idle),
                ]
    });
    let (asking, generation) = tabs[0];
    block_on(
        f.core
            .send_agent_turn(asking, generation, "permission".into()),
    )
    .unwrap();
    f.wait_running(&events, |r| {
        activities(r).contains(&("Asking".into(), AgentActivity::Question))
    });

    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    // The idle agent stops at once; the asking one waits for its answer, interrupting nothing.
    let held = f.wait_running(&events, |r| {
        activities(r) == [("Asking".into(), AgentActivity::Question)]
    });
    assert_eq!(held.total, 2, "held agents still count until they're gone");
    assert_eq!(held.running[0].tab, Some(asking));

    block_on(f.core.answer_agent_permission(
        asking,
        generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    let stopped = f.wait_running(&events, |r| r.running.is_empty());
    assert_eq!(stopped.total, 2);
    let paused = f.wait(&events, |c| c.tab == asking && c.phase == ChatPhase::Paused);
    assert!(
        has_message(&paused, "result"),
        "the turn finished before the hold took it"
    );
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_tab_closed_mid_turn_stays_running_until_its_runtime_stops() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Stubborn");
    let tab = f.open("Stubborn");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "ignore-interrupt".into()),
    )
    .unwrap();
    f.wait_running(&events, |r| {
        activities(r) == [("Stubborn".into(), AgentActivity::Turn)]
    });

    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    assert!(f.core.state.chat_snapshot().is_empty(), "its chat is gone");
    let stopping = f.wait_running(&events, |r| {
        activities(r) == [("Stubborn".into(), AgentActivity::Stopping)]
    });
    assert_eq!(stopping.running[0].tab, None);
    assert_eq!(stopping.total, 1);
    // Ignoring the interrupt, it's killed once the stop's grace period ends.
    let gone = f.wait_running(&events, |r| r.running.is_empty());
    assert_eq!(gone.total, 0);
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn shutdown_reports_an_agent_that_had_to_be_terminated() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Stubborn");
    let tab = f.open("Stubborn");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "ignore-interrupt".into()),
    )
    .unwrap();
    f.wait_running(&events, |r| {
        activities(r) == [("Stubborn".into(), AgentActivity::Turn)]
    });

    let error = block_on(f.core.shutdown_agents()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Stubborn: Claude didn't stop within the grace period and was terminated"
    );
}

#[test]
fn shutdown_reports_a_terminated_agent_during_a_global_hold_too() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Stubborn");
    let tab = f.open("Stubborn");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "ignore-interrupt".into()),
    )
    .unwrap();
    f.wait_running(&events, |r| {
        activities(r) == [("Stubborn".into(), AgentActivity::Turn)]
    });
    // A quit that waited holds Devora first; "Interrupt and quit" then shuts down.
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && is_held(c));

    let error = block_on(f.core.shutdown_agents()).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Stubborn: Claude didn't stop within the grace period and was terminated"
    );
}

// A quit right after a hold: the hold's own pause may already have stopped the
// agent when the quit asks it to pause, and that clean stop isn't a problem.
#[test]
fn a_quit_right_after_a_hold_reports_no_problem_for_an_agent_it_already_stopped() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Delta");
    let tab = f.open("Delta");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(&events, |c| {
        c.tab == tab && has_message(c, "result") && !c.turn_running
    });
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn across_a_held_restart_only_the_plainly_held_agent_launches_on_release() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    let mut tabs = std::collections::HashMap::new();
    for name in ["Keep", "Individual", "Held"] {
        f.create(name);
        let tab = f.open(name);
        let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
        tabs.insert(name, (tab, chat.generation));
    }
    let (individual, generation) = tabs["Individual"];
    f.core
        .pause_agent_after_turn(individual, generation)
        .unwrap();
    f.wait(&events, |c| {
        c.tab == individual && c.phase == ChatPhase::Paused
    });
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let keep = tabs["Keep"].0;
    let held = f.wait(&events, |c| {
        c.tab == keep && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.set_agent_keep_paused(keep, held.generation, true)).unwrap();
    f.wait(&events, |c| c.tab == keep && is_kept(c));
    let held_tab = tabs["Held"].0;
    f.wait(&events, |c| {
        c.tab == held_tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();

    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    for (tab, _) in tabs.values() {
        f.wait(&events, |c| c.tab == *tab && c.phase == ChatPhase::Paused);
    }
    let launches = f.launches();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| {
        c.tab == held_tab && c.phase == ChatPhase::Running
    });
    assert_eq!(f.launches(), launches + 1, "only Held launched");
    for name in ["Keep", "Individual"] {
        let tab = tabs[name].0;
        let chat = f
            .core
            .state
            .chat_snapshot()
            .into_iter()
            .find(|c| c.tab == tab)
            .unwrap();
        assert_eq!(chat.phase, ChatPhase::Paused, "{name} stays paused");
    }
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn an_individually_paused_agent_stays_paused_across_a_restart_until_resumed() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Resting");
    let tab = f.open("Resting");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    let launches = f.launches();

    f.relaunch();
    assert!(!f.core.snapshot().unwrap().global_paused);
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    assert_eq!(f.launches(), launches, "a restore doesn't launch it");

    // Resume is the user's own open, which clears the pause and launches it.
    assert_eq!(f.open("Resting"), tab);
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(f.launches(), launches + 1);
    assert!(f
        .core
        .snapshot()
        .unwrap()
        .agent_views
        .iter()
        .all(|view| !view.paused));
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn unticking_keep_paused_on_an_agent_paused_before_the_hold_resumes_it_with_the_others() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Rested");
    let tab = f.open("Rested");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    let paused = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let launches = f.launches();

    block_on(f.core.set_agent_keep_paused(tab, paused.generation, false)).unwrap();
    // Reopened, held: it waits for the release rather than launching now.
    f.wait(&events, |c| {
        c.tab == tab && is_held(c) && !is_kept(c) && c.phase == ChatPhase::Paused
    });
    assert!(f
        .core
        .snapshot()
        .unwrap()
        .agent_views
        .iter()
        .all(|view| !view.paused));
    assert_eq!(f.launches(), launches);

    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(f.launches(), launches + 1);
    block_on(f.core.shutdown_agents()).unwrap();
}

/// The restart notice rows in a chat.
fn restart_notices(chat: &Chat) -> usize {
    chat.items
        .iter()
        .filter(|item| {
            matches!(
                item.content,
                TranscriptContent::System {
                    kind: SystemKind::RestartNotice,
                    ..
                }
            )
        })
        .count()
}

#[test]
fn across_a_held_restart_each_agent_gets_one_notice_when_it_launches_and_keeps_its_draft() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    let mut tabs = std::collections::HashMap::new();
    for name in ["Held", "Keep"] {
        f.create(name);
        let tab = f.open(name);
        let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
        block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
        f.wait(&events, |c| {
            c.tab == tab && has_message(c, "result") && !c.turn_running
        });
        tabs.insert(name, tab);
    }
    let profile = fs::canonicalize(&f.profile.path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    f.core
        .dispatch(Command::SetAgentDraft {
            profile_path: profile,
            name: "Held".into(),
            text: "unsent draft".into(),
        })
        .unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let keep = tabs["Keep"];
    let held = f.wait(&events, |c| {
        c.tab == keep && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.set_agent_keep_paused(keep, held.generation, true)).unwrap();
    f.wait(&events, |c| c.tab == keep && is_kept(c));
    let held_tab = tabs["Held"];
    f.wait(&events, |c| {
        c.tab == held_tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();

    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    for tab in tabs.values() {
        let chat = f.wait(&events, |c| c.tab == *tab && c.phase == ChatPhase::Paused);
        assert_eq!(restart_notices(&chat), 0, "nothing while held");
    }
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    let woke = f.wait(&events, |c| {
        c.tab == held_tab && restart_notices(c) == 1 && !c.turn_running
    });
    assert_eq!(woke.phase, ChatPhase::Running);
    let keep_chat = f
        .core
        .state
        .chat_snapshot()
        .into_iter()
        .find(|c| c.tab == keep)
        .unwrap();
    assert_eq!(keep_chat.phase, ChatPhase::Paused);
    assert_eq!(
        restart_notices(&keep_chat),
        0,
        "a kept-paused agent gets it on resuming"
    );
    let draft = |name: &str| {
        f.core
            .snapshot()
            .unwrap()
            .agent_views
            .into_iter()
            .find(|view| view.name == name)
            .map(|view| view.draft)
            .unwrap_or_default()
    };
    assert_eq!(
        draft("Held"),
        "unsent draft",
        "the notice neither sends nor clears it"
    );

    // The user's own resume launches it, with its notice.
    assert_eq!(f.open("Keep"), keep);
    f.wait(&events, |c| {
        c.tab == keep && restart_notices(c) == 1 && !c.turn_running
    });
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn the_agents_own_threshold_and_compact_now_reach_its_chat_and_a_paused_agent_refuses_them() {
    let f = Fixture::new(false);
    f.create("Threshold");
    let tab = f.open("Threshold");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| {
        c.phase == ChatPhase::Running && c.context.is_some()
    });
    let profile_default = chat.context.unwrap().default_threshold_percent;
    block_on(
        f.core
            .set_agent_compact_threshold(tab, chat.generation, Some(45)),
    )
    .unwrap();
    let set = f.wait(&events, |c| {
        c.context.is_some_and(|c| c.threshold_percent == 45)
    });
    assert_eq!(
        set.context.unwrap().default_threshold_percent,
        profile_default
    );
    assert!(block_on(
        f.core
            .set_agent_compact_threshold(tab, chat.generation, Some(101))
    )
    .is_err());

    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(&events, |c| !c.turn_running && has_message(c, "result"));
    block_on(f.core.compact_agent_now(tab, chat.generation)).unwrap();
    f.wait(&events, |c| {
        c.context
            .is_some_and(|c| c.compaction == CompactionProgress::Underway)
    });
    let done = f.wait(&events, |c| {
        !c.turn_running
            && c.context
                .is_some_and(|c| c.compaction == CompactionProgress::Idle)
            && c.items.iter().any(|item| matches!(&item.content, TranscriptContent::System { kind: SystemKind::Compaction, text, .. } if text.contains("Devora compacts")))
    });
    assert!(done.items.iter().any(|item| matches!(&item.content, TranscriptContent::System { kind: SystemKind::Compaction, text, .. } if text.starts_with("Compaction requested"))));

    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.phase == ChatPhase::Paused);
    assert!(block_on(f.core.compact_agent_now(tab, chat.generation)).is_err());
    assert!(block_on(
        f.core
            .set_agent_compact_threshold(tab, chat.generation, None)
    )
    .is_err());
}

#[test]
fn the_models_a_profile_is_offered_come_from_its_cli_as_every_model_field_shows_them() {
    let f = Fixture::new(false);
    let list = block_on(
        f.core
            .agent_model_options(f.profile.path_string(), f.launch()),
    )
    .unwrap();
    assert!(
        list.cli_version.is_some(),
        "the CLI's version comes with its list"
    );
    let aliases: Vec<(&str, &str)> = list
        .aliases
        .iter()
        .map(|row| (row.value.as_str(), row.label.as_str()))
        .collect();
    assert_eq!(
        aliases,
        [
            ("fable", "Fable (currently 5.1)"),
            ("opus", "Opus (currently 5.5)"),
            ("sonnet", "Sonnet (currently 5.5)"),
            ("haiku", "Haiku (currently 5.5)"),
        ],
        "the tiers in their order, without Claude Code's default"
    );
    let first = &list.model_ids[0];
    assert_eq!(
        (first.value.as_str(), first.label.as_str()),
        ("claude-fable-5-1", "Fable 5.1"),
        "every model by its version, the newest major first, then by tier"
    );
    assert!(
        list.model_ids
            .iter()
            .any(|row| row.model_id == "claude-opus-5-5"),
        "the models the aliases resolve to are listed by version too"
    );
}

// A model the config describes goes by the user's name wherever the list is shown, an edit shows at the next read with
// no other lookup, and a reply under a name the model answers as is that model's: no mismatch when the agent is set to
// it, a named one when another described model answered. The reply's own name stays in what the chat carries.
#[test]
fn a_model_the_config_describes_goes_by_its_name_and_by_the_names_its_replies_carry() {
    let f = Fixture::new(false);
    f.offer_models(&["example.zeta-2[1m]", "example.eta-1"]);
    let describe = |zeta: &str| {
        f.describe_models(serde_json::json!([
            {"id": "example.zeta-2[1m]", "name": zeta, "family": "zeta", "version": "2", "answers-as": ["zeta-2-serving-v1"]},
            {"id": "example.eta-1", "name": "Eta 1", "family": "eta", "version": "1", "answers-as": ["eta-serving"]},
        ]))
    };
    describe("Zeta 2");
    let first_rows = || {
        let list = block_on(
            f.core
                .agent_model_options(f.profile.path_string(), f.launch()),
        )
        .unwrap();
        list.model_ids
            .iter()
            .take(2)
            .map(|row| (row.value.clone(), row.label.clone()))
            .collect::<Vec<_>>()
    };
    let rows =
        |rows: [(&str, &str); 2]| rows.map(|(value, label)| (value.to_owned(), label.to_owned()));
    assert_eq!(
        first_rows(),
        rows([("example.eta-1", "Eta 1"), ("example.zeta-2[1m]", "Zeta 2")]),
        "families of their own first, each row storing the ID as listed"
    );
    let lookups = || {
        fs::read_to_string(f.profile.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .filter(|line| {
                line.contains(r#""kind": "start""#) || line.contains(r#""kind":"start""#)
            })
            .count()
    };
    let asked = lookups();
    assert_eq!(asked, 1, "one lookup listed the models");
    describe("Zeta Two");
    assert_eq!(
        first_rows(),
        rows([
            ("example.eta-1", "Eta 1"),
            ("example.zeta-2[1m]", "Zeta Two")
        ])
    );
    assert_eq!(
        lookups(),
        asked,
        "renamed from the config, with no other lookup"
    );

    f.create("Gateway");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Gateway");
    let chat = f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Running && c.model.is_some()
    });
    block_on(
        f.core
            .set_agent_model(tab, chat.generation, "example.zeta-2[1m]".into()),
    )
    .unwrap();
    let chosen = f
        .wait(&events, |c| {
            c.model.as_ref().is_some_and(|m| m.awaiting_change)
        })
        .model
        .unwrap();
    assert_eq!(chosen.label.as_deref(), Some("Zeta Two"), "named as chosen");
    let reply_from = |name: &str| {
        block_on(
            f.core
                .send_agent_turn(tab, chat.generation, format!("model:{name}")),
        )
        .unwrap();
        f.wait(&events, |c| {
            c.tab == tab
                && !c.turn_running
                && c.model
                    .as_ref()
                    .is_some_and(|m| m.latest.as_deref() == Some(name))
        })
        .model
        .unwrap()
    };
    let own = reply_from("zeta-2-serving-v1");
    assert_eq!(own.label.as_deref(), Some("Zeta Two"));
    assert!(
        !own.differs,
        "the model it's set to, under the name it answers as"
    );
    assert_eq!(own.set_to, "example.zeta-2[1m]");

    let other = reply_from("eta-serving");
    assert_eq!(
        other.label.as_deref(),
        Some("Eta 1"),
        "the model that answered, named"
    );
    assert!(other.differs);
}

// A bad entry among the described models fails the model list, naming the file and the entry.
#[test]
fn a_bad_entry_among_the_described_models_fails_the_model_list_naming_it() {
    let f = Fixture::new(false);
    f.describe_models(serde_json::json!([{"id": "example.zeta-2[1m]", "name": "Zeta 2", "family": "zeta", "version": "two"}]));
    let error = block_on(
        f.core
            .agent_model_options(f.profile.path_string(), f.launch()),
    )
    .unwrap_err()
    .to_string();
    assert_eq!(
        error,
        format!("claude.models in {}: “example.zeta-2[1m]” has version “two”, which isn't a version such as 2 or 2.1", f.config)
    );
}

// The fake CLI answers `--version` with the version of the recording it replies with, as a real CLI agrees with its own
// initialize reply; otherwise the model cache would never serve it, and every lookup would launch the CLI again.
#[test]
fn lookups_after_the_first_are_served_from_the_cache() {
    let f = Fixture::new(false);
    for _ in 0..3 {
        block_on(
            f.core
                .agent_model_options(f.profile.path_string(), f.launch()),
        )
        .unwrap();
    }
    let lookups = f
        .report()
        .into_iter()
        .filter(|entry| entry["kind"] == "start")
        .count();
    assert_eq!(lookups, 1, "one CLI launch for three lookups");
}

#[test]
fn an_agent_is_set_only_to_a_model_it_is_offered_and_a_paused_one_launches_with_it() {
    let f = Fixture::new(false);
    f.create("Models");
    let tab = f.open("Models");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| {
        c.phase == ChatPhase::Running && c.model.is_some()
    });
    assert_eq!(
        block_on(
            f.core
                .set_agent_model(tab, chat.generation, "claude-made-up-9".into())
        )
        .unwrap_err()
        .to_string(),
        "Claude Code doesn't offer the model claude-made-up-9 to this agent."
    );

    block_on(
        f.core
            .set_agent_model(tab, chat.generation, "sonnet".into()),
    )
    .unwrap();
    let changed = f.wait(&events, |c| {
        c.model.as_ref().is_some_and(|m| m.awaiting_change)
    });
    let model = changed.model.unwrap();
    assert_eq!(model.set_to, "sonnet");
    assert_eq!(
        model.label.as_deref(),
        Some("Sonnet 5.5"),
        "named as the model just chosen"
    );
    assert!(model.differs, "shown apart until a reply comes from it");

    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    let paused = f.wait(&events, |c| c.phase == ChatPhase::Paused);
    block_on(
        f.core
            .set_agent_model(tab, paused.generation, "claude-haiku-5-5".into()),
    )
    .unwrap();
    f.open("Models");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let starts: Vec<serde_json::Value> = f
        .report()
        .into_iter()
        .filter(|v: &serde_json::Value| is_agent_start(v))
        .collect();
    let args = starts.last().unwrap()["args"].as_array().unwrap();
    assert_eq!(
        args[args.iter().position(|v| v == "--model").unwrap() + 1],
        "claude-haiku-5-5"
    );
}

// A lookup of the models its profile is offered, which launches the CLI without the agent's own settings, leaves a
// running agent's models as its own launch was offered them: its replies are named, and it can be set to another. The
// lookups have a cache of their own, which a running agent's launch doesn't replace, so the next one asks no CLI (counted
// as the CLI's starts around it, assuming nothing else starts a lookup meanwhile: the launch's own began long before).
#[test]
fn a_running_agent_keeps_the_models_it_was_offered_through_a_lookup_for_its_profile() {
    let f = Fixture::new(false);
    f.create("Models");
    let tab = f.open("Models");
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| {
        c.phase == ChatPhase::Running && c.model.is_some()
    });
    // Under the profile's canonical path, as the registry keys its agents (a temporary directory's isn't, on macOS).
    let profile = fs::canonicalize(&f.profile.path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let lookup = || {
        block_on(f.core.agent_model_options(profile.clone(), f.launch())).unwrap();
    };
    let lookups = || {
        f.report()
            .into_iter()
            .filter(|entry| entry["kind"] == "start" && !is_agent_start(entry))
            .count()
    };
    lookup();

    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "model:claude-opus-5-5".into()),
    )
    .unwrap();
    let replied = f.wait(&events, |c| {
        !c.turn_running
            && c.model
                .as_ref()
                .is_some_and(|m| m.latest.as_deref() == Some("claude-opus-5-5"))
    });
    assert_eq!(replied.model.unwrap().label.as_deref(), Some("Opus 5.5"));

    block_on(
        f.core
            .set_agent_model(tab, chat.generation, "sonnet".into()),
    )
    .unwrap();
    let changed = f.wait(&events, |c| {
        c.model.as_ref().is_some_and(|m| m.awaiting_change)
    });
    assert_eq!(changed.model.unwrap().label.as_deref(), Some("Sonnet 5.5"));

    let asked = lookups();
    lookup();
    assert_eq!(
        lookups(),
        asked,
        "the second lookup is served from the cache"
    );
}

#[test]
fn an_agent_still_paused_after_a_restart_can_be_set_to_a_model_its_next_launch_is_offered() {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Resting");
    let tab = f.open("Resting");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();

    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    let paused = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    // It hasn't launched in this run, so the list comes from asking Claude Code with its next launch's settings.
    assert_eq!(
        block_on(
            f.core
                .set_agent_model(tab, paused.generation, "claude-made-up-9".into())
        )
        .unwrap_err()
        .to_string(),
        "Claude Code doesn't offer the model claude-made-up-9 to this agent."
    );
    block_on(
        f.core
            .set_agent_model(tab, paused.generation, "sonnet".into()),
    )
    .unwrap();

    assert_eq!(f.open("Resting"), tab);
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let starts: Vec<serde_json::Value> = f
        .report()
        .into_iter()
        .filter(|v: &serde_json::Value| is_agent_start(v))
        .collect();
    let args = starts.last().unwrap()["args"].as_array().unwrap();
    assert_eq!(
        args[args.iter().position(|v| v == "--model").unwrap() + 1],
        "sonnet"
    );
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn an_agents_effort_is_one_its_model_takes_shown_with_those_levels_and_a_paused_one_launches_with_it(
) {
    let mut f = Fixture::new(true);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Effort");
    let tab = f.open("Effort");
    let chat = f.wait(&events, |c| {
        c.tab == tab
            && c.phase == ChatPhase::Running
            && c.effort
                .as_ref()
                .is_some_and(|e| e.levels.as_ref().is_some_and(|l| !l.is_empty()))
    });
    assert_eq!(
        chat.effort.as_ref().unwrap().levels.as_deref(),
        Some(&["low", "medium", "high", "xhigh", "max"].map(String::from)[..]),
        "the levels its model takes, as Claude Code lists them"
    );
    assert_eq!(
        block_on(
            f.core
                .set_agent_effort(tab, chat.generation, Some("turbo".into()))
        )
        .unwrap_err()
        .to_string(),
        "The model sonnet takes low, medium, high, xhigh, max, not turbo."
    );
    block_on(
        f.core
            .set_agent_effort(tab, chat.generation, Some("xhigh".into())),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.effort
            .as_ref()
            .is_some_and(|e| e.set_to.as_deref() == Some("xhigh"))
    });

    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    let paused = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    // Still paused after a restart, never launched in this run: its chat shows what it will launch with.
    f.wait(&events, |c| {
        c.tab == tab
            && c.effort.as_ref().is_some_and(|e| {
                e.set_to.as_deref() == Some("xhigh")
                    && e.levels.as_ref().is_some_and(|l| l.len() == 5)
            })
    });
    // Checked against the models its next launch would be offered, and shown at once.
    block_on(
        f.core
            .set_agent_effort(tab, paused.generation, Some("low".into())),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.tab == tab
            && c.effort
                .as_ref()
                .is_some_and(|e| e.set_to.as_deref() == Some("low"))
    });
    block_on(
        f.core
            .set_agent_model(tab, paused.generation, "claude-haiku-4-5-20251001".into()),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.tab == tab
            && c.effort
                .as_ref()
                .is_some_and(|e| e.levels.as_ref().is_some_and(Vec::is_empty))
    });
    assert_eq!(
        block_on(
            f.core
                .set_agent_effort(tab, paused.generation, Some("high".into()))
        )
        .unwrap_err()
        .to_string(),
        "The model claude-haiku-4-5-20251001 takes no effort level."
    );
    block_on(f.core.set_agent_effort(tab, paused.generation, None)).unwrap();
    block_on(
        f.core
            .set_agent_model(tab, paused.generation, "opus".into()),
    )
    .unwrap();
    block_on(
        f.core
            .set_agent_effort(tab, paused.generation, Some("high".into())),
    )
    .unwrap();

    assert_eq!(f.open("Effort"), tab);
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let starts: Vec<serde_json::Value> = f
        .report()
        .into_iter()
        .filter(|v: &serde_json::Value| is_agent_start(v))
        .collect();
    let args = starts.last().unwrap()["args"].as_array().unwrap();
    assert_eq!(
        args[args.iter().position(|v| v == "--effort").unwrap() + 1],
        "high"
    );
    block_on(f.core.shutdown_agents()).unwrap();
}

// An agent with no model chosen at creation (as every agent from before that choice) takes its profile's model and effort
// at each launch; where the profile sets no effort, it launches with Devora's default rather than failing to launch.
#[test]
fn an_agent_with_no_model_of_its_own_launches_at_the_default_effort_where_its_profile_sets_none() {
    let f = Fixture::new(false);
    fs::write(
        f.profile.path.join("config.json"),
        r#"{"claude":{"default-model":"sonnet","effort":null}}"#,
    )
    .unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Legacy");
    let tab = f.open("Legacy");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let args = latest_launch_args(&f);
    let effort = args
        .iter()
        .position(|arg| arg == "--effort")
        .map(|at| args[at + 1].as_str());
    assert_eq!(effort, Some("medium"), "{args:?}");
    block_on(f.core.shutdown_agents()).unwrap();
}

// Delete pauses an open agent at once, its turn interrupted (here one that ignores the interrupt, so its stop is forced
// after the grace period), closes its tab, and deletes it: the steps the UI used to take itself.
#[test]
fn deleting_an_open_agent_pauses_it_closes_its_tab_and_deletes_it() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Busy");
    let tab = f.open("Busy");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "ignore-interrupt".into()),
    )
    .unwrap();
    f.wait_running(&events, |r| {
        activities(r) == [("Busy".into(), AgentActivity::Turn)]
    });
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Busy".into()),
    )
    .unwrap();
    assert!(f.core.snapshot().unwrap().window.tabs.is_empty());
    assert!(f.core.state.chat_snapshot().is_empty());
    assert!(f
        .core
        .list_agent_spaces(f.profile.path_string())
        .unwrap()
        .is_empty());
}

// An agent whose run failed has already stopped: delete closes its tab and deletes it.
#[test]
fn deleting_an_agent_whose_run_failed_closes_its_tab_and_deletes_it() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Broken");
    let mut launch = f.launch();
    // A PATH without `claude` on it.
    launch
        .environment
        .insert("PATH".into(), f.profile.path_string());
    let tab = block_on(
        f.core
            .open_with(f.profile.path_string(), "Broken".into(), launch),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Broken".into()),
    )
    .unwrap();
    assert!(f.core.snapshot().unwrap().window.tabs.is_empty());
    assert!(f
        .core
        .list_agent_spaces(f.profile.path_string())
        .unwrap()
        .is_empty());
}

// A launch that fails says why in the agent's chat, where it stays, and nowhere else, whatever failed: a command that
// isn't found, one that isn't Claude Code, and a Claude Code that exits before it's ready. Opening the agent again (the
// chat's Retry) looks its command up afresh, so installing the missing command is enough.
#[test]
fn a_missing_command_a_non_claude_one_and_an_early_exit_each_fail_in_the_chat_with_no_banner() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.core
        .set_claude_setting(
            Some(f.profile.path_string()),
            "command".into(),
            Some(crate::claude_settings::ClaudeValue::Text {
                value: "claude-gateway".into(),
            }),
        )
        .unwrap();
    f.create("Echo");
    let install = |script: &str| {
        devora_test_programs::write_program(&Path::new(&f.bin).join("claude-gateway"), script);
    };
    let failed_with = |tab: u64, what: &str| {
        f.wait(&events, |c| {
            c.tab == tab
                && c.phase == ChatPhase::Failed
                && c.error.as_deref().is_some_and(|error| {
                    error.starts_with("The Claude Code command “claude-gateway” for profile ")
                        && error.contains(what)
                })
        });
    };

    let tab = f.open("Echo");
    failed_with(tab, "isn't on your login shell's PATH.");
    // Another failure, of a command that's there but isn't Claude Code.
    install("#!/bin/sh\necho gateway 1.0\n");
    assert_eq!(f.open("Echo"), tab);
    failed_with(tab, "didn't answer --version as Claude Code does");
    // And one of a Claude Code that exits before it's ready, saying why on its way out.
    install(
        "#!/bin/sh\n[ \"$1\" = --version ] && exec claude --version\necho 'No conversation found' >&2\nexit 1\n",
    );
    assert_eq!(f.open("Echo"), tab);
    f.wait(&events, |c| {
        c.tab == tab
            && c.phase == ChatPhase::Failed
            && c.error.as_deref()
                == Some("Claude Code exited before it was ready: No conversation found")
    });
    install("#!/bin/sh\nexec claude \"$@\"\n");
    assert_eq!(f.open("Echo"), tab);
    let running = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(running.error, None);

    // The chat said each failure, so none was reported for an error banner too.
    assert_eq!(reported_until_now(&f), Vec::<String>::new());
}

// With no tab to say it (closed while the agent was launching), a Claude Code that exits before it's ready is reported
// once, by the agent's owner: the session's worker only logs it.
#[test]
fn a_cli_that_exits_before_it_is_ready_after_its_tab_closed_is_reported_once() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.core
        .set_claude_setting(
            Some(f.profile.path_string()),
            "command".into(),
            Some(crate::claude_settings::ClaudeValue::Text {
                value: "claude-gateway".into(),
            }),
        )
        .unwrap();
    f.create("Echo");
    // It says when the launch has begun, answers `--version` slowly enough for the tab to close meanwhile, then exits.
    let gateway = Path::new(&f.bin).join("claude-gateway");
    let begun = Path::new(&f.bin).join("launch-begun");
    devora_test_programs::write_program(
        &gateway,
        &format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ touch '{}'; sleep 1; exec claude --version; }}\necho 'No conversation found' >&2\nexit 1\n",
            begun.display()
        ),
    );

    let tab = f.open("Echo");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Opening);
    let deadline = std::time::Instant::now() + WAIT;
    while !begun.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the launch never began"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    // The launch ends a second later; its report is the only one.
    let errors = f.log.errors().unwrap();
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || sent.send(block_on(errors.next_batch(1))));
    let first = received
        .recv_timeout(WAIT)
        .expect("the failure is reported")
        .unwrap();
    assert_eq!(
        first,
        ["Echo: Claude Code exited before it was ready: No conversation found"]
    );
    f.wait_running(&events, |running| running.total == 0);
    assert_eq!(reported_until_now(&f), Vec::<String>::new());
}

// A delete that fails once the agent has stopped leaves what the UI's own steps left: the agent paused, stored so, with
// its tab closed, and still listed.
#[test]
fn a_failed_delete_leaves_the_agent_paused_with_its_tab_closed() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Kept");
    let tab = f.open("Kept");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    // Its directory can't be removed from a catalogue that can't be written.
    let catalogue = fs::canonicalize(f.profile.path.join("agent-spaces")).unwrap();
    let writable = fs::metadata(&catalogue).unwrap().permissions();
    fs::set_permissions(&catalogue, fs::Permissions::from_mode(0o555)).unwrap();
    let deleted = block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Kept".into()),
    );
    fs::set_permissions(&catalogue, writable).unwrap();
    assert!(deleted.is_err());
    assert!(f.core.snapshot().unwrap().window.tabs.is_empty());
    let view = f
        .core
        .snapshot()
        .unwrap()
        .agent_views
        .into_iter()
        .find(|view| view.name == "Kept")
        .unwrap();
    assert!(view.paused);
    assert_eq!(
        f.core
            .list_agent_spaces(f.profile.path_string())
            .unwrap()
            .len(),
        1
    );
}

// Pause asked for during a hold, once the hold has stopped the agent, is the user's: the release doesn't launch it.
#[test]
fn a_pause_asked_for_during_a_hold_outlasts_the_release() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Resting");
    let tab = f.open("Resting");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    let held = f.wait(&events, |c| {
        c.tab == tab && is_held(c) && c.phase == ChatPhase::Paused
    });
    let launches = f.launches();
    f.core.pause_agent_after_turn(tab, held.generation).unwrap();
    let paused = f.wait(&events, |c| c.tab == tab && c.pause == AgentPause::ByUser);
    assert_eq!(paused.phase, ChatPhase::Paused);
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    // Another agent opened after the release launches; this one stays as it was.
    f.create("Awake");
    let awake = f.open("Awake");
    f.wait(&events, |c| c.tab == awake && c.phase == ChatPhase::Running);
    let chat = f
        .core
        .state
        .chat_snapshot()
        .into_iter()
        .find(|c| c.tab == tab)
        .unwrap();
    assert_eq!(
        (chat.phase, chat.pause),
        (ChatPhase::Paused, AgentPause::ByUser)
    );
    assert_eq!(f.launches(), launches + 1, "only Awake launched");
    block_on(f.core.shutdown_agents()).unwrap();
}

/// Holds the agent's space database's write lock, as another writer would, until dropped: the space's next write waits out
/// its busy timeout (1 s) and fails, at once and every time, which a read-only file can't promise (a connection already
/// open for writing keeps writing). Dropping it rolls back and releases the lock, so the fixture's cleanup finds the
/// database as it was.
struct LockedSpace {
    /// Held only to keep the lock.
    _connection: rusqlite::Connection,
}

impl LockedSpace {
    fn new(f: &Fixture, name: &str) -> Self {
        let database = f
            .profile
            .path
            .join("agent-spaces")
            .join(name)
            .join(".agent-space.db");
        let connection = rusqlite::Connection::open(database).unwrap();
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        LockedSpace {
            _connection: connection,
        }
    }
}

/// The reported errors (what a UI shows on banners) so far: those before a marker reported now, which is the last.
fn reported_until_now(f: &Fixture) -> Vec<String> {
    f.log.report("the marker");
    let errors = f.log.errors().unwrap();
    let mut seen = Vec::new();
    loop {
        let batch = block_on(errors.next_batch(16)).unwrap();
        for error in batch {
            if error == "the marker" {
                return seen;
            }
            seen.push(error);
        }
    }
}

// A space that can't store what its CLI sends fails its run. The agent's chat says so, so nothing is reported for a
// banner too: the space's worker logs it and leaves the reporting to the agent's owner, whose rule decides.
#[test]
fn a_space_that_cant_store_its_run_fails_in_the_chat_with_no_banner() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Echo");
    let tab = f.open("Echo");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    // A turn the CLI starts itself, which no write of ours precedes: storing its result is what fails.
    f.cue("start");
    f.wait(&events, |c| c.tab == tab && c.agent_turn);
    let locked = LockedSpace::new(&f, "Echo");
    f.cue("end");
    let failed = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    drop(locked);
    assert!(
        failed
            .error
            .as_deref()
            .is_some_and(|e| e.contains("locked")),
        "{:?}",
        failed.error
    );
    assert_eq!(reported_until_now(&f), Vec::<String>::new());
}

// With no tab to say it (closed while the space was stopping), the same failure is reported once, by the agent's owner.
#[test]
fn a_space_that_cant_store_its_stop_after_its_tab_closed_is_reported_once() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Echo");
    let tab = f.open("Echo");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    f.cue("start");
    f.wait(&events, |c| c.tab == tab && c.agent_turn);
    let locked = LockedSpace::new(&f, "Echo");
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    f.wait_running(&events, |running| running.running.is_empty());
    drop(locked);
    let reported = reported_until_now(&f);
    assert_eq!(reported.len(), 1, "{reported:?}");
    assert!(
        reported[0].starts_with("Echo: ") && reported[0].contains("locked"),
        "{reported:?}"
    );
}

/// Installs `script` as the command `name`, beside the agents' `claude`.
fn install_command(f: &Fixture, name: &str, script: &str) {
    devora_test_programs::write_program(&Path::new(&f.bin).join(name), script);
}

/// The arguments of the fake CLI's latest session launch.
fn latest_launch_args(f: &Fixture) -> Vec<String> {
    let start = f
        .report()
        .into_iter()
        .rfind(|entry| entry["kind"] == "start" && entry["args"].to_string().contains("--model"))
        .unwrap();
    start["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg.as_str().map(str::to_owned))
        .collect()
}

/// Opens "Echo", gives it a conversation, and returns its tab with it idle.
fn echo_with_a_conversation(f: &Fixture, events: &Arc<ChatSubscription>) -> u64 {
    f.create("Echo");
    let tab = f.open("Echo");
    let chat = f.wait(events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(events, |c| {
        c.tab == tab && !c.turn_running && has_message(c, "result")
    });
    tab
}

fn command_of(chat: &Chat) -> (String, Option<String>, Option<String>) {
    let command = chat.command.clone().expect("the chat shows its command");
    (command.set_to, command.runs, command.resume_failed_from)
}

// A changed command is stored at once and waits for a restart: the running CLI keeps the one it was launched with, the
// chat says both, and the restart resumes the conversation through the new one, in the same tab.
#[test]
fn a_changed_command_waits_for_a_restart_which_resumes_the_conversation_through_it() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    let ran = f.profile.root.path().join("gateway-ran");
    install_command(
        &f,
        "claude-gateway",
        &format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\nexec claude \"$@\"\n",
            ran.display()
        ),
    );
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    assert_eq!(command_of(&chat), ("claude".into(), None, None));
    let launches = f.launches();

    let change = block_on(f.core.set_agent_command(
        tab,
        chat.generation,
        " claude-gateway ".into(),
    ))
    .unwrap();
    assert!(matches!(change, AgentCommandChange::Applied), "{change:?}");
    let changed = f.wait(&events, |c| {
        c.tab == tab && command_of(c).0 == "claude-gateway"
    });
    assert_eq!(command_of(&changed).1.as_deref(), Some("claude"));
    assert_eq!(changed.phase, ChatPhase::Running, "its CLI keeps running");
    assert_eq!(f.launches(), launches, "nothing was relaunched");

    block_on(f.core.restart_agent(tab, changed.generation)).unwrap();
    let restarted = f.wait(&events, |c| {
        c.tab == tab && c.generation != changed.generation && c.phase == ChatPhase::Running
    });
    assert_eq!(
        command_of(&restarted),
        ("claude-gateway".into(), None, None)
    );
    let through_gateway = fs::read_to_string(&ran).unwrap();
    assert!(
        through_gateway
            .lines()
            .any(|args| args.contains("--resume")),
        "{through_gateway}"
    );
    assert!(latest_launch_args(&f).contains(&"--resume".to_owned()));
}

// A command the agent's next launch would fail on is refused when it's set, saying why, and nothing changes.
#[test]
fn a_command_the_agent_could_not_launch_through_is_refused_when_set() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    install_command(&f, "not-claude", "#!/bin/sh\necho gateway 1.0\n");
    install_command(&f, "claude-gateway", "#!/bin/sh\nexec claude \"$@\"\n");
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    let set = |command: &str| {
        block_on(
            f.core
                .set_agent_command(tab, chat.generation, command.into()),
        )
        .map_err(|error| error.to_string())
    };
    let refused = |command: &str| set(command).unwrap_err();

    assert!(
        refused("claude-missing").ends_with("isn't on your login shell's PATH."),
        "{}",
        refused("claude-missing")
    );
    assert!(
        refused("not-claude").contains("didn't answer --version as Claude Code does"),
        "{}",
        refused("not-claude")
    );
    assert!(
        refused("bin/claude").contains("must be a command name or a full path"),
        "{}",
        refused("bin/claude")
    );
    assert_eq!(
        command_of(&f.wait(&events, |c| c.tab == tab)),
        ("claude".into(), None, None)
    );

    // A model the new command doesn't offer: the agent is paused, set to one, and the change isn't applied.
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    f.wait_running(&events, |running| running.total == 0);
    rusqlite::Connection::open(f.profile.path.join("agent-spaces/Echo/.agent-space.db"))
        .unwrap()
        .execute(
            "UPDATE space SET form=json_set(form,'$.model',json_object('model','claude-made-up-9'))",
            [],
        )
        .unwrap();
    let tab = f.open("Echo");
    let failed_or_running = f.wait(&events, |c| {
        c.tab == tab && c.command.is_some() && c.phase != ChatPhase::Opening
    });
    let change = block_on(f.core.set_agent_command(
        tab,
        failed_or_running.generation,
        "claude-gateway".into(),
    ))
    .unwrap();
    assert!(
        matches!(&change, AgentCommandChange::ModelNotOffered { model, .. } if model == "claude-made-up-9"),
        "{change:?}"
    );
}

// The first launch through a changed command may not find the conversation, when Claude Code keeps its sessions
// elsewhere under it. The chat then says so and what the agent can go back to, and each choice works: the previous
// command with the conversation, or the new command with a new one, the old one staying in the transcript.
#[test]
fn a_conversation_that_cannot_be_resumed_through_a_changed_command_can_go_back_or_be_cleared() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    // It runs Claude Code, but finds no session to resume.
    install_command(
        &f,
        "claude-elsewhere",
        "#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = --resume ] && { echo 'No conversation found with session ID: 1c0f' >&2; exit 1; }; done\nexec claude \"$@\"\n",
    );
    let tab = echo_with_a_conversation(&f, &events);
    let lost = |generation: u64| {
        block_on(
            f.core
                .set_agent_command(tab, generation, "claude-elsewhere".into()),
        )
        .unwrap();
        block_on(f.core.restart_agent(tab, generation)).unwrap();
        f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed)
    };

    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    let failed = lost(chat.generation);
    assert_eq!(
        failed.error.as_deref(),
        Some(
            "This agent's conversation couldn't be resumed through “claude-elsewhere”: Claude Code exited before it was ready: No conversation found with session ID: 1c0f"
        )
    );
    assert_eq!(
        command_of(&failed),
        ("claude-elsewhere".into(), None, Some("claude".into()))
    );

    block_on(f.core.use_previous_agent_command(tab)).unwrap();
    let back = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(command_of(&back), ("claude".into(), None, None));
    assert!(latest_launch_args(&f).contains(&"--resume".to_owned()));

    lost(back.generation);
    block_on(f.core.clear_agent_conversation(tab)).unwrap();
    let cleared = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(
        command_of(&cleared),
        ("claude-elsewhere".into(), None, None)
    );
    assert!(!latest_launch_args(&f).contains(&"--resume".to_owned()));
    assert!(
        cleared.items.iter().any(|item| matches!(
            &item.content,
            TranscriptContent::System { text, .. } if text == devora_core::agents::CONVERSATION_CLEARED
        )),
        "the transcript says where the old conversation ends"
    );
    assert!(has_message(&cleared, "assistant"), "and still shows it");
    assert_eq!(reported_until_now(&f), Vec::<String>::new());
}

// A command that doesn't offer the agent's model isn't applied: it answers with the models it does offer. Switching to
// it with one of them ends the running agent's turn and launches it again with both; going back after a launch through
// it that couldn't resume the conversation takes the model back too, which the old command offers.
// A switch asked during a turn waits for the turn to end, then switches and launches again; one whose tab closes
// before then switches nothing and doesn't bring the agent back, and one that can't be written then leaves it running
// on its old command.
#[test]
fn a_switch_asked_mid_turn_waits_for_its_end_and_one_whose_tab_closes_meanwhile_switches_nothing() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    // A gateway that offers no Opus (`DEVORA_FAKE_GATEWAY`, the name the fake CLI runs under).
    install_command(
        &f,
        "claude-gateway",
        "#!/bin/sh\nDEVORA_FAKE_GATEWAY=claude exec claude \"$@\"\n",
    );
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    block_on(f.core.set_agent_model(tab, chat.generation, "opus".into())).unwrap();
    f.wait(&events, |c| {
        c.tab == tab && c.model.as_ref().is_some_and(|model| model.set_to == "opus")
    });
    let change = block_on(
        f.core
            .set_agent_command(tab, chat.generation, "claude-gateway".into()),
    )
    .unwrap();
    assert!(
        matches!(change, AgentCommandChange::ModelNotOffered { .. }),
        "{change:?}"
    );

    let switch = |generation: u64, command: &str, model: &str| {
        let (core, command, model) = (f.core.clone(), command.to_owned(), model.to_owned());
        let (sent, switched) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(block_on(
                core.switch_agent_command(tab, generation, command, model),
            ));
        });
        switched
    };

    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == tab && !c.questions.is_empty());
    let switched = switch(chat.generation, "claude-gateway", "gateway/sonnet-fast");
    f.wait(&events, |c| c.tab == tab && requested(c));
    assert!(
        switched.try_recv().is_err(),
        "the switch waits for the turn"
    );
    block_on(f.core.answer_agent_permission(
        tab,
        chat.generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    switched.recv().unwrap().unwrap();
    let on_gateway = f.wait(&events, |c| {
        c.tab == tab && c.generation != chat.generation && c.phase == ChatPhase::Running
    });
    assert_eq!(command_of(&on_gateway).0, "claude-gateway");
    let args = latest_launch_args(&f);
    let model = args
        .iter()
        .position(|arg| arg == "--model")
        .map(|at| args[at + 1].as_str());
    assert_eq!(model, Some("gateway/sonnet-fast"), "{args:?}");

    block_on(
        f.core
            .send_agent_turn(tab, on_gateway.generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == tab && !c.questions.is_empty());
    let switched = switch(on_gateway.generation, "claude", "sonnet");
    f.wait(&events, |c| c.tab == tab && requested(c));
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    let refused = switched.recv().unwrap().unwrap_err().to_string();
    assert!(refused.contains("tab was closed"), "{refused}");
    let reopened = f.open("Echo");
    let back = f.wait(&events, |c| c.tab == reopened && c.command.is_some());
    assert_eq!(
        command_of(&back).0,
        "claude-gateway",
        "nothing was switched"
    );

    // A switch that can't be written once the turn ends (its command gone meanwhile) leaves the agent running as it
    // was, on its old command.
    install_command(
        &f,
        "claude-doomed",
        "#!/bin/sh\nDEVORA_FAKE_GATEWAY=claude exec claude \"$@\"\n",
    );
    // Past the turn of the restart notice the closed tab's interrupted turn owes.
    let running = f.wait(&events, |c| {
        c.tab == reopened
            && c.phase == ChatPhase::Running
            && restart_notices(c) == 1
            && !c.turn_running
    });
    block_on(
        f.core
            .send_agent_turn(reopened, running.generation, "permission".into()),
    )
    .unwrap();
    f.wait(&events, |c| c.tab == reopened && !c.questions.is_empty());
    let (core, generation) = (f.core.clone(), running.generation);
    let (sent, switched) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(block_on(core.switch_agent_command(
            reopened,
            generation,
            "claude-doomed".into(),
            "gateway/sonnet-fast".into(),
        )));
    });
    f.wait(&events, |c| c.tab == reopened && requested(c));
    fs::remove_file(Path::new(&f.bin).join("claude-doomed")).unwrap();
    block_on(f.core.answer_agent_permission(
        reopened,
        running.generation,
        "question".into(),
        PermissionAnswer::Allow,
    ))
    .unwrap();
    let refused = switched.recv().unwrap().unwrap_err().to_string();
    assert!(refused.contains("claude-doomed"), "{refused}");
    let again = f.wait(&events, |c| {
        c.tab == reopened && c.generation != running.generation && c.phase == ChatPhase::Running
    });
    assert_eq!(command_of(&again).0, "claude-gateway");
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_command_without_the_agents_model_offers_its_models_to_switch_with_and_going_back_restores_the_model(
) {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    // A gateway that lists a model of its own, beside the recording's.
    let acme = f.profile.root.path().join("acme-models.json");
    fs::write(
        &acme,
        r#"[{"value":"acme-1","resolvedModel":"acme-1","displayName":"acme-1"}]"#,
    )
    .unwrap();
    install_command(
        &f,
        "claude-acme",
        &format!(
            "#!/bin/sh\nDEVORA_FAKE_MODELS='{}' exec claude \"$@\"\n",
            acme.display()
        ),
    );
    // It runs Claude Code, without the gateway's model, and finds no session to resume.
    install_command(
        &f,
        "claude-elsewhere",
        "#!/bin/sh\nfor arg in \"$@\"; do [ \"$arg\" = --resume ] && { echo 'No conversation found with session ID: 1c0f' >&2; exit 1; }; done\nexec claude \"$@\"\n",
    );
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    assert!(matches!(
        block_on(
            f.core
                .set_agent_command(tab, chat.generation, "claude-acme".into())
        )
        .unwrap(),
        AgentCommandChange::Applied
    ));
    block_on(f.core.restart_agent(tab, chat.generation)).unwrap();
    let on_acme = f.wait(&events, |c| {
        c.tab == tab && c.generation != chat.generation && c.phase == ChatPhase::Running
    });
    block_on(
        f.core
            .set_agent_model(tab, on_acme.generation, "acme-1".into()),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.tab == tab
            && c.model
                .as_ref()
                .is_some_and(|model| model.set_to == "acme-1")
    });

    let change = block_on(f.core.set_agent_command(
        tab,
        on_acme.generation,
        "claude-elsewhere".into(),
    ))
    .unwrap();
    let AgentCommandChange::ModelNotOffered { model, offered, .. } = change else {
        panic!("applied a command that doesn't offer the agent's model: {change:?}");
    };
    assert_eq!(model, "acme-1");
    let values: Vec<&str> = offered
        .aliases
        .iter()
        .chain(&offered.model_ids)
        .map(|row| row.value.as_str())
        .collect();
    assert!(
        values.contains(&"sonnet") && !values.contains(&"acme-1"),
        "{values:?}"
    );
    assert_eq!(
        command_of(&f.wait(&events, |c| c.tab == tab)).0,
        "claude-acme",
        "nothing was applied"
    );
    let refused = block_on(f.core.switch_agent_command(
        tab,
        on_acme.generation,
        "claude-elsewhere".into(),
        "acme-1".into(),
    ))
    .unwrap_err()
    .to_string();
    assert!(
        refused.contains("doesn't offer the model acme-1"),
        "{refused}"
    );

    // Running: the switch ends the turn and launches again, here through a command that can't resume.
    block_on(f.core.switch_agent_command(
        tab,
        on_acme.generation,
        "claude-elsewhere".into(),
        "sonnet".into(),
    ))
    .unwrap();
    let failed = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    assert_eq!(
        command_of(&failed),
        ("claude-elsewhere".into(), None, Some("claude-acme".into()))
    );

    block_on(f.core.use_previous_agent_command(tab)).unwrap();
    let back = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(command_of(&back), ("claude-acme".into(), None, None));
    let args = latest_launch_args(&f);
    let model = args
        .iter()
        .position(|arg| arg == "--model")
        .map(|at| args[at + 1].as_str());
    assert_eq!(
        model,
        Some("acme-1"),
        "going back takes the model back: {args:?}"
    );
    assert!(args.contains(&"--resume".to_owned()));

    // A switch through a command that resumes: the agent runs both, with the conversation.
    let change = block_on(
        f.core
            .set_agent_command(tab, back.generation, "claude".into()),
    )
    .unwrap();
    assert!(
        matches!(change, AgentCommandChange::ModelNotOffered { .. }),
        "{change:?}"
    );
    block_on(
        f.core
            .switch_agent_command(tab, back.generation, "claude".into(), "sonnet".into()),
    )
    .unwrap();
    let switched = f.wait(&events, |c| {
        c.tab == tab
            && c.generation != back.generation
            && c.phase == ChatPhase::Running
            && c.model
                .as_ref()
                .is_some_and(|model| model.set_to == "sonnet")
    });
    assert_eq!(command_of(&switched), ("claude".into(), None, None));
    let args = latest_launch_args(&f);
    let model = args
        .iter()
        .position(|arg| arg == "--model")
        .map(|at| args[at + 1].as_str());
    assert_eq!(model, Some("sonnet"), "{args:?}");
    assert!(args.contains(&"--resume".to_owned()));
    assert_eq!(reported_until_now(&f), Vec::<String>::new());
}

// A restart is a pause the user asks for with one click, so it stops the agent's background tasks as any pause does,
// and the agent comes back told which were stopped.
#[test]
fn a_restart_with_background_work_running_comes_back_with_the_notice() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    install_command(&f, "claude-gateway", "#!/bin/sh\nexec claude \"$@\"\n");
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    block_on(
        f.core
            .send_agent_turn(tab, chat.generation, "background-work".into()),
    )
    .unwrap();
    f.wait(&events, |c| {
        c.tab == tab
            && !c.turn_running
            && c.items.iter().any(|item| {
                matches!(&item.content, TranscriptContent::User { text, .. } if text == "background-work")
            })
    });
    assert_eq!(restart_notices(&f.wait(&events, |c| c.tab == tab)), 0);

    block_on(
        f.core
            .set_agent_command(tab, chat.generation, "claude-gateway".into()),
    )
    .unwrap();
    block_on(f.core.restart_agent(tab, chat.generation)).unwrap();
    let restarted = f.wait(&events, |c| {
        c.tab == tab && c.generation != chat.generation && restart_notices(c) == 1
    });
    assert_eq!(command_of(&restarted).0, "claude-gateway");
}

// "Couldn't be resumed" is said only when that can be what happened: Claude Code ran and exited before it was ready. A
// changed command that's gone by the restart fails as what it is, with Retry alone: nothing offers to clear a
// conversation that isn't the problem.
#[test]
fn a_changed_command_gone_by_the_restart_fails_plainly_with_no_offer_to_clear() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    install_command(&f, "claude-gateway", "#!/bin/sh\nexec claude \"$@\"\n");
    let tab = echo_with_a_conversation(&f, &events);
    let chat = f.wait(&events, |c| c.tab == tab && c.command.is_some());
    block_on(
        f.core
            .set_agent_command(tab, chat.generation, "claude-gateway".into()),
    )
    .unwrap();
    fs::remove_file(Path::new(&f.bin).join("claude-gateway")).unwrap();

    block_on(f.core.restart_agent(tab, chat.generation)).unwrap();
    let failed = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    let error = failed.error.clone().unwrap();
    assert!(
        error.starts_with("The Claude Code command “claude-gateway” for profile ")
            && error.ends_with("isn't on your login shell's PATH."),
        "{error}"
    );
    assert_eq!(
        command_of(&failed),
        ("claude-gateway".into(), None, None),
        "nothing to revert to is offered, and so nothing to clear"
    );
}

/// The batches of notifications the chat shows, by their rows' text.
fn notifications(chat: &Chat) -> Vec<String> {
    chat.items
        .iter()
        .filter_map(|item| match &item.content {
            TranscriptContent::System {
                kind: SystemKind::Notifications,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

// The user starts a conversation with an agent: it is told, reads it, and answers it, which the user sees unread;
// another agent can't read it, there's no starting one with an agent that doesn't exist, a closed agent hears of it
// once it runs again, and a deleted agent's conversation stays readable while a reply in it is refused.
#[test]
fn the_user_starts_a_conversation_with_an_agent_which_reads_and_answers_it() {
    let f = Fixture::new(true);
    f.create("Vitus");
    f.create("Echo");
    let events = f.core.subscribe_agent_chats().unwrap();
    let vitus = f.open("Vitus");
    let page = devora_core::user_inbox::List {
        profile: None,
        filter: devora_core::user_inbox::Filter::Inbox,
        before: None,
        limit: 10,
    };

    // Not an agent's name: none reaches the disk, `..` and an absolute path (which are directories) included.
    for name in ["Nobody", "..", "Vitus/..", "/tmp", ""] {
        let refused = block_on(f.core.user_inbox_start(
            f.profile.path_string(),
            name.into(),
            "Hello".into(),
            "Anyone?".into(),
        ))
        .err()
        .unwrap_or_else(|| panic!("{name:?} isn't an agent"));
        assert!(
            refused
                .to_string()
                .contains(&format!("no agent named {name} ")),
            "{refused}"
        );
    }
    assert!(
        f.core.user_inbox_list(page.clone()).unwrap().is_empty(),
        "nothing is stored"
    );

    let started = block_on(f.core.user_inbox_start(
        f.profile.path_string(),
        "Vitus".into(),
        // Made one line, as an agent's subject is.
        "Release\n  notes".into(),
        "Could you draft the **0.9** notes?".into(),
    ))
    .unwrap();
    assert_eq!(started.not_told, None);
    let thread = started.thread;
    let rows = f.core.user_inbox_list(page.clone()).unwrap();
    assert_eq!(
        (
            rows[0].thread,
            rows[0].sender.as_str(),
            rows[0].recipient.as_deref(),
            rows[0].unread
        ),
        (thread, "You", Some("Vitus"), false)
    );
    let canonical = fs::canonicalize(&f.profile.path).unwrap();
    assert_eq!(
        rows[0].profile,
        canonical.to_string_lossy(),
        "the agent's canonical profile"
    );

    let chat = f.wait(&events, |c| {
        c.tab == vitus && !notifications(c).is_empty() && !c.turn_running
    });
    let told = notifications(&chat).remove(0);
    assert!(
        told.ends_with(&format!(
            "Your user's inbox\n- The user wrote to you: “Release notes” (thread #{thread}). Read it with read_message, and answer with message_user on thread {thread}."
        )),
        "{told}"
    );
    let read = call_tool(
        &f,
        &events,
        vitus,
        "read_message",
        json!({"thread": thread}),
    );
    assert_eq!(read["is_error"], false, "{read}");
    let text = read["text"].as_str().unwrap();
    assert!(
        text.starts_with(&format!(
            "Conversation {thread} with your user: “Release notes”."
        )) && text.contains("Your user wrote, ")
            && text.ends_with("Could you draft the **0.9** notes?"),
        "{text}"
    );
    let answered = call_tool(
        &f,
        &events,
        vitus,
        "message_user",
        json!({"kind": "fyi", "subject": "Drafted", "body": "In docs/0.9.md.", "thread": thread}),
    );
    assert_eq!(answered["is_error"], false, "{answered}");
    let row = f.core.user_inbox_list(page.clone()).unwrap().remove(0);
    assert_eq!(
        (row.thread, row.sender.as_str(), row.unread, row.messages),
        (thread, "Vitus", true, 2),
        "the agent's answer comes in unread"
    );
    block_on(f.core.user_inbox_reply(thread, "Thanks, open a PR.".into())).unwrap();
    assert_eq!(
        f.core.user_inbox_thread(thread).unwrap().len(),
        3,
        "the user replies as in any conversation"
    );

    // A subject left empty is "[no subject]".
    let untitled = block_on(f.core.user_inbox_start(
        f.profile.path_string(),
        "Vitus".into(),
        " \n ".into(),
        "One more thing.".into(),
    ))
    .unwrap();
    assert_eq!(
        f.core.user_inbox_thread(untitled.thread).unwrap()[0].subject,
        "[no subject]"
    );

    let echo = f.open("Echo");
    for (tool, arguments) in [
        ("read_message", json!({"thread": thread})),
        (
            "message_user",
            json!({"kind": "fyi", "subject": "Me too", "body": "Hi.", "thread": thread}),
        ),
    ] {
        let refused = call_tool(&f, &events, echo, tool, arguments);
        assert_eq!(refused["is_error"], true, "{refused}");
        assert_eq!(
            refused["text"],
            format!("You have no conversation {thread} with your user.")
        );
    }

    // A closed agent hears of a conversation once it runs again.
    f.core
        .dispatch(Command::CloseSession { tab: echo })
        .unwrap();
    let for_echo = block_on(f.core.user_inbox_start(
        f.profile.path_string(),
        "Echo".into(),
        "While you were away".into(),
        "Pick this up.".into(),
    ))
    .unwrap();
    assert_eq!(for_echo.not_told, None, "stored in its queue");
    let echo = f.open("Echo");
    f.wait(&events, |c| {
        c.tab == echo
            && !c.turn_running
            && notifications(c)
                .last()
                .is_some_and(|batch| batch.contains(&format!("(thread #{})", for_echo.thread)))
    });

    // A deleted agent's conversation stays readable; a reply in it is refused, and isn't stored.
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Echo".into()),
    )
    .unwrap();
    assert_eq!(f.core.user_inbox_thread(for_echo.thread).unwrap().len(), 1);
    let refused = block_on(
        f.core
            .user_inbox_reply(for_echo.thread, "Still there?".into()),
    )
    .unwrap_err();
    assert!(
        refused.to_string().contains("Echo no longer exists"),
        "{refused}"
    );
    assert_eq!(f.core.user_inbox_thread(for_echo.thread).unwrap().len(), 1);
    block_on(f.core.shutdown_agents()).unwrap();
}

/// A conversation the user starts is stored even when its agent can't be told (its space held throughout by another
/// holder): it's started, and says why the agent wasn't told, so the UI opens it rather than offering to send again.
#[test]
fn a_conversation_whose_agent_couldnt_be_told_is_still_started_and_says_why() {
    let f = Fixture::new(true);
    f.create("Busy");
    let held = devora_agent_space::Space::open(&f.profile.path, "Busy").unwrap();
    let started = block_on(f.core.user_inbox_start(
        f.profile.path_string(),
        "Busy".into(),
        "Hello".into(),
        "Are you there?".into(),
    ))
    .unwrap();
    drop(held);
    let not_told = started.not_told.expect("its space was held throughout");
    assert!(
        not_told
            .starts_with("Your message is in the conversation, but Busy couldn't be told of it: "),
        "{not_told}"
    );
    assert_eq!(f.core.user_inbox_thread(started.thread).unwrap().len(), 1);
}

// A notification is stored whatever its agent is doing, by whoever holds the agent's space then (the registry for one
// that isn't running, its task while it is held before a launch, its actor while it runs), and never opens or
// launches it. The agent gets what was stored once it runs.
/// Another holder (a paused agent's model being stored, another notification) has the space for a moment: a
/// notification waits it out, rather than failing.
#[test]
fn a_notification_waits_out_a_moment_another_holder_has_the_space() {
    let f = Fixture::new(true);
    f.create("Busy");
    let held = devora_agent_space::Space::open(&f.profile.path, "Busy").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
    });
    block_on(f.core.notify_agent(
        f.profile.path_string(),
        "Busy".into(),
        "PR #7".into(),
        "while it was held".into(),
        None,
    ))
    .unwrap();
    release.join().unwrap();
}

#[test]
fn a_notification_is_stored_however_its_agent_stands_and_delivered_once_it_runs() {
    let mut f = Fixture::new(true);
    let notify = |f: &Fixture, name: &str, line: &str| {
        block_on(f.core.notify_agent(
            f.profile.path_string(),
            name.into(),
            "PR #7".into(),
            line.into(),
            None,
        ))
    };
    assert!(notify(&f, "Nobody", "for no one").is_err());
    assert!(!f.profile.path.join("agent-spaces/Nobody").exists());

    f.create("Inbox");
    notify(&f, "Inbox", "never opened").unwrap();
    assert_eq!(f.launches(), 0, "a notification launches nothing");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Inbox");
    let delivered = |count: usize| {
        move |c: &Chat| c.tab == tab && notifications(c).len() == count && !c.turn_running
    };
    let chat = f.wait(&events, delivered(1));
    assert!(notifications(&chat)[0].ends_with("PR #7\n- never opened"));

    notify(&f, "Inbox", "running").unwrap();
    let chat = f.wait(&events, delivered(2));
    assert!(notifications(&chat)[1].ends_with("- running"));

    f.core
        .dispatch(Command::SetGlobalPaused { paused: true })
        .unwrap();
    f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Paused && is_held(c)
    });
    notify(&f, "Inbox", "held while it ran").unwrap();
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Paused && is_held(c)
    });
    // Its task holds its space now, waiting out the hold.
    notify(&f, "Inbox", "held before its launch").unwrap();
    f.core
        .dispatch(Command::SetGlobalPaused { paused: false })
        .unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab
            && !c.turn_running
            && notifications(c)
                .last()
                .is_some_and(|batch| batch.contains("held before its launch"))
    });
    assert!(
        notifications(&chat).last().unwrap().ends_with(
            "2 notifications to the agent:\n\nPR #7\n- held while it ran\n- held before its launch"
        ),
        "{:?}",
        notifications(&chat)
    );

    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    notify(&f, "Inbox", "its tab closed").unwrap();
    let tab = f.open("Inbox");
    f.wait(&events, |c| {
        c.tab == tab
            && !c.turn_running
            && notifications(c)
                .last()
                .is_some_and(|batch| batch.ends_with("- its tab closed"))
    });
    block_on(f.core.shutdown_agents()).unwrap();
}

// The user sets an agent's GitHub identity, whatever it is doing: on a paused agent, and on a running one through its
// actor; a pasted secret goes to the keychain (the test run's memory one) under the agent's name.
#[test]
fn an_agents_github_identity_is_set_read_and_removed_whether_it_runs_or_not() {
    let f = Fixture::new(false);
    f.create("Delta");
    let read = || {
        block_on(
            f.core
                .agent_github_identity(f.profile.path_string(), "Delta".into()),
        )
        .unwrap()
    };
    let set = |identity: Option<AgentGitHubIdentity>| {
        block_on(f.core.set_agent_github_identity(
            f.profile.path_string(),
            "Delta".into(),
            identity,
        ))
        .unwrap()
    };
    assert_eq!(read(), None);
    let token = AgentGitHubIdentity::Token {
        secret: AgentSecret::File {
            path: "~/.config/delta/token".into(),
        },
    };
    set(Some(token.clone()));
    assert_eq!(read(), Some(token));

    let tab = f.open("Delta");
    let events = f.core.subscribe_agent_chats().unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let stored = f
        .core
        .store_github_secret(
            "Delta".into(),
            "-----BEGIN RSA PRIVATE KEY-----\n…\n".into(),
        )
        .unwrap();
    let AgentSecret::Keychain { service, account } = stored.clone() else {
        panic!("{stored:?}")
    };
    assert_eq!(service, GITHUB_SECRET_SERVICE);
    assert!(account.starts_with("Delta-"), "{account}");
    let app = AgentGitHubIdentity::App {
        app_id: 42,
        secret: stored.clone(),
    };
    set(Some(app.clone()));
    assert_eq!(read(), Some(app));
    set(None);
    assert_eq!(read(), None);

    // Save's check reads the secret as the polls will, and refuses what they couldn't use.
    let file = f.profile.root.path().join("token");
    fs::write(&file, "ghp_x\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let path = file.display().to_string();
    let refused = block_on(
        f.core
            .check_github_secret(AgentSecret::File { path: path.clone() }),
    )
    .unwrap_err();
    assert!(refused.to_string().contains("chmod 600"), "{refused}");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    block_on(f.core.check_github_secret(AgentSecret::File { path })).unwrap();
    block_on(f.core.check_github_secret(stored.clone())).unwrap();
    // A sheet cancelled, or a dialog given up before its agent exists, removes the item it made.
    f.core.remove_github_secret(account).unwrap();
    let gone = block_on(f.core.check_github_secret(stored)).unwrap_err();
    assert!(gone.to_string().contains("there is no"), "{gone}");
}

/// Has the agent on `tab` call one of Devora's tools through the fake CLI, and returns what the tool answered (its
/// `is_error` and `text`), once the call's turn has ended.
fn call_tool(
    f: &Fixture,
    events: &Arc<ChatSubscription>,
    tab: u64,
    tool: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let report = f.profile.root.path().join("report.jsonl");
    let answered = |entries: &[u8]| -> Vec<serde_json::Value> {
        String::from_utf8_lossy(entries)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|entry| entry["kind"] == "tool_answered" && entry["tool"] == tool)
            .collect()
    };
    let before = answered(&fs::read(&report).unwrap_or_default()).len();
    let chat = f.wait(events, |c| {
        c.tab == tab && c.phase == ChatPhase::Running && !c.turn_running
    });
    block_on(f.core.send_agent_turn(
        tab,
        chat.generation,
        format!("devora-tool:{tool} {arguments}"),
    ))
    .unwrap();
    f.wait(events, |c| {
        c.tab == tab
            && !c.turn_running
            && answered(&fs::read(&report).unwrap_or_default()).len() > before
    });
    answered(&fs::read(&report).unwrap())[before].clone()
}

// Claude Code messages of known kinds that don't decode: each agent's chat shows each one, once per kind and subtype,
// and the user is asked to report each problem once in the app's run, whichever agent hit it, by Devora itself.
#[test]
fn a_protocol_drift_asks_the_user_once_per_problem_to_report_it() {
    let f = Fixture::new(true);
    f.create("Vitus");
    f.create("Echo");
    let events = f.core.subscribe_agent_chats().unwrap();
    let drift_rows = |chat: &Chat| {
        chat.items
            .iter()
            .filter(|item| {
                matches!(
                    item.content,
                    TranscriptContent::System {
                        kind: SystemKind::ProtocolDrift,
                        ..
                    }
                )
            })
            .count()
    };
    let page = devora_core::user_inbox::List {
        profile: None,
        filter: devora_core::user_inbox::Filter::Inbox,
        before: None,
        limit: 10,
    };
    for name in ["Vitus", "Echo"] {
        let tab = f.open(name);
        let chat = f.wait(&events, |c| {
            c.tab == tab && c.phase == ChatPhase::Running && !c.turn_running
        });
        block_on(f.core.send_agent_turn(tab, chat.generation, "drift".into())).unwrap();
        // The fake's drift turn: assistant messages that don't fit in two ways and an init without its session, which
        // are drift, and a kind and two subtypes Devora doesn't know, which are only logged.
        // The turn's end comes after its messages, so by then each report has gone out.
        f.wait(&events, |c| {
            c.tab == tab && drift_rows(c) == 3 && !c.turn_running
        });
        let rows = f.core.user_inbox_list(page.clone()).unwrap();
        assert_eq!(rows.len(), 3, "{name}: {rows:?}");
        for row in &rows {
            assert_eq!(row.sender_kind, devora_core::user_inbox::SenderKind::Devora);
            assert_eq!(row.sender, "Devora");
            assert_eq!(row.kind, Some(devora_core::user_inbox::MessageKind::Fyi));
        }
    }
    let rows = f.core.user_inbox_list(page).unwrap();
    let thread = rows
        .iter()
        .find(|row| row.preview.contains("(subtype `init`)"))
        .unwrap()
        .thread;
    let body = &f.core.user_inbox_thread(thread).unwrap()[0].body;
    assert!(
        body.contains(&format!("- Devora: {}", env!("CARGO_PKG_VERSION"))),
        "{body}"
    );
    assert!(
        block_on(f.core.user_inbox_reply(thread, "Filed.".into())).is_err(),
        "a report is no agent's conversation"
    );
}

// The user inbox end to end: an agent asks its user through `message_user`, the reply goes into the conversation and
// tells the agent, which reads it with `read_message`; another agent can't read that conversation, and an agent that
// was deleted gets no reply.
#[test]
fn an_agent_asks_the_user_the_user_replies_and_the_agent_reads_the_reply() {
    let f = Fixture::new(true);
    f.create("Vitus");
    f.create("Echo");
    let events = f.core.subscribe_agent_chats().unwrap();
    let vitus = f.open("Vitus");

    let asked = call_tool(
        &f,
        &events,
        vitus,
        "message_user",
        json!({"kind": "question", "subject": "What next?", "body": "#349 is merged. **What next?**"}),
    );
    assert_eq!(asked["is_error"], false, "{asked}");
    let page = devora_core::user_inbox::List {
        profile: None,
        filter: devora_core::user_inbox::Filter::Inbox,
        before: None,
        limit: 10,
    };
    let rows = f.core.user_inbox_list(page.clone()).unwrap();
    assert_eq!(rows.len(), 1);
    let thread = rows[0].thread;
    assert!(
        asked["text"]
            .as_str()
            .unwrap()
            .contains(&format!("thread {thread}")),
        "{asked}"
    );
    assert_eq!(
        (rows[0].sender.as_str(), rows[0].subject.as_str()),
        ("Vitus", "What next?")
    );
    assert_eq!(
        rows[0].kind,
        Some(devora_core::user_inbox::MessageKind::Question)
    );
    let canonical = fs::canonicalize(&f.profile.path).unwrap();
    assert_eq!(
        rows[0].profile,
        canonical.to_string_lossy(),
        "the agent's own, canonical profile"
    );

    block_on(f.core.user_inbox_reply(thread, "Take #329, please.".into())).unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == vitus && !notifications(c).is_empty() && !c.turn_running
    });
    let told = notifications(&chat).remove(0);
    assert!(
        told.ends_with(&format!(
            "Your user's inbox\n- The user replied to “What next?” (thread #{thread}). Read it with read_message."
        )),
        "{told}"
    );
    let read = call_tool(
        &f,
        &events,
        vitus,
        "read_message",
        json!({"thread": thread}),
    );
    assert_eq!(read["is_error"], false, "{read}");
    let text = read["text"].as_str().unwrap();
    assert!(
        text.contains("You asked, ") && text.contains("#349 is merged. **What next?**"),
        "{text}"
    );
    assert!(
        text.contains("Your user replied, ") && text.ends_with("Take #329, please."),
        "{text}"
    );

    let followed = call_tool(
        &f,
        &events,
        vitus,
        "message_user",
        json!({"kind": "fyi", "subject": "On it", "body": "Starting #329.", "thread": thread}),
    );
    assert_eq!(followed["is_error"], false, "{followed}");
    assert_eq!(
        f.core.user_inbox_thread(thread).unwrap().len(),
        3,
        "a follow-up joins the conversation"
    );

    let echo = f.open("Echo");
    for (tool, arguments) in [
        ("read_message", json!({"thread": thread})),
        (
            "message_user",
            json!({"kind": "fyi", "subject": "Me too", "body": "Hi.", "thread": thread}),
        ),
    ] {
        let refused = call_tool(&f, &events, echo, tool, arguments);
        assert_eq!(refused["is_error"], true, "{refused}");
        assert_eq!(
            refused["text"],
            format!("You have no conversation {thread} with your user.")
        );
    }
    let echoed = call_tool(
        &f,
        &events,
        echo,
        "message_user",
        json!({"kind": "fyi", "subject": "Done", "body": "Done."}),
    );
    assert_eq!(echoed["is_error"], false, "{echoed}");
    let echo_thread = f.core.user_inbox_list(page).unwrap()[0].thread;
    block_on(
        f.core
            .delete_agent_space(f.profile.path_string(), "Echo".into()),
    )
    .unwrap();
    let refused = block_on(f.core.user_inbox_reply(echo_thread, "Thanks.".into())).unwrap_err();
    assert!(
        refused.to_string().contains("Echo no longer exists"),
        "{refused}"
    );
    assert_eq!(
        f.core.user_inbox_thread(echo_thread).unwrap().len(),
        1,
        "the refused reply isn't stored"
    );

    // A paused agent hears of a reply once it runs again.
    f.core
        .dispatch(Command::CloseSession { tab: vitus })
        .unwrap();
    block_on(f.core.user_inbox_reply(thread, "And then #330.".into())).unwrap();
    let vitus = f.open("Vitus");
    f.wait(&events, |c| {
        c.tab == vitus
            && !c.turn_running
            && notifications(c)
                .last()
                .is_some_and(|batch| batch.contains(&format!("(thread #{thread})")))
    });
    block_on(f.core.shutdown_agents()).unwrap();
}

// The memory core's SessionStart hook, through the app's IPC server. Claude Code runs it before it answers `initialize`
// (the fake does too, with DEVORA_FAKE_SESSION_START_HOOKS), so the registry answers it while the launch still waits,
// from what the launch read, and the agent starts with its core; at a compaction, from what the actor's boundaries
// published. The stand-in `debi` asks as the real one
// does (`debi`'s `agent.rs`, tested on its own).
#[test]
fn an_agents_memory_core_hook_is_answered_by_the_app_during_its_launch_and_after_each_compaction() {
    let f = Fixture::new(false);
    f.create("Delta");
    let core = f.profile.path.join("agent-spaces/Delta/memory/README.md");
    fs::create_dir_all(core.parent().unwrap()).unwrap();
    fs::write(&core, "# Delta's memory\n- a rule\n").unwrap();
    install_command(
        &f,
        "debi",
        "#!/usr/bin/env python3\n\
         import json, os, sys, urllib.request\n\
         assert sys.argv[1:] == ['agent', 'memory-core'], sys.argv\n\
         source = json.load(sys.stdin)['source']\n\
         ask = json.dumps({'key': os.environ['DEVORA_AGENT_KEY'], 'source': source}).encode()\n\
         url = 'http://127.0.0.1:' + os.environ['DEVORA_IPC_PORT'] + '/agent/memory-core'\n\
         print(json.load(urllib.request.urlopen(urllib.request.Request(url, data=ask, method='POST')))['text'], end='')\n",
    );
    let mut launch = f.launch();
    launch
        .environment
        .insert("DEVORA_FAKE_SESSION_START_HOOKS".into(), "1".into());
    let tab = block_on(
        f.core
            .open_with(f.profile.path_string(), "Delta".into(), launch),
    )
    .unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let hooks = || -> Vec<serde_json::Value> {
        f.report()
            .into_iter()
            .filter(|entry| {
                entry["kind"] == "session-start-hook"
                    && entry["command"] == "debi agent memory-core"
            })
            .collect()
    };
    let started = hooks();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0]["code"], 0, "{}", started[0]);
    assert_eq!(
        started[0]["stdout"],
        "Your memory core (memory/README.md), which Devora loads at every session start and after every \
         compaction:\n\n# Delta's memory\n- a rule\n"
    );

    // Over budget from here: each compaction's hook runs just before its boundary, so it shows the budget the boundary
    // before it counted, which reaches the registry from the running actor.
    fs::write(&core, "o".repeat(5000)).unwrap();
    for compactions in 1..=3 {
        block_on(
            f.core
                .send_agent_turn(tab, chat.generation, "/compact".into()),
        )
        .unwrap();
        f.wait(&events, |c| {
            c.tab == tab && !c.turn_running && hooks().len() == 1 + compactions
        });
    }
    let compacted = hooks();
    let warning = "Your memory core is 5000 bytes, over its 4 KB budget";
    let told = "Devora told your user about this in their inbox (thread ";
    for (hook, tells) in compacted[1..].iter().zip([false, false, true]) {
        assert_eq!(hook["source"], "compact");
        let stdout = hook["stdout"].as_str().unwrap();
        assert!(stdout.contains(warning), "{stdout}");
        assert_eq!(stdout.contains(told), tells, "{stdout}");
    }
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_change_to_the_instructions_shows_pending_in_the_chat_and_the_user_can_ask_the_agent_to_refresh(
) {
    let f = Fixture::new(true);
    f.create("Pending");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Pending");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert!(!chat.instructions.pending);

    f.core
        .write_knowledge_base(
            f.profile.path_string(),
            None,
            Some(crate::knowledge_bases::KnowledgeBase {
                location: crate::knowledge_bases::KnowledgeBaseLocation::Folder {
                    path: f.profile.path_string(),
                },
                purpose: "The team's rules.".into(),
                contribute: "Read only.".into(),
            }),
        )
        .unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && c.instructions.pending && notifications(c).len() == 1 && !c.turn_running
    });
    assert!(notifications(&chat)[0].contains(devora_agent_space::refresh::NOTICE_LINE));
    assert_eq!(chat.instructions.failure, None);

    block_on(f.core.ask_agent_session_refresh(tab, chat.generation)).unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && notifications(c).len() == 2 && !c.turn_running
    });
    assert!(notifications(&chat)[1].contains(devora_agent_space::session_refresh::USER_ASKS_LINE));

    // The agent ends its session: the registry launches it again at once, into the new one, which runs on the
    // current instructions.
    block_on(f.core.send_agent_turn(
        tab,
        chat.generation,
        r#"devora-tool:refresh_session {"handoff":"Next: PR 610 waits for CI."}"#.into(),
    ))
    .unwrap();
    let refreshed = f.wait(&events, |c| {
        c.tab == tab
            && c.generation > chat.generation
            && c.phase == ChatPhase::Running
            && !c.turn_running
            && !c.instructions.pending
            && c.items.iter().any(|item| {
                matches!(
                    &item.content,
                    TranscriptContent::System {
                        kind: SystemKind::SessionRefresh,
                        ..
                    }
                )
            })
    });

    f.core
        .pause_agent_after_turn(tab, refreshed.generation)
        .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    assert!(block_on(f.core.ask_agent_session_refresh(tab, refreshed.generation)).is_err());
}

#[test]
fn a_compaction_on_older_instructions_relaunches_the_agent_and_compacts_there() {
    let f = Fixture::new(true);
    f.create("Stale");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Stale");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    f.wait(&events, |c| {
        c.tab == tab && !c.turn_running && has_message(c, "result")
    });
    f.core
        .write_knowledge_base(
            f.profile.path_string(),
            None,
            Some(crate::knowledge_bases::KnowledgeBase {
                location: crate::knowledge_bases::KnowledgeBaseLocation::Folder {
                    path: f.profile.path_string(),
                },
                purpose: "The team's rules.".into(),
                contribute: "Read only.".into(),
            }),
        )
        .unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && c.instructions.pending && !c.turn_running
    });

    block_on(f.core.compact_agent_now(tab, chat.generation)).unwrap();
    let compacted = f.wait(&events, |c| {
        c.tab == tab
            && c.generation > chat.generation
            && c.phase == ChatPhase::Running
            && !c.turn_running
            && !c.instructions.pending
            && c.context.is_some_and(|c| c.compaction == CompactionProgress::Idle)
            && c.items.iter().any(|item| matches!(&item.content, TranscriptContent::System { kind: SystemKind::Compaction, text, .. } if text.contains("Devora compacts")))
    });
    assert!(compacted.items.iter().any(|item| matches!(&item.content, TranscriptContent::System { text, .. } if text == devora_agent_space::RELAUNCH_TO_COMPACT)));
}

#[test]
fn the_users_pause_wins_over_a_session_refresh_and_their_resume_starts_the_new_session() {
    let mut f = Fixture::new(true);
    f.create("Refreshing");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Refreshing");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    let launches = f.launches();

    // The user pauses during the turn in which the agent ends its session for a new one.
    block_on(f.core.send_agent_turn(
        tab,
        chat.generation,
        r#"devora-tool:refresh_session {"handoff":"Next: PR 610 waits for CI."}"#.into(),
    ))
    .unwrap();
    f.core.pause_agent_after_turn(tab, chat.generation).unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    // Every owner's loop has ended here, its relaunch decided.
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    assert_eq!(f.launches(), launches, "the pause wins: no relaunch");

    // It stays paused across a restart, and the user's resume starts the new session from the stored handoff.
    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    assert_eq!(f.launches(), launches);
    assert_eq!(f.open("Refreshing"), tab);
    f.wait(&events, |c| {
        c.tab == tab
            && c.phase == ChatPhase::Running
            && !c.turn_running
            && c.items.iter().any(|item| {
                matches!(
                    &item.content,
                    TranscriptContent::System {
                        kind: SystemKind::SessionRefresh,
                        ..
                    }
                )
            })
    });
    assert_eq!(f.launches(), launches + 1);
    block_on(f.core.shutdown_agents()).unwrap();
}

impl Fixture {
    /// Registers the profile, gives it a template made of the intro and the custom sections alone, and sets the
    /// global intro and the profile's custom sections, as a config from before the inventory has them.
    /// Lists the fixture's profile in the global config, as the migrations find profiles.
    fn list_profile(&self) {
        let mut global: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&self.config).unwrap()).unwrap();
        global["profiles"] = json!([self.profile.path_string()]);
        fs::write(&self.config, global.to_string()).unwrap();
    }

    fn sections_from_before(&self) {
        let mut global: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&self.config).unwrap()).unwrap();
        global["profiles"] = json!([self.profile.path_string()]);
        global["agent"] = json!({"inputs": {"intro": "The global intro."}});
        fs::write(&self.config, global.to_string()).unwrap();
        fs::write(
            self.profile.path.join("instructions.md"),
            "{{intro}}|{{custom.sections}}",
        )
        .unwrap();
        let config = self.profile.path.join("config.json");
        let mut profile: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        profile["agent"] = json!({"template-file": "instructions.md", "custom-sections": "The profile's sections."});
        fs::write(config, profile.to_string()).unwrap();
    }

    /// Creates an agent, then makes its form one from before the inventory, with `own` as its own inputs.
    fn create_from_before(&self, name: &str, own: serde_json::Value) {
        self.create_with_old_form(name, own, true);
    }

    /// Creates an agent, then makes its form one from before the inventory with `inputs`, which are its own values
    /// alone or, without `own_inputs`, a full copy of what its creation form showed, as an agent's from before that.
    fn create_with_old_form(&self, name: &str, inputs: serde_json::Value, own_inputs: bool) {
        self.create(name);
        let database = self
            .profile
            .path
            .join("agent-spaces")
            .join(name)
            .join(".agent-space.db");
        let connection = rusqlite::Connection::open(database).unwrap();
        connection
            .execute(
                "UPDATE space SET form=json_set(json_remove(form, '$.sections'), '$.inputs', json(?1)), own_inputs=?2",
                rusqlite::params![inputs.to_string(), own_inputs],
            )
            .unwrap();
    }

    /// The agent's instructions as they render now, read from its space as its next launch would.
    fn rendered(&self, name: &str) -> String {
        let log =
            devora_core::log::Log::open(&self.profile.root.path().join("render.log")).unwrap();
        let mut space = devora_agent_space::Space::open(&self.profile.path, name).unwrap();
        space
            .current_instructions(Path::new(&self.config), &log)
            .unwrap()
    }

    fn sections(&self, profile: Option<String>) -> Vec<(String, Vec<String>)> {
        self.core
            .list_prompt_sections(profile)
            .unwrap()
            .into_iter()
            .map(|section| (section.name, section.used_by))
            .collect()
    }

    fn agent_config(&self, file: &Path) -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(file).unwrap()).unwrap()
            ["agent"]
            .clone()
    }
}

#[test]
fn the_migration_turns_the_configs_intro_and_sections_into_entries_and_keeps_every_prompt() {
    let f = Fixture::new(false);
    f.sections_from_before();
    f.create_from_before("Follows", json!({}));
    f.create_from_before("OwnIntro", json!({"intro": "Its own intro."}));
    f.create_from_before(
        "OwnSections",
        json!({"custom.sections": "Its own sections."}),
    );
    let before = [
        ("Follows", "The global intro.|The profile's sections.\n"),
        ("OwnIntro", "Its own intro.|The profile's sections.\n"),
        ("OwnSections", "The global intro.|Its own sections.\n"),
    ];
    for (name, text) in before {
        assert_eq!(f.rendered(name), text, "{name}, from before");
    }

    for run in ["first", "second"] {
        block_on(f.core.migrate_prompt_sections()).unwrap();
        for (name, text) in before {
            assert_eq!(
                f.rendered(name),
                text,
                "{name} renders as it did, after the {run} run"
            );
        }
        assert_eq!(
            f.sections(None),
            [(
                "Intro".into(),
                vec![
                    format!(
                        "{}/Follows",
                        f.profile.path.file_name().unwrap().to_string_lossy()
                    ),
                    format!(
                        "{}/OwnSections",
                        f.profile.path.file_name().unwrap().to_string_lossy()
                    )
                ]
            )],
            "after the {run} run"
        );
        assert_eq!(
            f.sections(Some(f.profile.path_string())),
            [
                (
                    "Custom sections".into(),
                    vec!["Follows".to_string(), "OwnIntro".to_string()]
                ),
                (
                    "OwnSections's sections".into(),
                    vec!["OwnSections".to_string()]
                ),
            ],
            "after the {run} run"
        );
    }
    assert_eq!(
        f.agent_config(Path::new(&f.config)),
        json!({}),
        "the global intro is gone from the config"
    );
    assert_eq!(
        f.agent_config(&f.profile.path.join("config.json")),
        json!({"template-file": "instructions.md"}),
        "and so are the profile's sections"
    );
}

#[test]
fn the_configs_keys_stay_until_every_agent_is_migrated_and_an_agent_made_meanwhile_keeps_its_prompt(
) {
    let f = Fixture::new(false);
    f.sections_from_before();
    f.create_from_before("Busy", json!({}));

    // A space another holder has can't be migrated, so the keys stay for the next start.
    let held = devora_agent_space::Space::open(&f.profile.path, "Busy").unwrap();
    block_on(f.core.migrate_prompt_sections()).unwrap();
    assert_eq!(
        f.agent_config(&f.profile.path.join("config.json"))["custom-sections"],
        "The profile's sections."
    );
    assert_eq!(
        f.agent_config(Path::new(&f.config))["inputs"]["intro"],
        "The global intro."
    );
    drop(held);

    // Made after the upgrade, it has no intro and no sections, whatever the config still says.
    f.create("New");
    assert_eq!(f.rendered("New"), "|\n");

    block_on(f.core.migrate_prompt_sections()).unwrap();
    assert_eq!(
        f.rendered("Busy"),
        "The global intro.|The profile's sections.\n"
    );
    assert_eq!(
        f.rendered("New"),
        "|\n",
        "the second run leaves a form made since alone"
    );
    assert_eq!(
        f.agent_config(&f.profile.path.join("config.json")),
        json!({"template-file": "instructions.md"})
    );
}

#[test]
fn a_global_intro_no_profile_follows_becomes_a_global_entry_before_it_leaves_the_config() {
    let f = Fixture::new(false);
    f.sections_from_before();
    let config = f.profile.path.join("config.json");
    let mut profile: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    profile["agent"]["intro"] = json!("The profile's intro.");
    fs::write(&config, profile.to_string()).unwrap();
    f.create_from_before("Follows", json!({}));

    block_on(f.core.migrate_prompt_sections()).unwrap();
    assert_eq!(
        f.sections(None),
        [("Intro".into(), vec![])],
        "the global intro is kept, though nothing links to it"
    );
    assert_eq!(
        f.core.read_prompt_section(None, "Intro".into()).unwrap(),
        "The global intro."
    );
    assert_eq!(
        f.rendered("Follows"),
        "The profile's intro.|The profile's sections.\n"
    );
    assert_eq!(f.agent_config(Path::new(&f.config)), json!({}));
}

#[test]
fn a_form_that_kept_full_copies_migrates_to_links_and_one_from_before_the_intro_keeps_its_prompt() {
    let f = Fixture::new(false);
    f.sections_from_before();
    // What the creation form showed, copied whole, as every agent's from before it kept only its own values.
    f.create_with_old_form(
        "Copied",
        json!({"intro": "The global intro.", "custom.sections": "The profile's sections."}),
        false,
    );
    // From before the intro: what composed it then.
    f.create_with_old_form(
        "BeforeIntro",
        json!({"role.details": "A reviewer.", "user.details": "The user.", "custom.sections": "The profile's sections."}),
        false,
    );

    block_on(f.core.migrate_prompt_sections()).unwrap();
    let profile_name = f
        .profile
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        f.sections(None),
        [("Intro".into(), vec![format!("{profile_name}/Copied")])],
        "a copy of the config's intro follows the entry it became"
    );
    assert_eq!(
        f.sections(Some(f.profile.path_string())),
        [(
            "Custom sections".into(),
            vec!["BeforeIntro".to_string(), "Copied".to_string()]
        )],
        "a copy of the config's sections follows its entry, with no entry of its own"
    );
    assert_eq!(
        f.rendered("Copied"),
        "The global intro.|The profile's sections.\n"
    );
    assert_eq!(
        f.rendered("BeforeIntro"),
        "A reviewer.\n\nThe user.|The profile's sections.\n",
        "the intro its details composed is its own, byte for byte"
    );
}

#[test]
fn instructions_are_set_only_once_migrated_and_a_dropped_link_forgets_its_text() {
    use crate::prompt_sections::{AgentSections, PromptSectionLink, PromptSectionScope};
    let f = Fixture::new(false);
    f.sections_from_before();
    f.create_from_before("Follows", json!({}));
    let none = || AgentSections {
        intro_entry: None,
        intro: None,
        sections: vec![],
        template: None,
    };

    // Unmigrated, its links aren't known: what the sheet showed isn't what it follows.
    let held = devora_agent_space::Space::open(&f.profile.path, "Follows").unwrap();
    block_on(f.core.migrate_prompt_sections()).unwrap();
    drop(held);
    assert!(f
        .core
        .agent_sections(f.profile.path_string(), "Follows".into())
        .is_err());
    assert!(block_on(
        f.core
            .set_agent_sections(f.profile.path_string(), "Follows".into(), none())
    )
    .is_err());
    assert_eq!(
        f.rendered("Follows"),
        "The global intro.|The profile's sections.\n"
    );

    block_on(f.core.migrate_prompt_sections()).unwrap();
    f.rendered("Follows");
    let kept = || -> i64 {
        rusqlite::Connection::open(f.profile.path.join("agent-spaces/Follows/.agent-space.db"))
            .unwrap()
            .query_row("SELECT count(*) FROM section_texts", [], |row| row.get(0))
            .unwrap()
    };
    assert_eq!(kept(), 2, "the intro's text and the sections'");
    block_on(f.core.set_agent_sections(
        f.profile.path_string(),
        "Follows".into(),
        AgentSections {
            sections: vec![PromptSectionLink {
                scope: PromptSectionScope::Profile,
                name: "Custom sections".into(),
            }],
            ..none()
        },
    ))
    .unwrap();
    assert_eq!(kept(), 1, "the intro it no longer links to is forgotten");
    assert_eq!(f.rendered("Follows"), "|The profile's sections.\n");
}

#[test]
fn the_instructions_sheets_preview_is_what_the_agent_is_told_once_saved() {
    use crate::prompt_sections::{AgentSections, PromptSectionLink, PromptSectionScope};
    let f = Fixture::new(false);
    f.sections_from_before();
    f.create("Keeper");
    fs::write(
        f.profile.path.join("instructions.md"),
        "{{intro}}|{{custom.sections}}|{{space.repos}}|{{note}}",
    )
    .unwrap();
    // Its repos, and an input of its own the sheet doesn't show, which setting its sections leaves alone.
    rusqlite::Connection::open(
        f.profile
            .path
            .join("agent-spaces/Keeper/.agent-space.db"),
    )
    .unwrap()
    .execute(
        "UPDATE space SET form=json_set(form, '$.repos', json('[\"~/work/devora\"]'), '$.inputs.note', 'Its own note.')",
        [],
    )
    .unwrap();
    f.core
        .save_prompt_section(
            Some(f.profile.path_string()),
            "Style".into(),
            "Be brief.".into(),
        )
        .unwrap();
    let sections = AgentSections {
        intro_entry: None,
        intro: Some("Its intro.".into()),
        sections: vec![PromptSectionLink {
            scope: PromptSectionScope::Profile,
            name: "Style".into(),
        }],
        template: None,
    };

    let preview = f
        .core
        .agent_sections_preview(f.profile.path_string(), "Keeper".into(), sections.clone())
        .unwrap();
    assert_eq!(
        preview,
        "Its intro.|Be brief.|~/work/devora|Its own note.\n"
    );
    block_on(
        f.core
            .set_agent_sections(f.profile.path_string(), "Keeper".into(), sections),
    )
    .unwrap();
    assert_eq!(f.rendered("Keeper"), preview);
}

#[test]
fn renaming_an_entry_follows_it_in_a_running_agents_links_and_keeps_its_instructions() {
    let f = Fixture::new(false);
    f.sections_from_before();
    let profile = Some(f.profile.path_string());
    f.core
        .save_prompt_section(
            profile.clone(),
            "Rules".into(),
            "## Rules\n\nOne at a time.\n".into(),
        )
        .unwrap();
    let link = |name: &str| crate::prompt_sections::PromptSectionLink {
        scope: crate::prompt_sections::PromptSectionScope::Profile,
        name: name.into(),
    };
    f.create_form(AgentCreationForm {
        name: "Linked".into(),
        repos: vec![],
        inputs: HashMap::new(),
        keep_coding_instructions: true,
        model: None,
        github_identity: None,
        intro_entry: None,
        sections: vec![link("rules")],
        template: None,
    });
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Linked");
    f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Running && !c.turn_running
    });

    let unreached = block_on(f.core.rename_prompt_section(
        profile.clone(),
        "RULES".into(),
        "House rules".into(),
    ))
    .unwrap();
    assert!(unreached.is_empty());
    assert_eq!(
        f.core
            .agent_sections(f.profile.path_string(), "Linked".into())
            .unwrap()
            .sections,
        [link("House rules")]
    );
    assert_eq!(
        f.sections(profile.clone()),
        [("House rules".into(), vec!["Linked".to_string()])]
    );

    // The same text under the new name: nothing changed for the agent to refresh to.
    let chat = f.wait(&events, |c| c.tab == tab);
    assert!(!chat.instructions.pending);

    // Removed, it keeps its text, and the chat says it's missing.
    f.core
        .remove_prompt_section(profile.clone(), "House rules".into())
        .unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && !c.instructions.missing.is_empty()
    });
    let missing = &chat.instructions.missing[0];
    assert_eq!(
        (missing.name.as_str(), missing.global),
        ("House rules", false)
    );
    assert!(missing.kept_from.is_some());
    assert!(!chat.instructions.pending, "its text is the same");
    block_on(f.core.shutdown_agents()).unwrap();
    events.close().unwrap();
    assert_eq!(f.rendered("Linked"), "|## Rules\n\nOne at a time.\n");
}

/// Makes the agents' `claude` the fake CLI reporting a plan's limits (`fake_cli.py`'s DEVORA_FAKE_PLAN), each agent as
/// `set_plan` last set it, else as `fallback`: the environment it runs with, read at each launch.
fn report_plans(f: &Fixture, fallback: &str) {
    let real = Path::new(&f.bin).join("claude-real");
    let source = include_str!("../../../devora-agent/tests/support/fake_cli.py")
        .split_once('\n')
        .unwrap()
        .1;
    devora_test_programs::write_python_program(&real, source);
    let plans = plans_directory(f);
    fs::create_dir_all(&plans).unwrap();
    install_command(
        f,
        "claude",
        &format!(
            "#!/bin/sh\nplan='{}'/\"$(basename \"$PWD\")\"\nif [ -f \"$plan\" ]; then export $(cat \"$plan\"); else export {fallback}; fi\nexec '{}' \"$@\"\n",
            plans.display(),
            real.display()
        ),
    );
}

fn plans_directory(f: &Fixture) -> std::path::PathBuf {
    f.profile.root.path().join("plans")
}

fn set_plan(f: &Fixture, agent: &str, plan: &str) {
    fs::write(plans_directory(f).join(agent), plan).unwrap();
}

fn usage_asked(f: &Fixture) -> usize {
    fs::read_to_string(f.profile.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .filter(|line| line.contains(r#""kind": "get_usage_asked""#))
        .count()
}

fn plan_labels(chat: &Chat) -> Vec<(String, u8)> {
    chat.plan
        .windows
        .iter()
        .map(|window| (window.label.clone(), window.percent))
        .collect()
}

/// Has the agent on `tab` end its session for a new one (`refresh_session`), and returns its chat once relaunched.
fn refresh(f: &Fixture, events: &Arc<ChatSubscription>, tab: u64) -> Chat {
    let chat = f.wait(events, |c| c.tab == tab && !c.turn_running);
    block_on(f.core.send_agent_turn(
        tab,
        chat.generation,
        r#"devora-tool:refresh_session {"handoff":"Next: nothing."}"#.into(),
    ))
    .unwrap();
    // Once the new session has taken its handoff: a turn ended after the cut.
    f.wait(events, |c| {
        let cut = c.items.iter().position(|item| {
            matches!(
                item.content,
                TranscriptContent::System {
                    kind: SystemKind::SessionRefresh,
                    ..
                }
            )
        });
        c.tab == tab
            && c.generation > chat.generation
            && c.phase == ChatPhase::Running
            && !c.turn_running
            && cut.is_some_and(|cut| {
                c.items[cut..].iter().any(|item| {
                    matches!(
                        item.content,
                        TranscriptContent::System {
                            kind: SystemKind::Result,
                            ..
                        }
                    )
                })
            })
    })
}

// The request Devora sends after each turn for the plan's limits holds nothing up when the CLI never answers it: the
// turn ends, a refresh relaunches the agent, and a pause stops it. Its windows would come from the reply alone, so it
// shows none.
#[test]
fn a_get_usage_that_is_never_answered_holds_up_no_turn_refresh_or_pause() {
    let f = Fixture::new(true);
    report_plans(&f, "DEVORA_FAKE_PLAN=max-silent");
    f.create("Silent");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Silent");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && !c.turn_running && has_message(c, "result")
    });
    assert_eq!(chat.plan.subscription.as_deref(), Some("Claude Max"));
    assert!(chat.plan.windows.is_empty(), "{:?}", chat.plan);
    // The fake notes the request once it reads it, which can be after the chat shows the result.
    let asked = std::time::Instant::now() + WAIT;
    while usage_asked(&f) == 0 && std::time::Instant::now() < asked {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(usage_asked(&f), 1);

    block_on(f.core.ask_agent_session_refresh(tab, chat.generation)).unwrap();
    f.wait(&events, |c| {
        c.tab == tab && notifications(c).len() == 1 && !c.turn_running
    });
    let refreshed = refresh(&f, &events, tab);

    f.core
        .pause_agent_after_turn(tab, refreshed.generation)
        .unwrap();
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Paused);
    block_on(f.core.shutdown_agents()).unwrap();
}

// Agents logged in as the same account show its freshest windows, but only once their own CLI has reported some: one
// whose provider reports no limits, under that same login, shows none, also when it is an agent that showed some until
// it was relaunched through such a provider.
#[test]
fn agents_of_one_login_share_its_windows_but_not_with_one_whose_cli_reports_none() {
    let f = Fixture::new(false);
    report_plans(&f, "DEVORA_FAKE_PLAN=max");
    set_plan(&f, "Plain", "DEVORA_FAKE_PLAN=no-limits");
    set_plan(
        &f,
        "Second",
        "DEVORA_FAKE_PLAN=max DEVORA_FAKE_PLAN_FIVE_HOUR=60",
    );
    let events = f.core.subscribe_agent_chats().unwrap();
    let turn = |tab: u64| {
        let chat = f.wait(&events, |c| {
            c.tab == tab && c.phase == ChatPhase::Running && !c.turn_running
        });
        let results = chat.items.len();
        block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
        f.wait(&events, |c| {
            c.tab == tab && !c.turn_running && has_message(c, "result") && c.items.len() > results
        });
    };
    let open = |name: &str| {
        f.create(name);
        let tab = f.open(name);
        turn(tab);
        tab
    };
    let first = open("First");
    let chat = f.wait(&events, |c| {
        c.tab == first
            && plan_labels(c)
                .iter()
                .any(|(label, _)| label == "Fable, 7-day")
    });
    assert_eq!(
        plan_labels(&chat),
        [
            ("5-hour".into(), 24),
            ("7-day".into(), 45),
            ("Fable, 7-day".into(), 12)
        ]
    );

    let plain = open("Plain");
    let chat = f.wait(&events, |c| c.tab == plain);
    assert_eq!(chat.plan.subscription.as_deref(), Some("Claude Max"));
    assert!(chat.plan.windows.is_empty(), "{:?}", chat.plan);
    assert_eq!(chat.plan.overage, None);

    let second = open("Second");
    f.wait(&events, |c| {
        c.tab == second && plan_labels(c).first() == Some(&("5-hour".into(), 60))
    });
    // The first agent shows the second's report, the freshest of its login's; the plain one still none.
    f.wait(&events, |c| {
        c.tab == first && plan_labels(c).first() == Some(&("5-hour".into(), 60))
    });
    let chat = f.wait(&events, |c| c.tab == plain);
    assert!(chat.plan.windows.is_empty(), "{:?}", chat.plan);

    // The first agent, relaunched through a provider with no limits under the same login, shows none from then on.
    set_plan(&f, "First", "DEVORA_FAKE_PLAN=no-limits");
    let relaunched = refresh(&f, &events, first);
    assert!(relaunched.plan.windows.is_empty(), "{:?}", relaunched.plan);
    turn(first);
    let chat = f.wait(&events, |c| c.tab == first);
    assert!(chat.plan.windows.is_empty(), "{:?}", chat.plan);
    let chat = f.wait(&events, |c| c.tab == second);
    assert_eq!(plan_labels(&chat).first(), Some(&("5-hour".into(), 60)));
    block_on(f.core.shutdown_agents()).unwrap();
}

fn spent_today(chat: &Chat) -> Option<(u64, u64)> {
    chat.plan
        .spend
        .as_ref()
        .map(|spend| (spend.agent_today.micros, spend.agents_today.micros))
}

// A session resumed after the app restarts reports its whole total again, and only the new part counts.
// Every agent of the profile shows the profile's sum.
#[test]
fn spend_counts_each_sessions_cost_once_across_a_resume_and_sums_the_profiles_agents() {
    let mut f = Fixture::new(true);
    report_plans(&f, "DEVORA_FAKE_COST=0.25");
    f.create("Echo");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Echo");
    let turn = |f: &Fixture, events: &Arc<ChatSubscription>, tab: u64, spent: (u64, u64)| {
        let chat = f.wait(events, |c| {
            c.tab == tab && c.phase == ChatPhase::Running && !c.turn_running
        });
        block_on(f.core.send_agent_turn(tab, chat.generation, "hello".into())).unwrap();
        f.wait(events, |c| c.tab == tab && spent_today(c) == Some(spent))
    };
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(chat.plan.spend, None, "nothing counted yet");
    let chat = turn(&f, &events, tab, (250_000, 250_000));
    let spend = chat.plan.spend.unwrap();
    assert_eq!(spend.agent_today.basis, SpendBasis::ListPrices);
    assert_eq!(spend.agent_month.micros, 250_000);
    turn(&f, &events, tab, (500_000, 500_000));

    f.create("Foxtrot");
    let other = f.open("Foxtrot");
    turn(&f, &events, other, (250_000, 750_000));
    f.wait(&events, |c| {
        c.tab == tab && spent_today(c) == Some((500_000, 750_000))
    });

    drop(events);
    f.relaunch();
    block_on(f.core.restore_launched(f.launch())).unwrap();
    let events = f.core.subscribe_agent_chats().unwrap();
    // Resumed, each agent is told Devora restarted, a turn of its own: its session reports its whole total again (Echo: 0.75), and only the new 0.25 counts.
    let restored = f.wait(&events, |c| {
        c.tab == tab
            && c.phase == ChatPhase::Running
            && !c.turn_running
            && restart_notices(c) == 1
            && spent_today(c) == Some((750_000, 1_250_000))
    });
    turn(&f, &events, restored.tab, (1_000_000, 1_500_000));
    block_on(f.core.shutdown_agents()).unwrap();
}

// The sections Devora ships are listed in name order and read by name, whatever its case; there is no writing one.
#[test]
fn the_built_in_sections_are_listed_and_read() {
    let f = Fixture::new(false);
    let listed = f.core.builtin_prompt_sections();
    assert!(!listed.is_empty());
    let mut keys: Vec<String> = listed.iter().map(|section| section.key.clone()).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), listed.len(), "no two share a name");
    for section in &listed {
        let text = f
            .core
            .read_builtin_prompt_section(section.name.clone())
            .unwrap();
        assert_eq!(text.len() as u64, section.size);
        assert_eq!(
            f.core
                .read_builtin_prompt_section(section.name.to_uppercase())
                .unwrap(),
            text,
            "a name matches whatever its case"
        );
    }
    let missing = f.core.read_builtin_prompt_section("No such section".into());
    assert!(missing.is_err());
}

/// Template v2's migration: every shape of agent ends up using a template with the very text it had, a second run
/// changes nothing, and agents with the same sections share a template.
#[test]
fn the_template_migration_keeps_every_agents_text_and_shares_a_template_between_the_same_picks() {
    use crate::prompt_sections::{PromptSectionLink, PromptSectionScope};
    let f = Fixture::new(false);
    f.list_profile();
    let profile = f.profile.path_string();
    for (name, text) in [
        ("Review", "## Review\n\nRead diffs whole.\n"),
        ("Intro", "You work on billing.\n"),
    ] {
        f.core
            .save_prompt_section(Some(profile.clone()), name.into(), text.into())
            .unwrap();
    }
    let link = |name: &str| PromptSectionLink {
        scope: PromptSectionScope::Profile,
        name: name.into(),
    };
    let form = |name: &str, intro: Option<&str>, intro_entry: Option<&str>, picks: &[&str]| {
        AgentCreationForm {
            name: name.into(),
            repos: vec![],
            inputs: intro
                .map(|intro| HashMap::from([("intro".to_string(), intro.to_string())]))
                .unwrap_or_default(),
            keep_coding_instructions: true,
            model: None,
            github_identity: None,
            intro_entry: intro_entry.map(link),
            sections: picks.iter().map(|pick| link(pick)).collect(),
            template: None,
        }
    };
    f.create_form(form("Plain", None, None, &[]));
    f.create_form(form(
        "OwnIntro",
        Some("You work with {{agent.name}}."),
        None,
        &[],
    ));
    f.create_form(form("Picks", None, None, &["Review"]));
    f.create_form(form("SamePicks", None, None, &["Review"]));
    f.create_form(form("IntroEntry", None, Some("Intro"), &["Review"]));
    let names = ["Plain", "OwnIntro", "Picks", "SamePicks", "IntroEntry"];
    let before: Vec<String> = names.iter().map(|name| f.rendered(name)).collect();

    for run in ["first", "second"] {
        block_on(f.core.migrate_prompt_templates()).unwrap();
        for (name, text) in names.iter().zip(&before) {
            assert_eq!(
                &f.rendered(name),
                text,
                "{name} renders as it did, after the {run} run"
            );
        }
    }
    let template = |name: &str| {
        devora_agent_space::Space::open(&f.profile.path, name)
            .unwrap()
            .form()
            .sections
            .template
            .clone()
            .unwrap_or_else(|| panic!("{name} has a template"))
    };
    use devora_agent_space::sections::{TemplateLink, TemplateScope};
    assert_eq!(template("Plain"), TemplateLink::default_builtin());
    assert_eq!(template("OwnIntro"), TemplateLink::default_builtin());
    assert_eq!(
        template("Picks"),
        template("SamePicks"),
        "the same picks share one"
    );
    assert_eq!(template("Picks").scope, TemplateScope::Profile);
    let folder = devora_core::agent_config::templates::folder(&f.profile.path);
    let read = |name: &str| {
        devora_core::agent_config::templates::read(&folder, &template(name).name).unwrap()
    };
    assert_eq!(read("Picks"), "extends: built-in/Devora\nReview\n");
    assert!(
        read("IntroEntry").starts_with("built-in/Introduction\nIntro\nbuilt-in/The Workspace\n"),
        "{}",
        read("IntroEntry")
    );
    assert_eq!(
        devora_core::agent_config::templates::list(&folder)
            .unwrap()
            .len(),
        2,
        "two templates, after two runs"
    );
}

/// A profile's template file becomes a section linked to the file and a template of it, which the config then names,
/// and the agents keep their text: where its `{{custom.sections}}` is on a line of its own, an agent's sections go
/// there, between the two stored sections the file was cut into.
#[test]
fn the_template_migration_makes_a_template_of_a_profiles_template_file() {
    use crate::prompt_sections::{PromptSectionLink, PromptSectionScope};
    let f = Fixture::new(false);
    f.list_profile();
    let profile = f.profile.path_string();
    f.core
        .save_prompt_section(
            Some(profile.clone()),
            "Review".into(),
            "## Review\n\nRead diffs whole.\n".into(),
        )
        .unwrap();
    let config = f.profile.path.join("config.json");
    let set_template_file = |text: &str| {
        fs::write(f.profile.path.join("mine.md"), text).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        value["agent"] = json!({"template-file": "mine.md"});
        fs::write(&config, value.to_string()).unwrap();
    };
    set_template_file("Hello {{agent.name}}.\n\n{{intro}}\n\nBe brief.\n");
    f.create("Plain");
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert_eq!(f.rendered("Plain"), "Hello Plain.\n\nBe brief.\n");
    assert_eq!(f.agent_config(&config), json!({"template": "profile/mine"}));
    let sections = devora_core::agent_config::sections::list(
        &devora_core::agent_config::sections::folder(&f.profile.path),
    )
    .unwrap();
    assert!(
        sections.iter().any(|entry| entry.name == "mine"
            && matches!(
                &entry.kind,
                devora_core::agent_config::sections::Kind::Linked(_)
            )),
        "{sections:?}"
    );

    let f = Fixture::new(false);
    f.list_profile();
    let profile = f.profile.path_string();
    f.core
        .save_prompt_section(
            Some(profile.clone()),
            "Review".into(),
            "## Review\n\nRead diffs whole.\n".into(),
        )
        .unwrap();
    let config = f.profile.path.join("config.json");
    fs::write(
        f.profile.path.join("mine.md"),
        "Hello {{agent.name}}.\n\n{{custom.sections}}\n\nBe brief.\n",
    )
    .unwrap();
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    value["agent"] = json!({"template-file": "mine.md"});
    fs::write(&config, value.to_string()).unwrap();
    f.create_form(AgentCreationForm {
        name: "Picks".into(),
        repos: vec![],
        inputs: HashMap::new(),
        keep_coding_instructions: true,
        model: None,
        github_identity: None,
        intro_entry: None,
        sections: vec![PromptSectionLink {
            scope: PromptSectionScope::Profile,
            name: "Review".into(),
        }],
        template: None,
    });
    f.create("Plain");
    let before = [f.rendered("Picks"), f.rendered("Plain")];
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert_eq!([f.rendered("Picks"), f.rendered("Plain")], before);
    assert_eq!(f.agent_config(&config), json!({"template": "profile/mine"}));
    let notices = told(&f);
    assert_eq!(
        notices
            .iter()
            .filter(|notice| notice.contains("Devora no longer reads the file"))
            .count(),
        1,
        "told as the config stops naming the file: {notices:?}"
    );
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert_eq!(told(&f).len(), notices.len(), "and not again");
}

/// An agent the template migration can't reach (another holder has its space) stays as it was, and so does the config's
/// template file, which it may still use; the next start finishes the job.
#[test]
fn the_template_migration_keeps_a_template_file_until_every_agent_has_moved() {
    let f = Fixture::new(false);
    f.list_profile();
    let config = f.profile.path.join("config.json");
    fs::write(f.profile.path.join("mine.md"), "Hello {{agent.name}}.\n").unwrap();
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
    value["agent"] = json!({"template-file": "mine.md"});
    fs::write(&config, value.to_string()).unwrap();
    f.create("Held");
    f.create("Free");
    let has_template = |name: &str| {
        devora_agent_space::Space::open(&f.profile.path, name)
            .unwrap()
            .form()
            .sections
            .template
            .is_some()
    };
    let held = devora_agent_space::Space::open(&f.profile.path, "Held").unwrap();
    block_on(f.core.migrate_prompt_templates()).unwrap();
    drop(held);
    assert!(has_template("Free"), "the one it reached moved");
    assert!(!has_template("Held"), "the held one didn't");
    assert_eq!(
        f.agent_config(&config),
        json!({"template-file": "mine.md"}),
        "so the file stays"
    );
    assert_eq!(f.rendered("Held"), "Hello Held.\n");

    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(has_template("Held"));
    assert_eq!(f.agent_config(&config), json!({"template": "profile/mine"}));
    assert_eq!(
        [f.rendered("Held"), f.rendered("Free")],
        ["Hello Held.\n", "Hello Free.\n"]
    );
}

/// Template v2 through the FFI: a template made, extended and used by an agent; what uses it is listed and keeps it,
/// and a section a template lists, from being removed; a rename follows to what extends it and to the agent.
#[test]
fn templates_are_saved_used_extended_and_renamed_and_what_uses_one_keeps_it() {
    use crate::prompt_templates::{PromptTemplateRef, PromptTemplateScope};
    let f = Fixture::new(false);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    let named = |scope, name: &str| PromptTemplateRef {
        scope,
        name: name.into(),
    };
    f.core
        .save_prompt_section(
            profile.clone(),
            "Review".into(),
            "## Review\n\nRead {{agent.name}}'s diffs.\n".into(),
        )
        .unwrap();
    f.core
        .save_prompt_template(
            profile.clone(),
            "Reviewing".into(),
            Some(named(PromptTemplateScope::BuiltIn, "Devora")),
            vec![named(PromptTemplateScope::Profile, "Review")],
        )
        .unwrap();
    f.core
        .save_prompt_template(
            profile.clone(),
            "More".into(),
            Some(named(PromptTemplateScope::Profile, "Reviewing")),
            vec![],
        )
        .unwrap();
    assert!(
        f.core
            .save_prompt_template(
                profile.clone(),
                "Loop".into(),
                Some(named(PromptTemplateScope::Profile, "Loop")),
                vec![]
            )
            .is_err(),
        "a loop is refused"
    );
    assert!(
        f.core
            .save_prompt_template(
                profile.clone(),
                "Twice".into(),
                Some(named(PromptTemplateScope::Profile, "Reviewing")),
                vec![named(PromptTemplateScope::Profile, "Review")]
            )
            .is_err(),
        "so is a section its base has"
    );

    f.create_form(AgentCreationForm {
        name: "Golf".into(),
        repos: vec![],
        inputs: HashMap::new(),
        keep_coding_instructions: true,
        model: None,
        github_identity: None,
        intro_entry: None,
        sections: vec![],
        template: Some(named(PromptTemplateScope::Profile, "More")),
    });
    assert!(
        f.rendered("Golf").ends_with("Read Golf's diffs.\n"),
        "{}",
        f.rendered("Golf")
    );
    assert_eq!(
        f.core
            .agent_template(f.profile.path_string(), "Golf".into())
            .unwrap(),
        Some(named(PromptTemplateScope::Profile, "More"))
    );
    let content = f
        .core
        .read_prompt_template(profile.clone(), named(PromptTemplateScope::Profile, "More"))
        .unwrap();
    assert_eq!(
        content.base,
        Some(named(PromptTemplateScope::Profile, "Reviewing"))
    );
    assert_eq!(
        content.resolved.last(),
        Some(&named(PromptTemplateScope::Profile, "Review"))
    );
    assert_eq!(content.problem, None);

    let listed = f.core.list_prompt_templates(profile.clone()).unwrap();
    let by_name = |name: &str| {
        listed
            .iter()
            .find(|template| template.name == name)
            .unwrap()
            .clone()
    };
    assert_eq!(by_name("More").used_by, ["Golf"]);
    assert_eq!(by_name("Reviewing").extended_by, ["More"]);
    assert!(
        f.core
            .remove_prompt_template(profile.clone(), "More".into())
            .is_err(),
        "used by Golf"
    );
    assert!(
        f.core
            .remove_prompt_template(profile.clone(), "Reviewing".into())
            .is_err(),
        "extended by More"
    );
    let sections = f.core.list_prompt_sections(profile.clone()).unwrap();
    assert_eq!(
        sections
            .iter()
            .find(|section| section.name == "Review")
            .unwrap()
            .in_templates,
        ["Reviewing"]
    );
    assert!(
        f.core
            .remove_prompt_section(profile.clone(), "Review".into())
            .is_err(),
        "a template lists it"
    );

    let unreached = block_on(f.core.rename_prompt_template(
        profile.clone(),
        "Reviewing".into(),
        "Careful".into(),
    ))
    .unwrap();
    assert!(unreached.is_empty(), "{unreached:?}");
    let content = f
        .core
        .read_prompt_template(profile.clone(), named(PromptTemplateScope::Profile, "More"))
        .unwrap();
    assert_eq!(
        content.base,
        Some(named(PromptTemplateScope::Profile, "Careful"))
    );
    block_on(
        f.core
            .rename_prompt_template(profile.clone(), "More".into(), "Most".into()),
    )
    .unwrap();
    assert_eq!(
        f.core
            .agent_template(f.profile.path_string(), "Golf".into())
            .unwrap(),
        Some(named(PromptTemplateScope::Profile, "Most"))
    );
    assert!(f.rendered("Golf").ends_with("Read Golf's diffs.\n"));

    block_on(f.core.set_agent_template(
        f.profile.path_string(),
        "Golf".into(),
        named(PromptTemplateScope::BuiltIn, "Devora"),
    ))
    .unwrap();
    f.core
        .remove_prompt_template(profile.clone(), "Most".into())
        .unwrap();
    assert!(!f.rendered("Golf").contains("diffs"));
    assert_eq!(
        f.core
            .default_prompt_template(f.profile.path_string())
            .unwrap(),
        Some(named(PromptTemplateScope::BuiltIn, "Devora"))
    );
}

impl Fixture {
    /// Sets the config file's `agent` to `agent`, keeping its other keys.
    fn set_agent_config(&self, file: &Path, agent: serde_json::Value) {
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        value["agent"] = agent;
        fs::write(file, value.to_string()).unwrap();
    }

    fn has_template(&self, name: &str) -> bool {
        devora_agent_space::Space::open(&self.profile.path, name)
            .unwrap()
            .form()
            .sections
            .template
            .is_some()
    }

    fn agent_with(
        &self,
        name: &str,
        intro: Option<&str>,
        intro_entry: Option<&str>,
        picks: &[&str],
    ) {
        use crate::prompt_sections::{PromptSectionLink, PromptSectionScope};
        let link = |name: &str| PromptSectionLink {
            scope: PromptSectionScope::Profile,
            name: name.into(),
        };
        self.create_form(AgentCreationForm {
            name: name.into(),
            repos: vec![],
            inputs: intro
                .map(|intro| HashMap::from([("intro".to_string(), intro.to_string())]))
                .unwrap_or_default(),
            keep_coding_instructions: true,
            model: None,
            github_identity: None,
            intro_entry: intro_entry.map(link),
            sections: picks.iter().map(|pick| link(pick)).collect(),
            template: None,
        });
    }
}

/// The template migration's cases that end a link, or can't keep the text: each is told to the user; one that would
/// change an agent's text leaves it, and the template file, as they are.
#[test]
fn the_template_migration_tells_what_it_ends_and_leaves_what_it_cant_keep() {
    // An intro entry with a template file becomes the agent's own intro.
    let f = Fixture::new(false);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    f.core
        .save_prompt_section(
            profile.clone(),
            "Intro".into(),
            "You work on billing.".into(),
        )
        .unwrap();
    let config = f.profile.path.join("config.json");
    fs::write(
        f.profile.path.join("mine.md"),
        "Hi {{agent.name}}.\n\n{{intro}}\n\nBe brief.\n",
    )
    .unwrap();
    f.set_agent_config(&config, json!({"template-file": "mine.md"}));
    f.agent_with("Entry", None, Some("Intro"), &[]);
    let before = f.rendered("Entry");
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(f.has_template("Entry"));
    assert_eq!(f.rendered("Entry"), before);
    let notices = told(&f);
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("Entry's intro was the prompt section \"Intro\"")),
        "{notices:?}"
    );

    // An entry that overrode an older intro of the agent's own, with the built-in template: the older one stays gone.
    let f = Fixture::new(false);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    f.core
        .save_prompt_section(
            profile.clone(),
            "Intro".into(),
            "You work on billing.".into(),
        )
        .unwrap();
    f.agent_with("Both", Some("An older intro."), Some("Intro"), &[]);
    let before = f.rendered("Both");
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(f.has_template("Both"));
    assert_eq!(f.rendered("Both"), before);
    assert!(!f.rendered("Both").contains("An older intro."));

    // {{custom.sections}} inside a line can't keep the text: the agent and the file stay, and the user is told.
    let f = Fixture::new(false);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    f.core
        .save_prompt_section(profile.clone(), "Review".into(), "Read diffs.".into())
        .unwrap();
    let config = f.profile.path.join("config.json");
    fs::write(
        f.profile.path.join("mine.md"),
        "Hi {{agent.name}}. {{custom.sections}}\n",
    )
    .unwrap();
    f.set_agent_config(&config, json!({"template-file": "mine.md"}));
    f.agent_with("Inline", None, None, &["Review"]);
    let before = f.rendered("Inline");
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(!f.has_template("Inline"));
    assert_eq!(f.rendered("Inline"), before);
    assert_eq!(f.agent_config(&config), json!({"template-file": "mine.md"}));
    let refused = |told: &[String]| {
        told.iter()
            .filter(|notice| notice.contains("Inline keeps its instructions as they are"))
            .count()
    };
    assert_eq!(refused(&told(&f)), 1, "{:?}", told(&f));
    assert_eq!(
        reported_until_now(&f),
        Vec::<String>::new(),
        "a notice isn't an error"
    );
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert_eq!(
        refused(&told(&f)),
        1,
        "told once, though tried at every start"
    );
    let templates = fs::read_dir(f.profile.path.join("templates"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(
        templates, 1,
        "only the file's own template; none for the agent it couldn't move"
    );
}

/// Every message Devora posted to the user's inbox, by its body.
fn told(f: &Fixture) -> Vec<String> {
    let conversations = f
        .core
        .user_inbox_list(devora_core::user_inbox::List {
            profile: None,
            filter: devora_core::user_inbox::Filter::All,
            before: None,
            limit: 100,
        })
        .unwrap();
    conversations
        .iter()
        .flat_map(|conversation| f.core.user_inbox_thread(conversation.thread).unwrap())
        .map(|message| message.body)
        .collect()
}

/// An agent whose prompt sections aren't migrated yet may still use the template file, so the file stays until it has
/// moved too; and a template file the global config sets becomes a global template, which the global config names.
#[test]
fn the_template_migration_waits_for_unmigrated_agents_and_handles_a_global_template_file() {
    let f = Fixture::new(false);
    f.list_profile();
    let config = f.profile.path.join("config.json");
    fs::write(f.profile.path.join("mine.md"), "Hi {{agent.name}}.\n").unwrap();
    f.set_agent_config(&config, json!({"template-file": "mine.md"}));
    f.create("Moved");
    f.create_from_before("Before", json!({}));
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(f.has_template("Moved"));
    assert_eq!(
        f.agent_config(&config),
        json!({"template-file": "mine.md"}),
        "Before may still use it"
    );
    block_on(f.core.migrate_prompt_sections()).unwrap();
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(f.has_template("Before"));
    assert_eq!(f.agent_config(&config), json!({"template": "profile/mine"}));

    let f = Fixture::new(false);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    f.core
        .save_prompt_section(profile.clone(), "Review".into(), "Read diffs.".into())
        .unwrap();
    let global_dir = Path::new(&f.config).parent().unwrap().to_owned();
    fs::write(
        global_dir.join("team.md"),
        "Hi {{agent.name}}.\n\n{{custom.sections}}\n\nBe brief.\n",
    )
    .unwrap();
    let mut global: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.config).unwrap()).unwrap();
    global["agent"] = json!({"template-file": global_dir.join("team.md").to_string_lossy()});
    fs::write(&f.config, global.to_string()).unwrap();
    f.agent_with("Picks", None, None, &["Review"]);
    f.create("Plain");
    let before = [f.rendered("Picks"), f.rendered("Plain")];
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert_eq!([f.rendered("Picks"), f.rendered("Plain")], before);
    let named = f.agent_config(Path::new(&f.config))["template"]
        .as_str()
        .unwrap()
        .to_owned();
    let name = named
        .strip_prefix("global/")
        .unwrap_or_else(|| panic!("{named}"));
    let global_templates = devora_core::agent_config::templates::folder(&global_dir);
    assert!(
        devora_core::agent_config::templates::find(&global_templates, name)
            .unwrap()
            .is_some(),
        "{named}"
    );
}

impl Fixture {
    /// A second profile, "home", listed with the fixture's in the global config.
    fn second_profile(&self) -> PathBuf {
        let home = self.profile.root.path().join("home");
        fs::create_dir_all(home.join("repos")).unwrap();
        fs::create_dir_all(home.join("workspaces")).unwrap();
        fs::write(home.join("config.json"), r#"{"name": "home"}"#).unwrap();
        let mut global: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&self.config).unwrap()).unwrap();
        global["profiles"] = json!([self.profile.path_string(), home.to_string_lossy()]);
        fs::write(&self.config, global.to_string()).unwrap();
        home
    }

    /// Creates an agent in `profile` with the template `template` (none: the profile's default).
    fn create_using(
        &self,
        profile: &Path,
        name: &str,
        template: Option<crate::prompt_templates::PromptTemplateRef>,
    ) {
        let creation = self
            .core
            .create_agent_space(
                profile.to_string_lossy().into_owned(),
                AgentCreationForm {
                    name: name.into(),
                    repos: vec![],
                    inputs: HashMap::new(),
                    keep_coding_instructions: true,
                    model: None,
                    github_identity: None,
                    intro_entry: None,
                    sections: vec![],
                    template,
                },
            )
            .unwrap();
        loop {
            let batch = block_on(creation.events.next_batch(100)).unwrap();
            assert!(!batch.is_empty());
            assert!(
                !batch
                    .iter()
                    .any(|e| matches!(e, CreationEvent::Failed { .. } | CreationEvent::Cancelled)),
                "{batch:?}"
            );
            if batch
                .iter()
                .any(|e| matches!(e, CreationEvent::Done { .. }))
            {
                break;
            }
        }
    }

    fn template_file(&self, root: &Path, name: &str) -> String {
        fs::read_to_string(root.join("templates").join(format!("{name}.template"))).unwrap()
    }
}

fn template_ref(
    scope: crate::prompt_templates::PromptTemplateScope,
    name: &str,
) -> crate::prompt_templates::PromptTemplateRef {
    crate::prompt_templates::PromptTemplateRef {
        scope,
        name: name.into(),
    }
}

/// A rename of a section or a template rewrites the lines of every template that name it, a global one's in every
/// profile, and leaves each other line as it was, one the parser can't read included.
#[test]
fn a_rename_rewrites_the_templates_that_name_it_line_by_line_across_profiles() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(false);
    f.list_profile();
    let home = f.second_profile();
    let work = Some(f.profile.path_string());
    let global = f.profile.root.path().to_owned();
    f.core
        .save_prompt_section(work.clone(), "Review".into(), "Read diffs.\n".into())
        .unwrap();
    f.core
        .save_prompt_section(None, "Team".into(), "We ship on Thursdays.\n".into())
        .unwrap();
    f.core
        .save_prompt_template(
            None,
            "Base".into(),
            Some(template_ref(BuiltIn, "Devora")),
            vec![template_ref(Global, "Team")],
        )
        .unwrap();
    let templates = f.profile.path.join("templates");
    fs::create_dir_all(&templates).unwrap();
    fs::write(
        templates.join("Reviewing.template"),
        "extends: global/Base\nReview\nnowhere/Thing\n",
    )
    .unwrap();
    fs::create_dir_all(home.join("templates")).unwrap();
    fs::write(
        home.join("templates").join("Home.template"),
        "global/Team\n",
    )
    .unwrap();

    let unreached = block_on(f.core.rename_prompt_section(
        work.clone(),
        "Review".into(),
        "Careful".into(),
    ))
    .unwrap();
    assert!(unreached.is_empty(), "{unreached:?}");
    assert_eq!(
        f.template_file(&f.profile.path, "Reviewing"),
        "extends: global/Base\nCareful\nnowhere/Thing\n"
    );

    block_on(
        f.core
            .rename_prompt_section(None, "Team".into(), "Crew".into()),
    )
    .unwrap();
    assert_eq!(
        f.template_file(&global, "Base"),
        "extends: built-in/Devora\nCrew\n"
    );
    assert_eq!(f.template_file(&home, "Home"), "global/Crew\n");

    block_on(
        f.core
            .rename_prompt_template(None, "Base".into(), "Root".into()),
    )
    .unwrap();
    assert_eq!(
        f.template_file(&f.profile.path, "Reviewing"),
        "extends: global/Root\nCareful\nnowhere/Thing\n"
    );
    assert!(
        !global.join("templates").join("Base.template").exists(),
        "the old name is gone once all follow"
    );
}

/// A creation that picks no template uses the profile's default (`agent.template`), which can't be removed while it's
/// the default and whose rename the config follows.
#[test]
fn a_creation_without_a_template_uses_the_profiles_default_which_its_rename_and_removal_respect() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(false);
    f.list_profile();
    let work = Some(f.profile.path_string());
    let config = f.profile.path.join("config.json");
    f.core
        .save_prompt_template(
            work.clone(),
            "Mine".into(),
            Some(template_ref(BuiltIn, "Devora")),
            vec![],
        )
        .unwrap();
    f.set_agent_config(&config, json!({"template": "Mine"}));
    f.create_using(&f.profile.path, "Golf", None);
    assert_eq!(
        f.core
            .agent_template(f.profile.path_string(), "Golf".into())
            .unwrap(),
        Some(template_ref(Profile, "Mine"))
    );
    block_on(f.core.set_agent_template(
        f.profile.path_string(),
        "Golf".into(),
        template_ref(BuiltIn, "Devora"),
    ))
    .unwrap();
    let refused = f
        .core
        .remove_prompt_template(work.clone(), "Mine".into())
        .unwrap_err();
    assert!(format!("{refused:?}").contains("default"), "{refused:?}");

    block_on(
        f.core
            .rename_prompt_template(work.clone(), "Mine".into(), "Ours".into()),
    )
    .unwrap();
    assert_eq!(f.agent_config(&config), json!({"template": "Ours"}));
    assert_eq!(
        f.core
            .default_prompt_template(f.profile.path_string())
            .unwrap(),
        Some(template_ref(Profile, "Ours"))
    );

    // While the profile's template file is still read, a new agent follows it, as the agents still on it do.
    fs::write(f.profile.path.join("mine.md"), "Hello {{agent.name}}.\n").unwrap();
    f.set_agent_config(&config, json!({"template-file": "mine.md"}));
    assert_eq!(
        f.core
            .default_prompt_template(f.profile.path_string())
            .unwrap(),
        None
    );
    f.create_using(&f.profile.path, "Hotel", None);
    assert!(!f.has_template("Hotel"));
    assert_eq!(f.rendered("Hotel"), "Hello Hotel.\n");
}

/// Setting an agent's template refuses one that doesn't resolve, and a form whose sections aren't migrated yet.
#[test]
fn an_agents_template_must_resolve_and_its_form_be_migrated() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(false);
    f.list_profile();
    f.create_using(&f.profile.path, "Golf", None);
    assert!(block_on(f.core.set_agent_template(
        f.profile.path_string(),
        "Golf".into(),
        template_ref(Profile, "Gone")
    ))
    .is_err());
    f.create_from_before("Hotel", json!({}));
    assert!(block_on(f.core.set_agent_template(
        f.profile.path_string(),
        "Hotel".into(),
        template_ref(BuiltIn, "Devora")
    ))
    .is_err());
    assert!(!f.has_template("Hotel"));
}

/// A global template another profile's agent uses, or its template extends, can't be removed, and a rename reaches
/// both.
#[test]
fn a_global_templates_refusals_and_rename_reach_every_profile() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(false);
    f.list_profile();
    let home = f.second_profile();
    let home_path = home.to_string_lossy().into_owned();
    f.core
        .save_prompt_template(
            None,
            "Team".into(),
            Some(template_ref(BuiltIn, "Devora")),
            vec![],
        )
        .unwrap();
    f.core
        .save_prompt_template(
            Some(home_path.clone()),
            "Home".into(),
            Some(template_ref(Global, "Team")),
            vec![],
        )
        .unwrap();
    let extended = format!(
        "{:?}",
        f.core
            .remove_prompt_template(None, "Team".into())
            .unwrap_err()
    );
    assert!(extended.contains("home/Home"), "{extended}");
    f.create_using(&home, "India", Some(template_ref(Global, "Team")));
    let used = format!(
        "{:?}",
        f.core
            .remove_prompt_template(None, "Team".into())
            .unwrap_err()
    );
    assert!(used.contains("home/India"), "{used}");

    block_on(
        f.core
            .rename_prompt_template(None, "Team".into(), "Crew".into()),
    )
    .unwrap();
    assert_eq!(f.template_file(&home, "Home"), "extends: global/Crew\n");
    assert_eq!(
        f.core.agent_template(home_path, "India".into()).unwrap(),
        Some(template_ref(Global, "Crew"))
    );
}

/// A template's change reaches the agents that use it or any template that extends it, through every extension and
/// across profiles for a global one, and no other agent, whose instructions it would only render again for nothing.
#[test]
fn a_templates_change_reaches_its_users_through_every_extension_across_profiles() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(false);
    f.list_profile();
    let home = f.second_profile();
    let (work, home_path) = (f.profile.path_string(), home.to_string_lossy().into_owned());
    let save = |profile: Option<String>, name: &str, base| {
        f.core
            .save_prompt_template(profile, name.into(), Some(base), vec![])
            .unwrap()
    };
    save(None, "Team", template_ref(BuiltIn, "Devora"));
    save(None, "Mid", template_ref(Global, "Team"));
    save(Some(work.clone()), "Mine", template_ref(Global, "Mid"));
    save(Some(work.clone()), "More", template_ref(Profile, "Mine"));
    save(
        Some(home_path.clone()),
        "Home",
        template_ref(Global, "Team"),
    );
    save(
        Some(home_path.clone()),
        "Apart",
        template_ref(BuiltIn, "Devora"),
    );
    f.create_using(
        &f.profile.path,
        "Alpha",
        Some(template_ref(Profile, "More")),
    );
    f.create_using(&f.profile.path, "Bravo", None);
    f.create_using(&home, "Charlie", Some(template_ref(Profile, "Home")));
    f.create_using(&home, "Delta", Some(template_ref(Profile, "Apart")));
    let reached = |profile: Option<&Path>, name: &str| {
        let mut agents: Vec<String> = f
            .core
            .agents
            .reached_by(
                profile,
                Path::new(&f.config),
                &f.core.profiles().unwrap(),
                name,
            )
            .unwrap()
            .into_iter()
            .map(|(profile, agent)| {
                format!("{}/{agent}", profile.file_name().unwrap().to_string_lossy())
            })
            .collect();
        agents.sort();
        agents
    };
    assert_eq!(reached(None, "Team"), ["home/Charlie", "work/Alpha"]);
    assert_eq!(reached(None, "Mid"), ["work/Alpha"]);
    assert_eq!(reached(Some(&f.profile.path), "Mine"), ["work/Alpha"]);
    assert_eq!(reached(Some(&home), "Apart"), ["home/Delta"]);
    assert_eq!(reached(Some(&home), "Home"), ["home/Charlie"]);
}

/// A global template file one profile links and another cuts (its agents' sections go in the middle): the global
/// config names the linked template, which still reads the file, and only the profile that cut it is told.
#[test]
fn a_global_template_file_linked_by_one_profile_and_cut_by_another_is_told_where_it_was_cut() {
    let f = Fixture::new(false);
    f.list_profile();
    let home = f.second_profile();
    let global = f.profile.root.path();
    fs::write(
        global.join("team.md"),
        "Hello {{agent.name}}.\n\n{{custom.sections}}\n\nBe brief.\n",
    )
    .unwrap();
    f.set_agent_config(Path::new(&f.config), json!({"template-file": "team.md"}));
    f.core
        .save_prompt_section(
            Some(f.profile.path_string()),
            "Review".into(),
            "Read diffs.".into(),
        )
        .unwrap();
    f.agent_with("Picks", None, None, &["Review"]);
    f.create_using(&home, "Plain", None);
    block_on(f.core.migrate_prompt_templates()).unwrap();
    assert!(f.has_template("Picks"));
    let global_config: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.config).unwrap()).unwrap();
    let named = global_config["agent"]["template"]
        .as_str()
        .unwrap()
        .strip_prefix("global/")
        .unwrap()
        .to_owned();
    let listed = f.template_file(global, &named);
    assert!(
        !listed.contains("(start)"),
        "the linked one, not the cut one: {listed}"
    );
    let told_in = |profile: &Path| -> Vec<String> {
        f.core
            .user_inbox_list(devora_core::user_inbox::List {
                profile: Some(profile.to_string_lossy().into_owned()),
                filter: devora_core::user_inbox::Filter::All,
                before: None,
                limit: 100,
            })
            .unwrap()
            .into_iter()
            .map(|conversation| conversation.subject)
            .collect()
    };
    assert_eq!(
        told_in(&f.profile.path).len(),
        1,
        "{:?}",
        told_in(&f.profile.path)
    );
    assert_eq!(told_in(&home), Vec::<String>::new());
}

/// Saving a template renders again the running agents that reach it through an extension, a global template's in
/// another profile's extension included.
#[test]
fn saving_a_template_renders_again_a_running_agent_that_uses_it_through_an_extension() {
    use crate::prompt_templates::PromptTemplateScope::*;
    let f = Fixture::new(true);
    f.list_profile();
    f.core
        .save_prompt_section(None, "Team".into(), "We ship on Thursdays.\n".into())
        .unwrap();
    f.core
        .save_prompt_template(
            None,
            "Base".into(),
            Some(template_ref(BuiltIn, "Devora")),
            vec![],
        )
        .unwrap();
    f.core
        .save_prompt_template(
            Some(f.profile.path_string()),
            "Ext".into(),
            Some(template_ref(Global, "Base")),
            vec![],
        )
        .unwrap();
    f.create_using(
        &f.profile.path,
        "Pending",
        Some(template_ref(Profile, "Ext")),
    );
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Pending");
    let chat = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert!(!chat.instructions.pending);

    f.core
        .save_prompt_template(
            None,
            "Base".into(),
            Some(template_ref(BuiltIn, "Devora")),
            vec![template_ref(Global, "Team")],
        )
        .unwrap();
    let chat = f.wait(&events, |c| {
        c.tab == tab && c.instructions.pending && notifications(c).len() == 1 && !c.turn_running
    });
    assert!(notifications(&chat)[0].contains(devora_agent_space::refresh::NOTICE_LINE));
    block_on(f.core.shutdown_agents()).unwrap();
}

// An agent's tab is there, opening, while the user's login shell is still being read, and the agent launches once it is.
#[test]
fn an_agents_tab_opens_before_the_login_shell_has_answered() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Slow");
    let (tab, slow) = f.open_slowly("Slow");
    assert_eq!(f.agent_tabs(), [tab]);
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Opening);
    assert_eq!(
        f.open("Slow"),
        tab,
        "opening it again goes to the tab it has"
    );
    assert_eq!(f.launches(), 0);

    let context = f.core.launch_context(f.launch()).unwrap();
    assert!(slow.answer.send(Ok(context)).is_ok());
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    assert_eq!(f.launches(), 1);
}

#[test]
fn a_failed_login_shell_shows_on_the_agents_tab_and_opening_again_retries() {
    let f = Fixture::new(false);
    let events = f.core.subscribe_agent_chats().unwrap();
    f.create("Slow");
    let (tab, slow) = f.open_slowly("Slow");
    assert!(slow
        .answer
        .send(Err("your login shell exited with 1".into()))
        .is_ok());
    let failed = f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    assert_eq!(
        failed.error.as_deref(),
        Some("your login shell exited with 1")
    );
    assert_eq!(f.open("Slow"), tab);
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
}

// A restored agent's tab says so too, rather than opening for good.
#[test]
fn a_failed_login_shell_shows_on_each_restored_tab() {
    let mut f = Fixture::new(true);
    f.create("One");
    f.create("Two");
    let tabs = [f.open("One"), f.open("Two")];
    f.relaunch();
    let events = f.core.subscribe_agent_chats().unwrap();
    let slow = f.slow_launch();
    block_on(f.core.restore_with(slow.launch)).unwrap();
    assert!(slow.answer.send(Err("no shell".into())).is_ok());
    for tab in tabs {
        f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Failed);
    }
}

#[test]
fn an_agent_whose_tab_closes_before_the_login_shell_answers_never_launches() {
    let f = Fixture::new(false);
    f.create("Slow");
    let (tab, slow) = f.open_slowly("Slow");
    let SlowLaunch { launch, mut answer } = slow;
    drop(launch);
    f.core.dispatch(Command::CloseSession { tab }).unwrap();
    // The read stops once the agent no longer waits for it, so there is nothing left to launch with.
    block_on(answer.closed());
    assert!(f.agent_tabs().is_empty());
    assert_eq!(f.launches(), 0);
}

// The read never ends here, so a shutdown that waited for it would hang.
#[test]
fn quitting_doesnt_wait_for_the_login_shell_and_the_agent_never_launches() {
    let f = Fixture::new(false);
    f.create("Slow");
    let (_, slow) = f.open_slowly("Slow");
    block_on(f.core.shutdown_agents()).unwrap();
    let context = f.core.launch_context(f.launch()).unwrap();
    let _ = slow.answer.send(Ok(context));
    assert_eq!(f.launches(), 0);
}

/// A fixture whose profile's repo is a knowledge base, with a clone of its origin to push new commits from.
struct BaseFixture {
    f: Fixture,
    source: std::path::PathBuf,
}

impl BaseFixture {
    fn new() -> Self {
        let f = Fixture::new(true);
        // The updater passes over a profile without a name.
        fs::write(f.profile.path.join("config.json"), r#"{"name":"work"}"#).unwrap();
        fs::write(
            &f.core.config_path,
            serde_json::json!({"profiles":[f.profile.path], "repo-update":{"enabled":false}})
                .to_string(),
        )
        .unwrap();
        f.core
            .write_knowledge_base(
                f.profile.path_string(),
                None,
                Some(crate::knowledge_bases::KnowledgeBase {
                    location: crate::knowledge_bases::KnowledgeBaseLocation::Repo {
                        name: "repo".into(),
                    },
                    purpose: "Rules".into(),
                    contribute: "Open a PR".into(),
                }),
            )
            .unwrap();
        let root = f.profile.root.path();
        crate::test_support::git(root, &["clone", "-q", "repo.git", "source"]);
        let source = root.join("source");
        Self { f, source }
    }

    fn create(&self, name: &str) -> std::path::PathBuf {
        self.f.create_form(AgentCreationForm {
            name: name.into(),
            repos: vec![self.f.profile.repo.to_string_lossy().into_owned()],
            inputs: HashMap::new(),
            keep_coding_instructions: true,
            model: None,
            github_identity: None,
            intro_entry: None,
            sections: vec![],
            template: None,
        });
        self.f
            .profile
            .path
            .join("agent-spaces")
            .join(name)
            .join("repo")
    }

    fn push(&self, file: &str) {
        fs::write(self.source.join(file), file).unwrap();
        crate::test_support::git(&self.source, &["add", "."]);
        crate::test_support::git(&self.source, &["commit", "-q", "-m", file]);
        crate::test_support::git(&self.source, &["push", "-q", "origin", "main"]);
    }

    /// What a round does for the agents, without the updater's thread.
    fn round(&self) {
        crate::test_support::git(&self.f.profile.repo, &["fetch", "-q", "origin"]);
        block_on(
            self.f
                .core
                .agents
                .tell_of_knowledge_bases(&self.f.core.config_path),
        );
    }

    fn queued(&self, name: &str) -> Vec<String> {
        let space = devora_agent_space::Space::open(&self.f.profile.path, name).unwrap();
        let queued = space.queued_notifications().unwrap();
        queued
            .iter()
            .map(|event| format!("{}: {}", event.subject(), event.line()))
            .collect()
    }
}

// The whole way, from the round the user asks for: the profile's own clone has its branch checked out, so it is only
// fetched. An idle agent is woken, a paused one hears of it once it resumes, and a second round tells neither again.
#[test]
fn a_round_that_fetches_a_knowledge_bases_new_commits_tells_its_agents_once() {
    let b = BaseFixture::new();
    let f = &b.f;
    b.create("Idle");
    b.create("Closed");
    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Idle");
    f.wait(&events, |c| c.tab == tab && c.phase == ChatPhase::Running);
    b.push("rules.md");
    f.core.clone().run_repo_updates().unwrap();
    let told =
        |tab: u64| move |c: &Chat| c.tab == tab && !c.turn_running && notifications(c).len() == 1;
    let chat = f.wait(&events, told(tab));
    let notice = &notifications(&chat)[0];
    assert!(
        notice.contains("Knowledge base: repo\n- 1 commit behind origin/main. Changed: rules.md."),
        "{notice}"
    );
    f.core.shutdown_repo_updates().unwrap();

    b.round();
    assert_eq!(b.f.launches(), 1);
    let closed = f.open("Closed");
    f.wait(&events, told(closed));
    b.round();
    // Told of something else, each gets that alone.
    for (tab, name) in [(tab, "Idle"), (closed, "Closed")] {
        block_on(f.core.notify_agent(
            f.profile.path_string(),
            name.into(),
            "Next".into(),
            "after".into(),
            None,
        ))
        .unwrap();
        let chat = f.wait(&events, |c| {
            c.tab == tab && !c.turn_running && notifications(c).len() == 2
        });
        assert!(!notifications(&chat)[1].contains("Knowledge base"));
    }
    block_on(f.core.shutdown_agents()).unwrap();
}

#[test]
fn a_waiting_knowledge_base_notice_follows_the_newest_commit_and_goes_once_the_agent_updated() {
    let b = BaseFixture::new();
    let worktree = b.create("Echo");
    b.round();
    assert_eq!(b.queued("Echo"), Vec::<String>::new(), "it is up to date");

    b.push("one.md");
    b.round();
    b.push("two.md");
    b.round();
    let queued = b.queued("Echo");
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert!(
        queued[0].starts_with(
            "Knowledge base: repo: 2 commits behind origin/main. Changed: one.md, two.md. At a good"
        ),
        "{queued:?}"
    );

    crate::test_support::git(&worktree, &["checkout", "-q", "--detach", "origin/main"]);
    b.round();
    assert_eq!(b.queued("Echo"), Vec::<String>::new());
    b.push("three.md");
    b.round();
    assert_eq!(b.queued("Echo").len(), 1, "a later commit is news again");
}

#[test]
fn an_agents_own_commit_isnt_listed_as_the_knowledge_bases_and_is_rebased_unless_on_a_branch() {
    let b = BaseFixture::new();
    let worktree = b.create("Echo");
    fs::write(worktree.join("mine.md"), "mine").unwrap();
    crate::test_support::git(&worktree, &["add", "."]);
    crate::test_support::git(&worktree, &["commit", "-q", "-m", "mine"]);
    b.push("theirs.md");
    b.round();
    let queued = b.queued("Echo");
    assert!(
        queued[0].contains("1 commit behind origin/main. Changed: theirs.md. At a good")
            && queued[0].contains(" && grl`, which rebases your 1 commit onto origin/main,"),
        "{queued:?}"
    );
    crate::test_support::git(&worktree, &["branch", "kept"]);
    b.push("more.md");
    b.round();
    let queued = b.queued("Echo");
    assert!(
        queued[0].contains("Changed: more.md, theirs.md. At a good")
            && queued[0].contains(" && gcl`, then"),
        "{queued:?}"
    );
}

#[test]
fn only_an_agent_with_a_worktree_of_a_repo_knowledge_base_is_told() {
    let b = BaseFixture::new();
    b.create("Echo");
    b.f.create("Without");
    // Its directory by the base's name is no worktree of it.
    let folder = b.f.profile.path.join("agent-spaces/Without/repo");
    fs::create_dir(&folder).unwrap();
    b.push("rules.md");
    b.round();
    assert_eq!(b.queued("Echo").len(), 1);
    assert_eq!(b.queued("Without"), Vec::<String>::new());

    let b = BaseFixture::new();
    b.create("Echo");
    b.f.core
        .write_knowledge_base(
            b.f.profile.path_string(),
            Some(crate::knowledge_bases::KnowledgeBaseLocation::Repo {
                name: "repo".into(),
            }),
            None,
        )
        .unwrap();
    b.push("rules.md");
    b.round();
    assert_eq!(b.queued("Echo"), Vec::<String>::new());
}

// A space from before the role went, whose template a user wrote with the role in it.
#[test]
fn an_agent_whose_own_template_names_the_role_keeps_its_instructions_until_the_input_is_defined() {
    let f = Fixture::new(true);
    f.list_profile();
    let profile = Some(f.profile.path_string());
    let save = |text: &str| {
        f.core
            .save_prompt_section(profile.clone(), "Mine".into(), text.into())
            .unwrap()
    };
    save("You are {{agent.name}}.\n");
    let template = |scope, name: &str| crate::prompt_templates::PromptTemplateRef {
        scope,
        name: name.into(),
    };
    use crate::prompt_templates::PromptTemplateScope;
    f.core
        .save_prompt_template(
            profile.clone(),
            "Mine".into(),
            None,
            vec![template(PromptTemplateScope::Profile, "Mine")],
        )
        .unwrap();
    f.create_form(AgentCreationForm {
        name: "Golf".into(),
        repos: vec![],
        inputs: HashMap::new(),
        keep_coding_instructions: true,
        model: None,
        github_identity: None,
        intro_entry: None,
        sections: vec![],
        template: Some(template(PromptTemplateScope::Profile, "Mine")),
    });
    save("You are {{agent.name}}, {{agent.role}}.\n");
    let kept = "You are Golf, a developer.\n";
    rusqlite::Connection::open(f.profile.path.join("agent-spaces/Golf/.agent-space.db"))
        .unwrap()
        .execute_batch(&format!(
            "ALTER TABLE space ADD COLUMN role TEXT NOT NULL DEFAULT 'a developer';
             UPDATE space SET instructions='{kept}', session_instructions='{kept}',
              form=json_set(form, '$.inputs.\"agent.role\"', 'a developer');
             PRAGMA user_version = 16;"
        ))
        .unwrap();

    let events = f.core.subscribe_agent_chats().unwrap();
    let tab = f.open("Golf");
    let chat = f.wait(&events, |c| {
        c.tab == tab && c.phase == ChatPhase::Running && c.instructions.failure.is_some()
    });
    let failure = chat.instructions.failure.unwrap();
    assert!(
        failure.contains("missing template value: agent.role"),
        "{failure}"
    );
    assert!(!chat.instructions.pending);
    let told = f
        .core
        .user_inbox_list(devora_core::user_inbox::List {
            profile: None,
            filter: devora_core::user_inbox::Filter::Inbox,
            before: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].subject, "Agents' instructions couldn't be rendered");
    block_on(f.core.shutdown_agents()).unwrap();
    assert_eq!(
        devora_agent_space::Space::open(&f.profile.path, "Golf")
            .unwrap()
            .instructions(),
        kept
    );

    f.core
        .set_agent_input(profile, None, "agent.role".into(), Some("a tester".into()))
        .unwrap();
    assert_eq!(f.rendered("Golf"), "You are Golf, a tester.\n");
}

#[test]
fn the_role_leaves_every_config_that_can_be_read_and_one_that_cant_is_left_as_it_is() {
    let f = Fixture::new(false);
    f.list_profile();
    let mut global: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&f.config).unwrap()).unwrap();
    global["agent"] = json!({"role": "a reviewer", "compact-threshold": 50});
    fs::write(&f.config, global.to_string()).unwrap();
    let broken = r#"{"agent": {"role": "a developer""#;
    let profile = f.profile.path.join("config.json");
    fs::write(&profile, broken).unwrap();

    f.core.remove_roles_from_config().unwrap();
    assert_eq!(
        f.agent_config(Path::new(&f.config)),
        json!({"compact-threshold": 50})
    );
    assert_eq!(fs::read_to_string(&profile).unwrap(), broken);
}
