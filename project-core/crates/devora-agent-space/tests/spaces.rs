use devora_agent::protocol::{KnownMessage, Message};
use devora_agent::session::{stop_tree, CliProcess, SessionEvent, ToolGroup};
use devora_agent::transcript::{ItemState, SystemKind, TranscriptChange, TranscriptContent};
use devora_agent_space::inbox::{SubscriptionHealth, SubscriptionKind};
use devora_agent_space::sections::{Link as SectionLink, Scope as SectionScope, Sections};
use devora_agent_space::{
    model_defaults, template, AppRun, ChosenEffort, ChosenModel, CreationForm, LaunchContext,
    ModelChoice, Notification, RunningSpace, Space, SpaceEvent,
};
use devora_app::log::Log;
use devora_config::agent::sections as inventory;
use devora_platform::processes::{ProcessTable, SystemProcessTable};
use devora_workspace::creation::{CreationHandle, EventSink};
use devora_workspace::operation::Ending;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

/// How long a test waits for something it expects (a report, a turn, a pause, a file): a minute, as
/// project-core/CLAUDE.md asks, since the wait costs time only when the test fails. Under load the work comes late, not
/// never: the CLI's notification batches took up to 0.44 s idle and 18.5 s at background priority, and 10 s waits
/// failed there in 3 of 4 runs.
const EXPECTED: Duration = Duration::from_secs(60);

struct Fixture {
    root: tempfile::TempDir,
    profile: PathBuf,
    global: PathBuf,
    /// One app process: launches in it owe no restart notice.
    run: AppRun,
}
impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(profile.join("config.json"), r#"{"prepare-command":"true"}"#).unwrap();
        let global = root.path().join("global.json");
        std::fs::write(&global, "{}").unwrap();
        Self {
            root,
            profile,
            global,
            run: AppRun::new(),
        }
    }
    fn form(&self, name: &str) -> CreationForm {
        CreationForm {
            name: name.into(),
            role: None,
            repos: vec![],
            inputs: BTreeMap::new(),
            keep_coding_instructions: true,
            model: None,
            command: None,
            github_identity: None,
            sections: Default::default(),
        }
    }
    /// Creates a space, uncancelled, so it ends done or failed.
    fn create(&self, form: CreationForm) -> Result<Space, String> {
        match self.create_with(form, &CreationHandle::new()) {
            Ending::Done(space) => Ok(space),
            Ending::Failed(message) => Err(message),
            Ending::Cancelled => panic!("cancelled without a cancel"),
        }
    }
    fn create_with(&self, form: CreationForm, handle: &CreationHandle) -> Ending<Space> {
        let events: EventSink = Arc::new(|_| {});
        Space::create(
            &self.profile,
            form,
            &self.global,
            handle,
            &events,
            &mut vec![],
        )
    }
    fn repo(&self, name: &str) -> PathBuf {
        let source = self.profile.join("repos").join(name);
        std::fs::create_dir_all(&source).unwrap();
        git(&source, &["init", "-q", "-b", "main"]);
        git(
            &source,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "initial",
            ],
        );
        let remote = self.root.path().join(format!("{name}-remote.git"));
        git(
            self.root.path(),
            &[
                "clone",
                "--bare",
                source.to_str().unwrap(),
                remote.to_str().unwrap(),
            ],
        );
        git(
            &source,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&source, &["fetch", "origin"]);
        git(
            &source,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        source
    }
    fn context(&self) -> LaunchContext {
        let source = include_str!("../../devora-agent/tests/support/fake_cli.py")
            .split_once('\n')
            .unwrap()
            .1;
        // The agents' `claude`, first on their PATH.
        let bin = self.root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("claude");
        devora_test_programs::write_python_program(&program, source);
        LaunchContext {
            global_config: self.global.clone(),
            plugins: vec![],
            settings: json!({"env":{"SPACE_CONFIG":"explicit"}}),
            keychain: Arc::new(devora_platform::credentials::MemoryKeychain::default()),
            user_messages: Arc::new(devora_agent_space::user_messages::Unavailable),
            artifacts: Arc::new(devora_agent_space::artifacts::Unavailable),
            app_version: "0.0.0-test".into(),
            environment: BTreeMap::from([
                (
                    "PATH".into(),
                    format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
                ),
                ("HOME".into(), self.root.path().display().to_string()),
                (
                    "CLAUDE_CONFIG_DIR".into(),
                    self.root.path().join("claude").display().to_string(),
                ),
                (
                    "DEVORA_FAKE_FIXTURES".into(),
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../devora-agent/tests/fixtures/claude-2.1.312")
                        .display()
                        .to_string(),
                ),
                (
                    "DEVORA_FAKE_REPORT".into(),
                    self.root.path().join("report.jsonl").display().to_string(),
                ),
            ]),
        }
    }
}
fn git(cwd: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn creates_lists_locks_and_deletes_real_worktrees() {
    let fixture = Fixture::new();
    let source = fixture.repo("repo");
    let mut form = fixture.form("Delta");
    form.repos.push(source.display().to_string());
    let space = fixture.create(form.clone()).unwrap();
    let path = space.path().to_path_buf();
    assert!(path.join("memory").is_dir());
    assert!(path.join("repo/.git").is_file());
    assert!(!path.join("CLAUDE.md").exists());
    assert!(!path.join("task.json").exists());
    assert_eq!(
        Space::list(&fixture.profile).unwrap()[0]
            .identity
            .as_ref()
            .unwrap()
            .name,
        "Delta"
    );
    assert!(fixture
        .create(form)
        .err()
        .unwrap()
        .contains("already exists"));
    assert!(Space::open(&fixture.profile, "Delta")
        .err()
        .unwrap()
        .contains("in use"));
    assert!(Space::delete(&fixture.profile, "Delta")
        .unwrap_err()
        .contains("in use"));
    drop(space);
    Space::delete(&fixture.profile, "Delta").unwrap();
    assert!(!path.exists());
    assert!(!git(&source, &["worktree", "list", "--porcelain"]).contains(path.to_str().unwrap()));
}

#[test]
fn validates_names_repos_and_cleans_failed_or_cancelled_creation() {
    let fixture = Fixture::new();
    for name in [
        "",
        "..",
        "../outside",
        "nested/name",
        "hidden\\path",
        " leading",
        ".hidden",
        "line\nbreak",
    ] {
        assert!(fixture.create(fixture.form(name)).is_err(), "{name}");
    }
    let reserved = fixture.repo("memory");
    let mut form = fixture.form("bad-repo");
    form.repos.push(reserved.display().to_string());
    assert!(fixture
        .create(form)
        .err()
        .unwrap()
        .contains("reserved repo"));
    let source = fixture.repo("broken");
    git(
        &source,
        &[
            "remote",
            "set-url",
            "origin",
            fixture.root.path().join("missing.git").to_str().unwrap(),
        ],
    );
    let mut form = fixture.form("failed");
    form.repos.push(source.display().to_string());
    assert!(fixture.create(form).is_err());
    assert!(!fixture.profile.join("agent-spaces/failed").exists());
    let handle = CreationHandle::new();
    handle.request_cancel();
    assert!(matches!(
        fixture.create_with(fixture.form("cancelled"), &handle),
        Ending::Cancelled
    ));
    assert!(!fixture.profile.join("agent-spaces/cancelled").exists());
}

#[test]
fn a_cancelled_creation_whose_rollback_fails_ends_as_a_failure_that_says_so() {
    use devora_workspace::creation::CreationEvent;
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let mut form = fixture.form("stuck");
    form.repos.push(fixture.repo("repo").display().to_string());
    let space = fixture.profile.join("agent-spaces/stuck");
    let handle = CreationHandle::new();
    let events: EventSink = {
        let (handle, space) = (handle.clone(), space.clone());
        Arc::new(move |event| {
            if matches!(&event, CreationEvent::Step { label } if label == "Fetching repo") {
                handle.request_cancel();
                // Its entries can no longer be removed, so the rollback fails.
                std::fs::set_permissions(&space, std::fs::Permissions::from_mode(0o555)).unwrap();
            }
        })
    };

    let ending = Space::create(
        &fixture.profile,
        form,
        &fixture.global,
        &handle,
        &events,
        &mut vec![],
    );

    std::fs::set_permissions(&space, std::fs::Permissions::from_mode(0o755)).unwrap();
    let message = ending.unwrap_err();
    assert!(
        message.starts_with("cancelled, but the rollback failed: "),
        "{message}"
    );
    assert!(space.exists());
}

#[test]
fn frozen_rendering_merges_inputs_and_survives_template_removal() {
    let fixture = Fixture::new();
    let template = fixture.profile.join("instructions.md");
    std::fs::write(
        &template,
        "{{agent.name}}|{{agent.role}}|{{value}}|{{global}}|{{intro}}",
    )
    .unwrap();
    std::fs::write(&fixture.global,json!({"agent":{"role":"global role","inputs":{"value":"global","global":"from global"},"user-details":"global user"}}).to_string()).unwrap();
    std::fs::write(fixture.profile.join("config.json"),json!({"agent":{"template-file":"instructions.md","role":"profile role","inputs":{"value":"profile"},"user-details":"profile user"}}).to_string()).unwrap();
    let mut form = fixture.form("Delta");
    form.role = Some("form role".into());
    form.inputs
        .insert("value".into(), "form {{literal}}".into());
    let space = fixture.create_with(form, &CreationHandle::new()).unwrap();
    assert_eq!(
        space.instructions(),
        "Delta|form role|form {{literal}}|from global|profile user\n"
    );
    let id = space.saved_session().session_id.clone();
    drop(space);
    std::fs::remove_file(template).unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        r#"{"agent":{"template-file":"gone.md","role":"changed"},"claude":{"default-model":"sonnet","effort":"low"}}"#,
    )
    .unwrap();
    let reopened = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(reopened.instructions().contains("form role"));
    assert_eq!(reopened.saved_session().session_id, id);
    assert!(!reopened.saved_session().has_conversation);
    assert_eq!(reopened.form().inputs["value"], "form {{literal}}");
    let options = reopened.session_options(&fixture.context()).unwrap();
    assert_eq!(options.model, "sonnet");
    assert_eq!(options.effort.as_deref(), Some("low"));
    assert!(
        matches!(options.instructions,devora_agent::session::Instructions::Append(text) if text.contains("form role"))
    );
}

#[test]
fn missing_or_malformed_placeholders_fail_before_reservation() {
    let fixture = Fixture::new();
    let file = fixture.profile.join("template.md");
    std::fs::write(
        fixture.profile.join("config.json"),
        r#"{"agent":{"template-file":"template.md"}}"#,
    )
    .unwrap();
    for text in [
        "{{missing}}",
        "{{unclosed",
        "{{bad key}}",
        "unmatched}}",
        "{{nested{{key}}",
    ] {
        std::fs::write(&file, text).unwrap();
        assert!(fixture.create(fixture.form("bad")).is_err(), "{text}");
        assert!(!fixture.profile.join("agent-spaces/bad").exists());
    }
    assert_eq!(
        template::render(
            "{{k}}",
            &BTreeMap::from([("k".into(), "{{literal}}".into())])
        )
        .unwrap(),
        "{{literal}}"
    );
}

#[test]
fn incomplete_and_future_schema_entries_are_visible_and_deletable() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("incomplete")).unwrap();
    let path = space.path().join(".agent-space.db");
    drop(space);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute("UPDATE space SET ready=0", []).unwrap();
    drop(connection);
    assert!(Space::list(&fixture.profile).unwrap()[0]
        .error
        .as_ref()
        .unwrap()
        .contains("incomplete"));
    Space::delete(&fixture.profile, "incomplete").unwrap();
    let space = fixture.create(fixture.form("future")).unwrap();
    let path = space.path().join(".agent-space.db");
    drop(space);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.pragma_update(None, "user_version", 999).unwrap();
    drop(connection);
    assert!(Space::open(&fixture.profile, "future")
        .err()
        .unwrap()
        .contains("version 999"));
    Space::delete(&fixture.profile, "future").unwrap();
    std::fs::create_dir(fixture.profile.join("agent-spaces/abandoned")).unwrap();
    assert!(Space::list(&fixture.profile).unwrap()[0].error.is_some());
    Space::delete(&fixture.profile, "abandoned").unwrap();
}

#[tokio::test]
async fn session_events_are_persisted_before_delivery_and_reopen_roundtrips() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let path = space.path().join(".agent-space.db");
    let creation_id = space.saved_session().session_id.clone();
    let options = space.session_options(&context).unwrap();
    assert_eq!(options.permission_mode, "auto");
    assert_eq!(options.working_directory, space.path());
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    let id = match running.next_event().await.unwrap() {
        SessionEvent::Ready {
            session_id,
            resumed: false,
            ..
        } => session_id,
        event => panic!("unexpected initial event: {event:?}"),
    };
    assert_ne!(id, creation_id);
    let stored_id: String = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT session_id FROM space", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored_id, id);
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    tokio::time::timeout(EXPECTED, async {
        while let Some(event) = running.next_event().await {
            match event {
                SessionEvent::Message(Message::Known(KnownMessage::Result(result))) => {
                    assert_eq!(result.session_id, id);
                    let db = rusqlite::Connection::open(&path).unwrap();
                    assert!(db
                        .query_row("SELECT has_conversation FROM space", [], |row| row
                            .get::<_, bool>(0))
                        .unwrap());
                    break;
                }
                SessionEvent::Failed(error) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    let stopped = running.pause().await.unwrap();
    assert!(stopped.has_conversation);
    let reopened = Space::open(&fixture.profile, "Delta").unwrap();
    assert_eq!(reopened.saved_session().session_id, id);
    assert!(reopened.saved_session().has_conversation);
    let mut resumed = reopened.start(&context, log, &fixture.run).await.unwrap();
    assert!(matches!(
        resumed.next_event().await,
        Some(SessionEvent::Ready { resumed: true, .. })
    ));
    resumed.pause().await.unwrap();
}

#[tokio::test]
async fn dropping_after_a_cancelled_pause_persists_before_releasing_ownership() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("drop.log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    running.handle().send_turn("stream".into()).await.unwrap();
    tokio::time::timeout(EXPECTED,async {
        while let Some(event) = running.next_event().await {
            if matches!(event,SessionEvent::Message(Message::Raw(value)) if value["type"] == "fake_stream_ready") { break; }
        }
    }).await.unwrap();
    let handle = running.handle();
    let mut pausing = Box::pin(handle.pause());
    std::future::poll_fn(|cx| {
        use std::future::Future;
        assert!(pausing.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(pausing);
    drop(running);
    // Opening succeeds only after the asynchronous drop path has stopped the
    // child, written its StopInfo and released the OS lock.
    let reopened = tokio::time::timeout(EXPECTED, async {
        loop {
            match Space::open(&fixture.profile, "Delta") {
                Ok(space) => break space,
                Err(error) if error.contains("in use") => tokio::task::yield_now().await,
                Err(error) => panic!("{error}"),
            }
        }
    })
    .await
    .unwrap();
    assert!(reopened.saved_session().has_conversation);
}

#[test]
fn a_held_creation_keeps_the_catalogue_available_for_other_spaces() {
    use devora_workspace::creation::CreationEvent;
    use std::sync::{mpsc, Mutex};
    let fixture = Fixture::new();
    assert!(Space::list(&fixture.profile).unwrap().is_empty());
    assert!(
        !fixture.profile.join("agent-spaces").exists(),
        "listing is read-only"
    );
    drop(fixture.create(fixture.form("existing")).unwrap());
    drop(fixture.create(fixture.form("deletable")).unwrap());
    let source = fixture.repo("repo");
    let mut form = fixture.form("creating");
    form.repos.push(source.display().to_string());
    let (entered, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    let events: EventSink = Arc::new(move |event| {
        if matches!(event,CreationEvent::Step{label} if label == "Fetching repo") {
            entered.send(()).unwrap();
            released.lock().unwrap().recv_timeout(EXPECTED).unwrap();
        }
    });
    let profile = fixture.profile.clone();
    let global = fixture.global.clone();
    let worker = std::thread::spawn(move || {
        Space::create(
            &profile,
            form,
            &global,
            &CreationHandle::new(),
            &events,
            &mut vec![],
        )
    });
    waiting.recv_timeout(EXPECTED).unwrap();
    // Listing must also complete while a short catalogue mutation owns the lock.
    let catalogue = std::fs::OpenOptions::new()
        .write(true)
        .open(fixture.profile.join("agent-spaces/.lock"))
        .unwrap();
    fs2::FileExt::lock_exclusive(&catalogue).unwrap();
    let profile = fixture.profile.clone();
    let (listed, listing) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        listed.send(Space::list(&profile)).unwrap();
    });
    let result = listing.recv_timeout(EXPECTED);
    fs2::FileExt::unlock(&catalogue).unwrap();
    reader.join().unwrap();
    let entries = result
        .expect("listing must not wait for the catalogue lock")
        .unwrap();
    assert!(entries
        .iter()
        .find(|entry| entry.name == "creating")
        .unwrap()
        .error
        .as_ref()
        .unwrap()
        .contains("incomplete"));
    drop(Space::open(&fixture.profile, "existing").unwrap());
    Space::delete(&fixture.profile, "deletable").unwrap();
    release.send(()).unwrap();
    let completed = worker.join().unwrap().unwrap();
    assert_eq!(completed.identity().name, "creating");
}

#[test]
fn with_no_model_tier_set_an_agent_launches_with_none_and_claude_code_picks() {
    let fixture = Fixture::new();
    std::fs::write(&fixture.global, json!({}).to_string()).unwrap();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let options = space.session_options(&fixture.context()).unwrap();
    for tier in [
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
    ] {
        assert!(
            options.settings["env"].get(tier).is_none(),
            "{tier} in {}",
            options.settings
        );
    }
}

// What the agent runs, `submit_pr`'s `debi pr submit` included, takes its profile's settings (its task tracker), even when
// Devora itself was started from another profile's terminal.
#[test]
fn an_agent_runs_debi_as_its_own_profile() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut context = fixture.context();
    context
        .environment
        .insert("DEBI_PROFILE_PATH".into(), "/Users/someone/Other".into());
    let options = space.session_options(&context).unwrap();
    assert_eq!(
        Path::new(&options.environment["DEBI_PROFILE_PATH"]),
        fixture.profile.canonicalize().unwrap()
    );
}

#[test]
fn profile_model_aliases_reach_inline_settings_and_explicit_host_values_win() {
    let fixture = Fixture::new();
    std::fs::write(
        &fixture.global,
        json!({"claude":{
            "opus-model":"global-opus","sonnet-model":"global-sonnet","haiku-model":"global-haiku"
        }})
        .to_string(),
    )
    .unwrap();
    std::fs::write(fixture.profile.join("config.json"),json!({"claude":{
        "opus-model":"profile-opus","sonnet-model":"profile-sonnet","haiku-model":null,"permission-mode":"plan"
    }}).to_string()).unwrap();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut context = fixture.context();
    context.settings = json!({"env":{"ANTHROPIC_DEFAULT_OPUS_MODEL":"host-opus","HOST_ONLY":"keep"},"host_setting":true});
    let options = space.session_options(&context).unwrap();
    assert_eq!(
        options.settings["env"]["ANTHROPIC_DEFAULT_OPUS_MODEL"],
        "host-opus"
    );
    assert_eq!(
        options.settings["env"]["ANTHROPIC_DEFAULT_SONNET_MODEL"],
        "profile-sonnet"
    );
    assert!(options.settings["env"]
        .get("ANTHROPIC_DEFAULT_HAIKU_MODEL")
        .is_none());
    assert_eq!(options.settings["env"]["HOST_ONLY"], "keep");
    assert_eq!(options.settings["host_setting"], true);
    assert!(options.settings["env"]
        .get("DEVORA_CCC_PERMISSION_MODE")
        .is_none());
    assert_eq!(options.permission_mode, "auto");
}

// Both launches take the settings they share from one resolution (`ClaudeLaunchSettings`): each field, a marker here,
// is followed to where a terminal's `ccc` and an agent's launch take it, and a field added to it fails to compile here
// until it is followed too. What an agent takes otherwise is named, with why.
#[test]
fn ccc_and_an_agent_take_their_shared_launch_settings_from_one_resolution() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"name": "Work", "prepare-command": "true", "claude": {
            "command": "claude-marker", "effort": "max", "permission-mode": "marker-mode",
            "default-model": "marker-model", "opus-model": "marker-opus",
            "sonnet-model": "marker-sonnet", "haiku-model": "marker-haiku"
        }})
        .to_string(),
    )
    .unwrap();
    let program = write_command(&fixture, "claude-marker", "#!/bin/sh\nexec claude \"$@\"\n");
    let settings =
        devora_config::config::claude_launch(&fixture.global, fixture.profile.to_str()).unwrap();
    let devora_config::config::ClaudeLaunchSettings {
        command,
        effort,
        permission_mode,
        model,
        model_tiers,
    } = settings.clone();
    assert!(effort.stored);
    assert_eq!(model_tiers.len(), 3);

    // `ccc`: `debi` resolves this value at each run. It gives `devora_agent::ccc` the effort and the permission mode,
    // and runs the command and sets the models on the process itself (`debi/tests/ccc_golden.rs` follows all of it).
    let plugins = fixture.root.path().join("cc-plugins");
    std::fs::create_dir_all(plugins.join("judgess")).unwrap();
    let devora_agent::Ccc::Launch(ccc) = devora_agent::ccc(
        &[],
        Some(&plugins),
        effort.value.as_deref(),
        permission_mode.as_deref(),
        |_| None,
    ) else {
        panic!("not a launch");
    };
    let plugin_dir = plugins.join("judgess").display().to_string();
    assert_eq!(
        ccc.args,
        [
            "--plugin-dir",
            &plugin_dir,
            "--effort",
            effort.value.as_deref().unwrap(),
            "--permission-mode",
            permission_mode.as_deref().unwrap(),
        ]
        .map(std::ffi::OsString::from)
    );
    let env_defaults = devora_agent::ENV_DEFAULTS.map(|(k, v, _)| (k.to_owned(), v.to_owned()));
    assert_eq!(ccc.env, env_defaults);
    let models = settings.model_env();
    assert_eq!(models["ANTHROPIC_MODEL"], model.clone().unwrap());
    for (variable, value) in &model_tiers {
        assert_eq!(&models[*variable], value);
    }
    assert_eq!(settings.command, command);

    // An agent: the model tiers at every launch, and permission mode `auto` rather than the setting, since its prompts
    // go to Devora. Its plugins and environment defaults are its host's: `devora-core`'s `agents::launch` takes them
    // from `devora_agent::plugin_dirs` and `env_defaults`, the sources `ccc` takes its own from.
    let context = fixture.context();
    let agent_takes = |options: &devora_agent::session::SessionOptions| {
        for (variable, value) in &model_tiers {
            assert_eq!(
                options.settings["env"][*variable],
                json!(value),
                "{variable}"
            );
        }
        assert_eq!(options.permission_mode, "auto");
    };

    // A new agent stores the command, and starts with the effort the user set (one they didn't leaves it to Claude
    // Code: the form shows Claude Code's default), but with `opus` rather than the default model, which is `ccc`'s.
    let mut form = fixture.form("Delta");
    form.model = Some(model_defaults(&fixture.global, &fixture.profile).unwrap());
    let delta = fixture.create(form).unwrap();
    assert_eq!(delta.command(), command);
    let options = delta.session_options(&context).unwrap();
    agent_takes(&options);
    assert_eq!(options.program, program);
    assert_eq!(options.effort, effort.value);
    assert_eq!(options.model, devora_agent_space::DEFAULT_MODEL);

    // An agent from before the model and the command were chosen at creation takes the model and effort at each
    // launch, and runs `claude`, the command agents ran before the setting existed.
    let mut before = fixture.form("Legacy");
    before.command = None;
    legacy_space_with(&fixture, &before);
    let legacy = Space::open(&fixture.profile, "Legacy").unwrap();
    let options = legacy.session_options(&context).unwrap();
    agent_takes(&options);
    assert_eq!(options.program, fixture.root.path().join("bin/claude"));
    assert_eq!(options.model, model.unwrap());
    assert_eq!(options.effort, effort.value);

    // Where the profile sets no effort ("none"), `ccc` passes none, but that agent launches with Devora's default
    // rather than failing to.
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"name": "Work", "prepare-command": "true", "claude": {
            "command": "claude-marker", "effort": null, "default-model": "marker-model"
        }})
        .to_string(),
    )
    .unwrap();
    let options = legacy.session_options(&context).unwrap();
    assert_eq!(options.effort.as_deref(), Some("medium"));
}

// An agent's one memory is its space's `memory/`: Claude Code's auto-memory is off at every launch, by the switch that
// wins over a user's own settings, whatever the host passed. (The pinned-CLI suite asserts what the switch does.)
#[test]
fn every_launch_switches_claude_codes_auto_memory_off() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut context = fixture.context();
    context.settings = json!({"env":{"CLAUDE_CODE_DISABLE_AUTO_MEMORY":"0"}});
    let options = space.session_options(&context).unwrap();
    assert_eq!(
        options.settings["env"]["CLAUDE_CODE_DISABLE_AUTO_MEMORY"],
        "1"
    );
}

// Each group of Claude Code's built-in tools is on or off for an agent as its setting says, the profile's value winning
// over the global one; without one, only messages to helpers and the task tools are on. A change applies from the agent's
// next launch. (The pinned-CLI suite asserts what off does.)
#[test]
fn each_group_of_built_in_tools_is_on_or_off_as_the_agents_profile_says() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let context = fixture.context();
    let groups = |global: serde_json::Value, profile: serde_json::Value| {
        std::fs::write(&fixture.global, global.to_string()).unwrap();
        std::fs::write(fixture.profile.join("config.json"), profile.to_string()).unwrap();
        space.session_options(&context).unwrap().tool_groups
    };
    let defaults = BTreeSet::from([ToolGroup::HelperMessages, ToolGroup::Tasks]);
    assert_eq!(groups(json!({}), json!({})), defaults);
    let keys = [
        (ToolGroup::Worktrees, "worktree-tools"),
        (ToolGroup::ScheduledPrompts, "scheduled-prompts"),
        (ToolGroup::OtherSessions, "other-sessions"),
        (ToolGroup::RemoteTriggers, "remote-triggers"),
        (ToolGroup::Workflows, "workflows"),
        (ToolGroup::ReviewFindings, "review-findings"),
        (ToolGroup::PlanMode, "plan-mode"),
        (ToolGroup::Monitor, "monitor"),
        (ToolGroup::NotebookEditing, "notebook-editing"),
        (ToolGroup::DesignSync, "design-sync"),
        (ToolGroup::InlineWidgets, "inline-widgets"),
        (
            ToolGroup::FewerPermissionPrompts,
            "fewer-permission-prompts",
        ),
        (ToolGroup::HelperMessages, "helper-messages"),
        (ToolGroup::Tasks, "task-tools"),
    ];
    assert_eq!(keys.map(|(group, _)| group), ToolGroup::ALL);
    for (group, key) in keys {
        let on = json!({"agent":{key:true}});
        let off = json!({"agent":{key:false}});
        let with = &defaults | &BTreeSet::from([group]);
        let without = &defaults - &BTreeSet::from([group]);
        assert_eq!(groups(on.clone(), json!({})), with, "{key}");
        assert_eq!(groups(off.clone(), json!({})), without, "{key}");
        assert_eq!(groups(on.clone(), off.clone()), without, "{key}");
        assert_eq!(groups(off, on), with, "{key}");
    }
}

#[test]
fn a_chosen_model_and_effort_outlive_profile_changes_and_no_effort_leaves_it_to_claude_code() {
    let fixture = Fixture::new();
    let choose = |name: &str, effort: Option<&str>| {
        let mut form = fixture.form(name);
        form.model = Some(ModelChoice {
            model: "sonnet".into(),
            effort: effort.map(Into::into),
        });
        fixture.create(form).unwrap();
    };
    choose("Delta", Some("high"));
    choose("Echo", None);
    std::fs::write(
        fixture.profile.join("config.json"),
        r#"{"claude":{"default-model":"haiku","effort":"low"}}"#,
    )
    .unwrap();
    let options = |name: &str| {
        Space::open(&fixture.profile, name)
            .unwrap()
            .session_options(&fixture.context())
            .unwrap()
    };
    let delta = options("Delta");
    assert_eq!(
        (delta.model.as_str(), delta.effort.as_deref()),
        ("sonnet", Some("high"))
    );
    assert_eq!(options("Echo").effort, None);

    let mut form = fixture.form("Foxtrot");
    form.model = Some(ModelChoice {
        model: " ".into(),
        effort: Some("extreme".into()),
    });
    assert!(fixture.create(form).is_err());
}

/// A Claude Code command of the user's: an executable `script` called `name`, beside the agents' `claude`.
fn write_command(fixture: &Fixture, name: &str, script: &str) -> PathBuf {
    let file = fixture.root.path().join("bin").join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    devora_test_programs::write_program(&file, script);
    file
}

/// Sets the profile, named Work, to run `command` as Claude Code.
fn set_command(fixture: &Fixture, command: &str) {
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"name": "Work", "prepare-command": "true", "claude": {"command": command}})
            .to_string(),
    )
    .unwrap();
}

#[test]
fn an_agent_keeps_the_command_it_was_created_with_and_each_launch_looks_it_up_again() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let gateway = write_command(
        &fixture,
        "claude-gateway",
        "#!/bin/sh\nexec claude \"$@\"\n",
    );
    set_command(&fixture, "claude-gateway");
    fixture.create(fixture.form("Delta")).unwrap();
    // The profile moves on; the agent doesn't.
    set_command(&fixture, "claude-other");
    let delta = || Space::open(&fixture.profile, "Delta").unwrap();
    assert_eq!(delta().session_options(&context).unwrap().program, gateway);
    assert_eq!(
        delta().own_probe_options(&context).unwrap().program,
        gateway,
        "its models are its own command's"
    );
    assert_eq!(
        Space::probe_options(&context, &fixture.profile)
            .err()
            .unwrap(),
        "The Claude Code command “claude-other” for profile Work isn't on your login shell's PATH."
    );

    // A command that's gone fails the launch by name, and one installed since is found without reopening anything.
    std::fs::remove_file(&gateway).unwrap();
    assert_eq!(
        delta().session_options(&context).err().unwrap(),
        "The Claude Code command “claude-gateway” for profile Work isn't on your login shell's PATH."
    );
    write_command(
        &fixture,
        "claude-gateway",
        "#!/bin/sh\nexec claude \"$@\"\n",
    );
    assert_eq!(delta().session_options(&context).unwrap().program, gateway);

    set_command(&fixture, "~/bin/missing");
    fixture.create(fixture.form("Echo")).unwrap();
    assert_eq!(
        Space::open(&fixture.profile, "Echo")
            .unwrap()
            .session_options(&context)
            .err()
            .unwrap(),
        "The Claude Code command “~/bin/missing” for profile Work isn't a file you can run."
    );

    // Changing an agent's command takes the same rule as the setting, and is measured against its last launch that got
    // ready: one never launched has nothing to go back to.
    let mut echo = Space::open(&fixture.profile, "Echo").unwrap();
    assert_eq!(
        echo.set_command("bin/claude").unwrap_err(),
        "The Claude Code command must be a command name or a full path (/… or ~/…), not “bin/claude”"
    );
    assert!(echo.set_command("  ").is_err());
    echo.set_command(" claude-gateway ").unwrap();
    assert_eq!(echo.command(), "claude-gateway");
    assert_eq!(echo.changed_command().unwrap(), None);
    drop(echo);
    assert_eq!(
        Space::open(&fixture.profile, "Echo").unwrap().command(),
        "claude-gateway"
    );

    // An agent created before the setting existed has no command, and runs `claude`.
    let before: CreationForm = serde_json::from_value(json!({
        "name": "Foxtrot", "role": null, "repos": [], "inputs": {},
    }))
    .unwrap();
    assert_eq!(before.command, None);
    set_command(&fixture, "claude");
    fixture.create(fixture.form("Golf")).unwrap();
    assert_eq!(
        Space::open(&fixture.profile, "Golf")
            .unwrap()
            .session_options(&context)
            .unwrap()
            .program,
        fixture.root.path().join("bin/claude")
    );
}

#[tokio::test]
async fn a_command_that_does_not_answer_version_as_claude_code_fails_the_launch_by_name() {
    let fixture = Fixture::new();
    let context = fixture.context();
    write_command(&fixture, "claude-gateway", "#!/bin/sh\necho gateway 1.0\n");
    set_command(&fixture, "claude-gateway");
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let error = space
        .start(&context, log, &fixture.run)
        .await
        .err()
        .unwrap();
    assert!(!error.exited_before_ready, "it never ran as Claude Code");
    assert_eq!(
        error.message,
        "The Claude Code command “claude-gateway” for profile Work didn't answer --version as Claude Code does \
         (unrecognized Claude Code version: \"gateway 1.0\")."
    );
}

// The CLI Devora records, to stop one an earlier Devora left running, is the process it spawned: the wrapper, when the
// command is one that runs Claude Code as its child. Stopping that process's tree stops Claude Code too.
#[tokio::test]
async fn a_command_that_runs_claude_code_as_its_child_is_stopped_with_it() {
    let fixture = Fixture::new();
    let context = fixture.context();
    write_command(
        &fixture,
        "claude-gateway",
        "#!/bin/sh\nclaude \"$@\"\nexit $?\n",
    );
    set_command(&fixture, "claude-gateway");
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    settle(&mut running).await;

    let table = SystemProcessTable;
    let wrapper = recorded_cli(&fixture).unwrap();
    let claude = std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .rfind(|entry| entry["kind"] == "start")
        .unwrap()["pid"]
        .as_u64()
        .unwrap() as u32;
    assert_ne!(wrapper.pid, claude, "the wrapper didn't exec");
    assert!(table.get(claude).is_some());
    assert!(stop_tree(&table, wrapper, Duration::from_secs(5)).unwrap());
    assert_eq!(table.get(claude), None);
    let _ = running.pause().await;
}

#[test]
fn the_form_starts_with_opus_and_only_an_effort_the_user_set() {
    let fixture = Fixture::new();
    let defaults = || model_defaults(&fixture.global, &fixture.profile).unwrap();
    // The built-in effort default doesn't count as the user's choice.
    assert_eq!(
        defaults(),
        ModelChoice {
            model: "opus".into(),
            effort: None
        }
    );
    std::fs::write(&fixture.global, r#"{"claude":{"effort":"medium"}}"#).unwrap();
    assert_eq!(defaults().effort.as_deref(), Some("medium"));
    std::fs::write(
        fixture.profile.join("config.json"),
        r#"{"claude":{"effort":"max"}}"#,
    )
    .unwrap();
    assert_eq!(defaults().effort.as_deref(), Some("max"));
    // A profile that clears the effort leaves it to Claude Code, over User Defaults.
    std::fs::write(
        fixture.profile.join("config.json"),
        r#"{"claude":{"effort":null}}"#,
    )
    .unwrap();
    assert_eq!(defaults().effort, None);
}

#[test]
fn a_symlinked_agent_spaces_gives_every_path_under_it_through_its_target() {
    let fixture = Fixture::new();
    assert!(
        Space::list(&fixture.profile).unwrap().is_empty(),
        "no agent-spaces yet: no spaces, not an error"
    );
    let elsewhere = fixture
        .root
        .path()
        .canonicalize()
        .unwrap()
        .join("spaces-elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.profile.join("agent-spaces")).unwrap();
    std::fs::write(fixture.profile.join("instructions.md"), "{{space.path}}").unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"template-file":"instructions.md"}}).to_string(),
    )
    .unwrap();
    let named =
        devora_agent_space::preview(&fixture.profile, &fixture.global, &fixture.form("Delta"))
            .unwrap();

    let space = fixture.create(fixture.form("Delta")).unwrap();
    assert_eq!(space.path(), elsewhere.join("Delta"));
    assert_eq!(
        named.trim_end(),
        space.path().display().to_string(),
        "the instructions name the space's own path"
    );
    let listed = Space::list(&fixture.profile).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, space.path());
    assert_eq!(listed[0].identity.as_ref().unwrap().name, "Delta");
}

#[test]
fn creation_fields_list_form_only_then_prefilled_then_derived_with_their_sources() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.profile.join("instructions.md"),
        "{{agent.name}} {{agent.role}} {{team}} {{focus}} {{intro}} {{space.path}} {{ticket}} {{focus}}",
    )
    .unwrap();
    std::fs::write(
        &fixture.global,
        json!({"agent":{"user-details":"Tal"}}).to_string(),
    )
    .unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"agent":{"template-file":"instructions.md","inputs":{"team":"core"}}}).to_string(),
    )
    .unwrap();
    let fields = |form: &CreationForm| {
        devora_agent_space::fields(&fixture.profile, &fixture.global, form)
            .unwrap()
            .into_iter()
            .map(|f| (f.key, f.value, f.source))
            .collect::<Vec<_>>()
    };
    use devora_agent_space::Source::*;
    let some = |s: &str| Some(s.to_string());
    assert_eq!(
        fields(&fixture.form("")),
        vec![
            ("focus".into(), None, None),
            ("ticket".into(), None, None),
            (
                "agent.role".into(),
                some("a general-purpose assistant"),
                Some(Default)
            ),
            ("team".into(), some("core"), Some(Profile)),
            ("intro".into(), some("Tal"), Some(Global)),
            ("agent.name".into(), None, Some(Derived)),
            ("space.path".into(), None, Some(Derived)),
        ]
    );
    let named = fields(&fixture.form("Echo"));
    let space = std::fs::canonicalize(&fixture.profile)
        .unwrap()
        .join("agent-spaces/Echo");
    assert_eq!(named[5], ("agent.name".into(), some("Echo"), Some(Derived)));
    assert_eq!(
        named[6],
        (
            "space.path".into(),
            some(&space.to_string_lossy()),
            Some(Derived)
        )
    );
}

#[tokio::test]
async fn an_intention_write_failure_prevents_transport_and_uncommitted_publication() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Durable")).unwrap();
    let path = space.path().join(".agent-space.db");
    let log = Arc::new(Log::open(&fixture.root.path().join("failure.log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    assert!(matches!(
        running.next_event().await,
        Some(SessionEvent::Ready { .. })
    ));
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_user BEFORE INSERT ON events WHEN NEW.kind='user' BEGIN SELECT RAISE(ABORT,'injected intention failure'); END;").unwrap();
    let error = running
        .handle()
        .send_turn("must never reach CLI".into())
        .await
        .unwrap_err();
    assert!(error.contains("injected intention failure"), "{error}");
    while let Some(event) = running.next_event().await {
        if matches!(event, SessionEvent::Failed(_)) {
            break;
        }
    }
    let _ = running.pause().await;
    let history = Space::history_before(&fixture.profile, "Durable", None, 500).unwrap();
    assert!(history.iter().any(|item| matches!(&item.content,
        devora_agent::transcript::TranscriptContent::System { kind:devora_agent::transcript::SystemKind::Failure, text, .. }
            if text.contains("injected intention failure")
    )));
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    assert!(!report
        .lines()
        .any(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["kind"] == "user"));
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM events WHERE kind='user'", [], |row| {
                row.get::<_, u64>(0)
            })
            .unwrap(),
        0
    );
}

fn legacy_space(fixture: &Fixture, name: &str) -> (PathBuf, String) {
    legacy_space_with(fixture, &fixture.form(name))
}

/// A space as the first schema stored it, with `form` as its creation form.
fn legacy_space_with(fixture: &Fixture, form: &CreationForm) -> (PathBuf, String) {
    let name = form.name.as_str();
    let path = fixture.profile.join("agent-spaces").join(name);
    std::fs::create_dir_all(path.join("memory")).unwrap();
    let database = path.join(".agent-space.db");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(include_str!("fixtures/space-v1.sql"))
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    connection
        .execute(
            "INSERT INTO space VALUES(0,?1,'Legacy role',?2,'Frozen legacy instructions',?3,0,1)",
            rusqlite::params![name, serde_json::to_string(form).unwrap(), id],
        )
        .unwrap();
    (database, id)
}

#[tokio::test]
async fn a_real_v1_shape_lists_without_migration_then_upgrades_and_reopens_with_history() {
    let fixture = Fixture::new();
    let (database, previous_id) = legacy_space(&fixture, "Legacy");
    let connection = rusqlite::Connection::open(&database).unwrap();
    let version = || {
        connection
            .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
            .unwrap()
    };
    let listing = Space::list(&fixture.profile).unwrap();
    assert_eq!(listing.len(), 1);
    assert!(listing[0].error.is_none());
    assert!(Space::history_before(&fixture.profile, "Legacy", None, 50)
        .unwrap()
        .is_empty());
    assert_eq!(version(), 1);
    let space = Space::open(&fixture.profile, "Legacy").unwrap();
    assert_eq!(version(), 16);
    assert_eq!(space.instructions(), "Frozen legacy instructions");
    assert_eq!(space.identity().role, "Legacy role");
    assert_eq!(space.saved_session().session_id, previous_id);
    assert_eq!(
        connection
            .query_row(
                "SELECT session_id FROM cli_sessions ORDER BY position LIMIT 1",
                [],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        previous_id
    );
    let log = Arc::new(Log::open(&fixture.root.path().join("legacy.log")).unwrap());
    let mut running = space
        .start(&fixture.context(), log, &fixture.run)
        .await
        .unwrap();
    assert!(matches!(
        running.next_event().await,
        Some(SessionEvent::Ready { .. })
    ));
    running
        .handle()
        .send_turn("Legacy prompt".into())
        .await
        .unwrap();
    while let Some(event) = running.next_event().await {
        if matches!(
            event,
            SessionEvent::Message(Message::Known(KnownMessage::Result(_)))
        ) {
            break;
        }
    }
    running.pause().await.unwrap();
    let reopened = Space::open(&fixture.profile, "Legacy").unwrap();
    assert_eq!(version(), 16);
    assert!(reopened.history().unwrap().iter().any(|item| matches!(&item.content, devora_agent::transcript::TranscriptContent::User { text, .. } if text == "Legacy prompt")));
    assert!(
        reopened.instructions().starts_with("Hi,\n\nYou are Legacy"),
        "its launch rendered them again: {}",
        reopened.instructions()
    );
}

#[test]
fn a_failed_v1_migration_rolls_back_its_tables_and_version() {
    let fixture = Fixture::new();
    let (database, id) = legacy_space(&fixture, "Blocked");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE events (keep_me TEXT); INSERT INTO events VALUES('preserved');",
        )
        .unwrap();
    assert!(Space::open(&fixture.profile, "Blocked").is_err());
    assert_eq!(
        connection
            .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        1
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='cli_sessions'",
                [],
                |row| row.get::<_, u64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        connection
            .query_row("SELECT keep_me FROM events", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "preserved"
    );
    assert_eq!(
        connection
            .query_row("SELECT session_id FROM space", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        id
    );
}

#[tokio::test]
async fn large_history_reopens_with_only_the_tail_and_pages_back_in_order() {
    use devora_agent::transcript::{ItemState, TranscriptContent, TranscriptItem};
    use devora_agent_space::SpaceEvent;
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("History")).unwrap();
    let session = space.saved_session().session_id.clone();
    let mut db = rusqlite::Connection::open(space.path().join(".agent-space.db")).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT INTO cli_sessions(session_id,position) VALUES(?1,1)",
        [&session],
    )
    .unwrap();
    for sequence in 1..=650 {
        let item = TranscriptItem {
            sequence,
            cli_session: session.clone(),
            parent_tool_use_id: None,
            state: ItemState::Complete,
            content: TranscriptContent::Assistant {
                text: format!("item {sequence}"),
                model: None,
            },
            created_at_ms: None,
        };
        tx.execute(
            "INSERT INTO events(sequence,cli_session,kind,payload) VALUES(?1,?2,'assistant',?3)",
            rusqlite::params![sequence, session, serde_json::to_string(&item).unwrap()],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(db);
    drop(space);
    let reopened = Space::open(&fixture.profile, "History").unwrap();
    let tail = reopened.history().unwrap();
    assert_eq!(tail.len(), 200);
    assert_eq!(tail.first().unwrap().sequence, 451);
    assert_eq!(tail.last().unwrap().sequence, 650);
    let mut all = tail.clone();
    loop {
        let page =
            Space::history_before(&fixture.profile, "History", Some(all[0].sequence), 137).unwrap();
        if page.is_empty() {
            break;
        }
        all.splice(..0, page);
    }
    assert_eq!(
        all.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        (1..=650).collect::<Vec<_>>()
    );
    assert_eq!(
        Space::history_before(&fixture.profile, "History", None, 0)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        Space::history_before(&fixture.profile, "History", None, u32::MAX)
            .unwrap()
            .len(),
        500
    );
    let log = Arc::new(Log::open(&fixture.root.path().join("history.log")).unwrap());
    let mut running = reopened
        .start(&fixture.context(), log, &fixture.run)
        .await
        .unwrap();
    let Some(SpaceEvent::Restored(restored)) = running.next_update().await else {
        panic!("expected restored tail")
    };
    assert_eq!(restored, tail);
    while let Some(update) = running.next_update().await {
        if let SpaceEvent::Transcript(devora_agent::transcript::TranscriptChange::Upsert { item }) =
            update
        {
            assert_eq!(item.sequence, 651, "sequence must include evicted history");
            break;
        }
    }
    running.pause().await.unwrap();
}

// The time a UI shows on a row is the one its item was first stored with: the same on every update of the item, live
// and after a relaunch.
#[tokio::test]
async fn each_item_reaches_the_ui_with_the_time_it_was_first_stored() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    running.handle().send_turn("a turn".into()).await.unwrap();
    let mut live: std::collections::BTreeMap<u64, Vec<Option<u64>>> = Default::default();
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            match update {
                SpaceEvent::Transcript(devora_agent::transcript::TranscriptChange::Upsert {
                    item,
                }) => live
                    .entry(item.sequence)
                    .or_default()
                    .push(item.created_at_ms),
                SpaceEvent::TurnEnded => break,
                _ => {}
            }
        }
    })
    .await
    .expect("the turn ends");
    running.pause().await.unwrap();
    assert!(live.len() > 1, "the turn's prompt and its reply at least");
    let stored = Space::history_before(&fixture.profile, "Delta", None, 500).unwrap();
    for item in &stored {
        assert!(
            item.created_at_ms.is_some(),
            "item {} has a time",
            item.sequence
        );
        // The pause's exit note is stored after the turn, which is all this reads live.
        let times = live.get(&item.sequence).map_or(&[][..], Vec::as_slice);
        assert!(
            times.iter().all(|time| *time == item.created_at_ms),
            "item {} reached the UI with {times:?}, stored with {:?}",
            item.sequence,
            item.created_at_ms
        );
    }
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(&context, log, &fixture.run)
        .await
        .unwrap();
    let Some(SpaceEvent::Restored(restored)) = running.next_update().await else {
        panic!("expected the restored tail")
    };
    assert_eq!(restored, stored);
    running.pause().await.unwrap();
}

/// A profile whose agents are over their threshold after any turn: the lowest threshold, 10%, with the fake reporting a
/// 100,000-token window, which its recorded turn fills about 18% of.
fn compacting_after_any_turn(fixture: &Fixture) -> LaunchContext {
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"compact-threshold":10}}).to_string(),
    )
    .unwrap();
    let mut context = fixture.context();
    context
        .environment
        .insert("DEVORA_FAKE_CONTEXT_WINDOW".into(), "100000".into());
    context
}

#[tokio::test]
async fn over_the_threshold_the_agent_sweeps_then_devora_compacts_with_what_the_summary_keeps() {
    let fixture = Fixture::new();
    let context = compacting_after_any_turn(&fixture);
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    let mut contexts = vec![];
    let mut announcements = vec![];
    let mut steps = BTreeMap::new();
    let mut results = 0;
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            match update {
                SpaceEvent::Context(context) => contexts.push(context),
                SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => {
                    if let TranscriptContent::System {
                        kind: SystemKind::Compaction,
                        text,
                        detail_json,
                    } = item.content
                    {
                        // A step's own turn is a row of its own (its detail names the turn), upserted again as it settles.
                        if detail_json.contains("\"turn\"") {
                            steps.insert(item.sequence, text);
                        } else {
                            announcements.push(text);
                        }
                    }
                }
                SpaceEvent::Session(SessionEvent::Message(Message::Known(
                    KnownMessage::Result(_),
                ))) => {
                    results += 1;
                    // The user's turn, the sweep, then `/compact`.
                    if results == 3 {
                        break;
                    }
                }
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    running.pause().await.unwrap();

    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    let prompts: Vec<String> = report
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    assert_eq!(prompts[0], "first turn");
    assert!(
        prompts[1].starts_with("Devora: your context is nearly full")
            && prompts[1].contains("take a short sweep, not a save"),
        "{}",
        prompts[1]
    );
    assert!(
        prompts[2].starts_with("/compact Keep what is needed to carry on:"),
        "{}",
        prompts[2]
    );
    // Devora's two steps, then the boundary the CLI reports.
    assert_eq!(announcements.len(), 3, "{announcements:?}");
    assert_eq!(
        steps.into_values().collect::<Vec<_>>(),
        prompts[1..],
        "each step's turn is Devora's row, not the user's"
    );
    assert_eq!(
        announcements[0],
        "The context is 18% full: Devora asks the agent for a short sweep, then compacts."
    );
    assert!(announcements[1].contains("Devora compacts"));

    assert_eq!(contexts[0].threshold_percent, 10);
    assert!(contexts
        .iter()
        .any(|c| c.window_tokens == 100_000 && c.used_tokens > 10_000));
    assert_eq!(
        contexts.last().unwrap().used_tokens,
        2000,
        "the compaction's post_tokens"
    );
}

/// Sends `prompt` to a new agent, over its threshold after any turn when `compacting` (else under the default's), and
/// returns the contexts the space published and the prompts the CLI received by the time `results` turns have ended.
async fn contexts_and_prompts(
    compacting: bool,
    prompt: &str,
    results: usize,
) -> (Vec<devora_agent_space::Context>, Vec<String>) {
    let fixture = Fixture::new();
    let context = if compacting {
        compacting_after_any_turn(&fixture)
    } else {
        fixture.context()
    };
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    running.handle().send_turn(prompt.into()).await.unwrap();
    let mut contexts = vec![];
    let mut ended = 0;
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            match update {
                SpaceEvent::Context(context) => contexts.push(context),
                SpaceEvent::Session(SessionEvent::Message(Message::Known(
                    KnownMessage::Result(_),
                ))) => {
                    ended += 1;
                    if ended == results {
                        break;
                    }
                }
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{ended} of {results} turns ended; contexts: {contexts:?}"));
    running.pause().await.unwrap();
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    let prompts = report
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
        .collect();
    (contexts, prompts)
}

// The fake's subagent message reports a context of 4 tokens; the agent's own is the recorded turn's, over 10,000.
#[tokio::test]
async fn a_subagents_message_mid_turn_leaves_the_agents_context_alone() {
    let (contexts, _) = contexts_and_prompts(false, "subagent:mid", 1).await;
    let used: Vec<u64> = contexts.iter().map(|c| c.used_tokens).collect();
    assert!(used.iter().any(|&tokens| tokens > 10_000), "{used:?}");
    assert!(
        used.iter().all(|&tokens| tokens == 0 || tokens > 10_000),
        "the subagent's context never shows as the agent's: {used:?}"
    );
}

#[tokio::test]
async fn the_threshold_decides_on_the_agents_context_when_a_subagents_message_comes_last() {
    // The recorded turn fills about 18% of the window: over 10%, while the subagent's 4 tokens are not.
    let (_, prompts) = contexts_and_prompts(true, "subagent:last", 2).await;
    assert_eq!(prompts[0], "subagent:last");
    assert!(
        prompts[1].contains("take a short sweep"),
        "the compaction starts: {prompts:?}"
    );
}

#[tokio::test]
async fn pause_after_turn_waits_for_the_turn_and_wins_over_compaction() {
    let fixture = Fixture::new();
    let context = compacting_after_any_turn(&fixture);
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    let handle = running.handle();
    // The fake CLI holds this turn on a permission question until it is answered.
    handle.send_turn("permission".into()).await.unwrap();
    let request = tokio::time::timeout(EXPECTED, async {
        loop {
            if let Some(SpaceEvent::Session(SessionEvent::PermissionRequested {
                request_id, ..
            })) = running.next_update().await
            {
                return request_id;
            }
        }
    })
    .await
    .unwrap();
    let pausing = tokio::spawn(handle.pause_after_turn());
    assert_eq!(
        handle
            .send_turn("must stay unsent".into())
            .await
            .unwrap_err(),
        "This agent is pausing. It starts no new turn until it resumes."
    );
    handle
        .answer_permission(request, devora_agent::session::PermissionAnswer::Allow)
        .await
        .unwrap();
    tokio::time::timeout(EXPECTED, pausing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    let prompts = report
        .lines()
        .filter(|line| line.contains("\"kind\": \"user\"") || line.contains("\"kind\":\"user\""))
        .count();
    assert_eq!(
        prompts, 1,
        "the turn's result is over the threshold, but the pause wins: {report}"
    );
    // Already paused: it reports that stop and waits for the space to release its ownership.
    assert!(running.pause().await.unwrap().graceful);

    // An idle agent pauses at once.
    let idle = Space::open(&fixture.profile, "Delta").unwrap();
    let running = idle.start(&context, log, &fixture.run).await.unwrap();
    tokio::time::timeout(EXPECTED, running.handle().pause_after_turn())
        .await
        .unwrap()
        .unwrap();
}

#[test]
fn the_built_in_template_needs_only_a_name_and_leaves_no_gaps_for_unset_sections() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("Echo")).unwrap();
    let instructions = space.instructions().to_owned();
    assert!(
        instructions.starts_with(
            "Hi,\n\nYou are Echo and you are working with me as a general-purpose assistant.\n"
        ),
        "{instructions}"
    );
    assert!(!instructions.contains("{{"));
    assert!(
        !instructions.contains("\n\n\n"),
        "unset optional sections leave no runs of blank lines"
    );
    assert!(
        instructions.ends_with("as a detached HEAD.\n"),
        "{instructions}"
    );
}

#[test]
fn the_preview_is_what_creation_renders_and_coding_instructions_can_be_replaced() {
    let fixture = Fixture::new();
    let mut form = fixture.form("Echo");
    form.keep_coding_instructions = false;
    let preview = devora_agent_space::preview(&fixture.profile, &fixture.global, &form).unwrap();
    let space = fixture.create(form).unwrap();
    assert_eq!(preview, space.instructions());
    assert!(matches!(
        space.session_options(&fixture.context()).unwrap().instructions,
        devora_agent::session::Instructions::Replace(text) if text == preview
    ));

    // A template value only the form can fill makes the preview say why creation would fail.
    std::fs::write(
        fixture.profile.join("template.md"),
        "{{agent.name}} on {{team}}",
    )
    .unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"template-file":"template.md"}}).to_string(),
    )
    .unwrap();
    let error = devora_agent_space::preview(&fixture.profile, &fixture.global, &fixture.form(""))
        .unwrap_err();
    assert!(error.contains("team"), "{error}");
}

// A result the CLI produced by itself (background work finishing, a resume)
// leaves the sent turn running: it neither ends the turn in the chat, nor moves
// compaction on, nor lets a pause stop the agent mid-turn.
#[tokio::test]
async fn a_result_nobody_asked_for_leaves_the_sent_turn_running() {
    let fixture = Fixture::new();
    let context = compacting_after_any_turn(&fixture);
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    let handle = running.handle();
    handle.send_turn("unrequested-result".into()).await.unwrap();
    let mut unrequested = false;
    tokio::time::timeout(EXPECTED, async {
        loop {
            match running.next_update().await.unwrap() {
                SpaceEvent::Session(SessionEvent::Message(Message::Known(
                    KnownMessage::Result(_),
                ))) => unrequested = true,
                SpaceEvent::Session(SessionEvent::Message(Message::Raw(value)))
                    if value["type"] == "fake_stream_ready" =>
                {
                    break
                }
                SpaceEvent::TurnEnded => panic!("a result nobody asked for ended the turn"),
                SpaceEvent::Transcript(TranscriptChange::Upsert { item })
                    if matches!(
                        item.content,
                        TranscriptContent::System {
                            kind: SystemKind::Compaction,
                            ..
                        }
                    ) =>
                {
                    panic!("a result nobody asked for started compaction")
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert!(unrequested);
    // A prompt that meets the running turn waits for it; the pause asked after it then refuses it.
    let second = tokio::spawn({
        let handle = handle.clone();
        async move { handle.send_turn("second".into()).await }
    });
    // On this single-threaded runtime, the yield runs the send up to its wait for the reply: it is queued first.
    tokio::task::yield_now().await;
    let pausing = tokio::spawn(handle.pause_after_turn());
    handle.interrupt().await.unwrap();
    tokio::time::timeout(EXPECTED, async {
        while !matches!(running.next_update().await.unwrap(), SpaceEvent::TurnEnded) {}
    })
    .await
    .expect("the turn's own result ends it");
    tokio::time::timeout(EXPECTED, pausing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let refused = tokio::time::timeout(EXPECTED, second)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(
        refused.contains("pausing"),
        "the held prompt is refused, so its draft stays: {refused}"
    );
    let report: Vec<serde_json::Value> =
        std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let kinds: Vec<_> = report
        .iter()
        .map(|entry| entry["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds.iter().filter(|kind| **kind == "user").count(),
        1,
        "no compaction step was sent: {kinds:?}"
    );
    let interrupt = kinds.iter().position(|kind| *kind == "interrupt").unwrap();
    let eof = kinds.iter().position(|kind| *kind == "eof").unwrap();
    assert!(interrupt < eof, "the pause waited for the turn: {kinds:?}");
}

/// The notices (after a restart, or a stop) the fake CLI received, in order.
fn notices(fixture: &Fixture) -> Vec<serde_json::Value> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| {
            entry["kind"] == "user"
                && entry["message"]["content"].as_str().is_some_and(|text| {
                    text.starts_with("Devora restarted your session")
                        || text.starts_with("Devora had to stop your session")
                        || text.starts_with("Devora paused you")
                })
        })
        .collect()
}

/// Notice rows a launch showed, as (text, recovery).
fn notice_row(update: &SpaceEvent) -> Option<(u64, String, bool)> {
    let SpaceEvent::Transcript(TranscriptChange::Upsert { item }) = update else {
        return None;
    };
    let TranscriptContent::System {
        kind: SystemKind::RestartNotice,
        text,
        detail_json,
    } = &item.content
    else {
        return None;
    };
    let detail: serde_json::Value = serde_json::from_str(detail_json).unwrap();
    Some((item.sequence, text.clone(), detail["recovery"] == true))
}

/// Waits for the running turn's end, collecting the notice rows shown on the way.
async fn turn_end(
    running: &mut RunningSpace,
    rows: &mut std::collections::BTreeMap<u64, (String, bool)>,
) {
    tokio::time::timeout(EXPECTED, async {
        loop {
            let update = running.next_update().await.expect("the space stopped");
            if let Some((sequence, text, recovery)) = notice_row(&update) {
                rows.insert(sequence, (text, recovery));
            }
            match update {
                SpaceEvent::TurnEnded => return,
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("turn end deadline")
}

/// Lets a launch's notice, if it owes one, run to its end, then runs one turn of
/// the user's, which waits for a running notice. Returns the notice rows shown.
async fn settle(running: &mut RunningSpace) -> Vec<(String, bool)> {
    let mut rows = std::collections::BTreeMap::new();
    running.handle().send_turn("probe".into()).await.unwrap();
    // The probe's row comes after any notice's end, and its own end after it.
    let mut probe_shown = false;
    tokio::time::timeout(EXPECTED, async {
        loop {
            let update = running.next_update().await.expect("the space stopped");
            if let Some((sequence, text, recovery)) = notice_row(&update) {
                rows.insert(sequence, (text, recovery));
            }
            match update {
                SpaceEvent::Transcript(TranscriptChange::Upsert { item })
                    if matches!(&item.content, TranscriptContent::User { text, .. } if text == "probe") =>
                {
                    probe_shown = true
                }
                SpaceEvent::TurnEnded if probe_shown => return,
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .expect("the probe's turn end deadline");
    rows.into_values().collect()
}

/// A launch, in `run`, that holds itself at once, as a global hold does.
async fn launch_held(fixture: &Fixture, context: &LaunchContext, log: &Arc<Log>, run: &AppRun) {
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start_with_global_pause(context, log.clone(), Arc::new(|| true), run)
        .await
        .unwrap();
    while running.next_update().await.is_some() {}
    let _ = running.pause().await;
}

async fn launch_and_settle(
    fixture: &Fixture,
    context: &LaunchContext,
    log: &Arc<Log>,
    run: &AppRun,
) -> Vec<(String, bool)> {
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(context, log.clone(), run)
        .await
        .unwrap();
    let rows = settle(&mut running).await;
    running.pause().await.unwrap();
    rows
}

#[tokio::test]
async fn a_restart_owes_an_agent_one_notice_and_a_relaunch_in_the_same_run_none() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    assert!(
        launch_and_settle(&fixture, &context, &log, &fixture.run)
            .await
            .is_empty(),
        "without a conversation there is nothing to re-establish"
    );
    assert!(launch_and_settle(&fixture, &context, &log, &fixture.run)
        .await
        .is_empty());

    let restarted = AppRun::new();
    let rows = launch_and_settle(&fixture, &context, &log, &restarted).await;
    assert_eq!(
        rows,
        vec![(
            "Devora restarted: asked the agent to re-check its waits".into(),
            false
        )]
    );
    assert!(
        launch_and_settle(&fixture, &context, &log, &restarted)
            .await
            .is_empty(),
        "a relaunch in the same run owes nothing"
    );
    assert_eq!(
        launch_and_settle(&fixture, &context, &log, &AppRun::new())
            .await
            .len(),
        1,
        "a delivered notice doesn't cover a later restart"
    );

    let sent = notices(&fixture);
    assert_eq!(sent.len(), 2);
    assert_ne!(sent[0]["uuid"], sent[1]["uuid"]);
    let prompt = sent[0]["message"]["content"].as_str().unwrap();
    assert!(prompt.contains("re-establish whatever is gone"), "{prompt}");
    assert!(!prompt.contains("may repeat"), "{prompt}");
    // The notice is history too: a reopened chat shows it.
    let history = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .history()
        .unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|item| matches!(
                item.content,
                TranscriptContent::System {
                    kind: SystemKind::RestartNotice,
                    ..
                }
            ))
            .count(),
        2
    );
}

// A hold at launch (or a crash before the notice's attempt commits) leaves it
// owed, and a second restart before it goes out still owes only one.
#[tokio::test]
async fn a_notice_waits_out_holds_and_two_restarts_before_it_goes_out_owe_one() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    launch_held(&fixture, &context, &log, &AppRun::new()).await;
    let latest = AppRun::new();
    launch_held(&fixture, &context, &log, &latest).await;
    assert!(
        notices(&fixture).is_empty(),
        "a held agent gets nothing yet"
    );
    let rows = launch_and_settle(&fixture, &context, &log, &latest).await;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].1, "nothing was sent before, so it's no recovery");
    assert_eq!(notices(&fixture).len(), 1);
}

// The fake CLI dies on the notice, as a crash mid-delivery would, with Claude's
// saved session holding it or not. The next launch, in the same run, decides by
// that session alone. Missing from it is also what a crash between committing
// the attempt and sending it leaves, after which the agent never got the first:
// that one is marked as resent too, which its "may repeat" wording allows.
#[tokio::test]
async fn a_notice_cut_short_is_resent_as_a_recovery_unless_claudes_session_saved_it() {
    for saved in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        context.environment.insert(
            "DEVORA_FAKE_NOTICE_CRASH".into(),
            fixture.root.path().join("crashed").display().to_string(),
        );
        if saved {
            context
                .environment
                .insert("DEVORA_FAKE_NOTICE_SAVED".into(), "1".into());
        }
        let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
        fixture.create(fixture.form("Delta")).unwrap();
        launch_and_settle(&fixture, &context, &log, &fixture.run).await;

        let restarted = AppRun::new();
        let mut running = Space::open(&fixture.profile, "Delta")
            .unwrap()
            .start(&context, log.clone(), &restarted)
            .await
            .unwrap();
        let mut crashed = false;
        tokio::time::timeout(EXPECTED, async {
            loop {
                match running.next_update().await.unwrap() {
                    SpaceEvent::Session(SessionEvent::Exited { .. }) => crashed = true,
                    SpaceEvent::Session(SessionEvent::Ready { .. }) if crashed => break,
                    _ => {}
                }
            }
        })
        .await
        .expect("the CLI dies on the notice and comes back");
        running.pause().await.unwrap();

        let rows = launch_and_settle(&fixture, &context, &log, &restarted).await;
        let sent = notices(&fixture);
        if saved {
            assert!(rows.is_empty(), "the saved session shows it was delivered");
            assert_eq!(sent.len(), 1);
        } else {
            assert_eq!(
                rows,
                vec![(
                    "Devora restarted: asked the agent to re-check its waits (resent)".into(),
                    true
                )]
            );
            assert_eq!(sent.len(), 2);
            assert_ne!(sent[0]["uuid"], sent[1]["uuid"]);
            assert!(sent[1]["message"]["content"]
                .as_str()
                .unwrap()
                .contains("may repeat"));
        }
    }
}

// The zero-turn result a resume brings can arrive after the notice is sent.
// The notice's turn runs on until its own result.
#[tokio::test]
async fn a_result_nobody_asked_for_doesnt_end_the_notices_turn() {
    let fixture = Fixture::new();
    let mut context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    context
        .environment
        .insert("DEVORA_FAKE_NOTICE_UNREQUESTED".into(), "1".into());
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(&context, log.clone(), &AppRun::new())
        .await
        .unwrap();
    tokio::time::timeout(EXPECTED, async {
        loop {
            match running.next_update().await.unwrap() {
                SpaceEvent::Session(SessionEvent::Message(Message::Raw(value)))
                    if value["type"] == "fake_stream_ready" =>
                {
                    break
                }
                SpaceEvent::TurnEnded => {
                    panic!("a result nobody asked for ended the notice's turn")
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    // A prompt sent during the notice's turn waits for it, and goes once it has ended.
    let early = tokio::spawn({
        let handle = running.handle();
        async move { handle.send_turn("too early".into()).await }
    });
    // On this single-threaded runtime, the yield runs the send up to its wait for the reply: it is queued first.
    tokio::task::yield_now().await;
    assert!(
        !early.is_finished(),
        "the prompt waits for the notice's turn"
    );
    running.handle().interrupt().await.unwrap();
    tokio::time::timeout(EXPECTED, async {
        while !matches!(running.next_update().await.unwrap(), SpaceEvent::TurnEnded) {}
    })
    .await
    .expect("the notice's own result ends it");
    tokio::time::timeout(EXPECTED, early)
        .await
        .unwrap()
        .unwrap()
        .expect("the held prompt is sent after the notice's turn");
    running.pause().await.unwrap();
}

// A space from before restart notices has no record of its last launch: its
// first launch after the upgrade, itself a restart, owes one.
#[tokio::test]
async fn a_space_from_before_restart_notices_is_owed_one_on_its_first_launch_after_the_upgrade() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let database = fixture.profile.join("agent-spaces/Delta/.agent-space.db");
    let connection = rusqlite::Connection::open(&database).unwrap();
    connection
        .execute_batch(
            "DROP TABLE base_notices; ALTER TABLE space DROP COLUMN template_notice; DROP TABLE section_texts; ALTER TABLE space DROP COLUMN refresh_cut; ALTER TABLE space DROP COLUMN refresh_handoff; ALTER TABLE space DROP COLUMN compact_on_launch; ALTER TABLE space DROP COLUMN session_instructions; ALTER TABLE space DROP COLUMN original_form; ALTER TABLE space DROP COLUMN own_inputs; ALTER TABLE space DROP COLUMN previous_model; ALTER TABLE space DROP COLUMN memory_thread; ALTER TABLE space DROP COLUMN memory_over; DROP TABLE github_posted; ALTER TABLE space DROP COLUMN github_identity; DROP TABLE subscriptions; DROP TABLE notifications; ALTER TABLE space DROP COLUMN launched_command; ALTER TABLE events DROP COLUMN created_at; ALTER TABLE space DROP COLUMN compact_threshold; ALTER TABLE space DROP COLUMN cli_process; ALTER TABLE space DROP COLUMN launched_run; ALTER TABLE space DROP COLUMN restart_notice; PRAGMA user_version = 2;",
        )
        .unwrap();
    assert_eq!(
        launch_and_settle(&fixture, &context, &log, &fixture.run)
            .await
            .len(),
        1
    );
    assert_eq!(
        connection
            .pragma_query_value::<u32, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        16
    );
}

/// A stand-in for a CLI an earlier Devora left running: a parent whose child
/// made itself a session leader, as Claude Code's background shells do.
/// Returns the parent and the child's pid.
fn left_running() -> (std::process::Child, u32) {
    use std::io::BufRead;
    let mut parent = Command::new("python3")
        .args([
            "-c",
            "import os, time\n\
             pid = os.fork()\n\
             if pid == 0:\n    os.setsid(); time.sleep(60); os._exit(0)\n\
             print(pid, flush=True); time.sleep(60)",
        ])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufReader::new(parent.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    (parent, line.trim().parse().unwrap())
}

fn record_cli(fixture: &Fixture, cli: Option<&CliProcess>) {
    rusqlite::Connection::open(fixture.profile.join("agent-spaces/Delta/.agent-space.db"))
        .unwrap()
        .execute(
            "UPDATE space SET cli_process=?1",
            [cli.map(|cli| serde_json::to_string(cli).unwrap())],
        )
        .unwrap();
}

fn recorded_cli(fixture: &Fixture) -> Option<CliProcess> {
    rusqlite::Connection::open(fixture.profile.join("agent-spaces/Delta/.agent-space.db"))
        .unwrap()
        .query_row("SELECT cli_process FROM space", [], |row| {
            row.get::<_, Option<String>>(0)
        })
        .unwrap()
        .map(|cli| serde_json::from_str(&cli).unwrap())
}

#[tokio::test]
async fn a_launch_stops_a_cli_an_earlier_devora_left_running_before_resuming() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;

    let table = SystemProcessTable;
    let (mut orphan, shell) = left_running();
    let cli = CliProcess::of(&table, orphan.id()).unwrap();
    record_cli(&fixture, Some(&cli));
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    // Stopped before the new CLI started, so there is never a second writer.
    assert_eq!(table.get(orphan.id()), None);
    assert_eq!(table.get(shell), None, "its session-leading shell too");
    orphan.wait().unwrap();
    settle(&mut running).await;
    running.pause().await.unwrap();
    assert!(std::fs::read_to_string(fixture.root.path().join("log"))
        .unwrap()
        .contains(&format!(
            "stopped Claude Code (pid {}) that an earlier Devora left running",
            cli.pid
        )));
}

#[tokio::test]
async fn a_recorded_pid_that_another_process_now_has_is_left_alone() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;

    let table = SystemProcessTable;
    let (mut other, shell) = left_running();
    let live = CliProcess::of(&table, other.id()).unwrap();
    record_cli(
        &fixture,
        Some(&CliProcess {
            started: live.started + 1,
            ..live
        }),
    );
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    assert_eq!(table.get(other.id()).map(CliProcess::from), Some(live));
    assert!(table.get(shell).is_some());
    stop_tree(&table, live, Duration::from_secs(5)).unwrap();
    other.wait().unwrap();
}

#[tokio::test]
async fn the_running_cli_is_recorded_and_cleared_once_it_stops_under_devoras_watch() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    settle(&mut running).await;
    let started = std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|report| report["kind"] == "start")
        .unwrap();
    assert_eq!(
        recorded_cli(&fixture).map(|cli| serde_json::json!(cli.pid)),
        Some(started["pid"].clone())
    );
    running.pause().await.unwrap();
    assert_eq!(recorded_cli(&fixture), None);
}

/// Starts the agent's launch in `run`, sends `prompt`, waits until the fake CLI
/// holds that turn open, and pauses: the stop interrupts the turn.
async fn stop_mid_turn(fixture: &Fixture, context: &LaunchContext, log: &Arc<Log>, prompt: &str) {
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(context, log.clone(), &fixture.run)
        .await
        .unwrap();
    running.handle().send_turn(prompt.into()).await.unwrap();
    tokio::time::timeout(EXPECTED, async {
        loop {
            if let SpaceEvent::Session(SessionEvent::Message(Message::Raw(value))) =
                running.next_update().await.unwrap()
            {
                if value["type"] == "fake_stream_ready" {
                    return;
                }
            }
        }
    })
    .await
    .unwrap();
    running.pause().await.unwrap();
}

// The host pausing mid-turn (the tab closing, a quit, a hold) interrupts the turn, which the CLI ends with an error
// result; the space asked for that stop, so the transcript keeps it as one: "Turn stopped", not a failure.
#[tokio::test]
async fn a_turn_the_host_paused_mid_way_ends_stopped_not_failed() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    stop_mid_turn(&fixture, &context, &log, "stream").await;
    let results: Vec<(String, serde_json::Value)> =
        Space::history_before(&fixture.profile, "Delta", None, 500)
            .unwrap()
            .into_iter()
            .filter_map(|item| match item.content {
                devora_agent::transcript::TranscriptContent::System {
                    kind: devora_agent::transcript::SystemKind::Result,
                    text,
                    detail_json,
                } => Some((text, serde_json::from_str(&detail_json).unwrap())),
                _ => None,
            })
            .collect();
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0].0, "Turn stopped");
    assert_eq!(results[0].1["stopped"], true);
}

// In one run: a clean idle stop owes nothing, while a stop that interrupted a
// turn, or had to be forced, ended the agent's background work and owes it the
// notice at its next launch.
#[tokio::test]
async fn a_stop_that_interrupted_a_turn_owes_the_notice_and_a_clean_idle_stop_none() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    assert!(
        launch_and_settle(&fixture, &context, &log, &fixture.run)
            .await
            .is_empty(),
        "a clean idle stop owes nothing"
    );
    stop_mid_turn(&fixture, &context, &log, "stream").await;
    assert_eq!(
        launch_and_settle(&fixture, &context, &log, &fixture.run).await,
        vec![(
            "Devora stopped the agent to pause it: asked it to re-check its waits".into(),
            false
        )]
    );
    assert!(launch_and_settle(&fixture, &context, &log, &fixture.run)
        .await
        .is_empty());
    let sent = notices(&fixture);
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["message"]["content"]
        .as_str()
        .unwrap()
        .contains("to pause it"));
}

// A forced stop (here the turn ignores the interrupt) stops the CLI's whole
// tree, its session-leading background shell included, and owes the notice.
#[tokio::test]
async fn a_forced_stop_ends_the_cli_with_its_background_shell_and_owes_the_notice() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    stop_mid_turn(&fixture, &context, &log, "background-shell").await;
    let shell = std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|report| report["kind"] == "background")
        .unwrap()["pid"]
        .as_u64()
        .unwrap() as u32;
    assert_eq!(
        SystemProcessTable.get(shell),
        None,
        "a forced stop leaves no background shell running"
    );
    assert_eq!(
        launch_and_settle(&fixture, &context, &log, &fixture.run)
            .await
            .len(),
        1
    );
}

/// The context the space publishes next.
async fn next_context(running: &mut RunningSpace) -> devora_agent_space::Context {
    tokio::time::timeout(EXPECTED, async {
        loop {
            match running.next_update().await {
                Some(SpaceEvent::Context(context)) => return context,
                Some(SpaceEvent::Session(SessionEvent::Failed(error))) => panic!("{error}"),
                Some(_) => {}
                None => panic!("the space stopped before publishing its context"),
            }
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn an_agents_own_threshold_outlives_a_restart_and_clearing_it_follows_the_profile_again() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"compact-threshold":70}}).to_string(),
    )
    .unwrap();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    let start = || async {
        Space::open(&fixture.profile, "Delta")
            .unwrap()
            .start(&context, log.clone(), &fixture.run)
            .await
            .unwrap()
    };

    let mut running = start().await;
    let first = next_context(&mut running).await;
    assert_eq!(
        (
            first.threshold_percent,
            first.default_threshold_percent,
            first.own_threshold_percent
        ),
        (70, 70, None)
    );
    running
        .handle()
        .set_compact_threshold(Some(70))
        .await
        .unwrap();
    assert_eq!(
        next_context(&mut running).await.own_threshold_percent,
        Some(70),
        "the profile's value, but the agent's own: a later profile change won't reach it"
    );
    running
        .handle()
        .set_compact_threshold(Some(40))
        .await
        .unwrap();
    assert_eq!(next_context(&mut running).await.threshold_percent, 40);
    for outside in [0, 9, 91, 100] {
        assert_eq!(
            running
                .handle()
                .set_compact_threshold(Some(outside))
                .await
                .err()
                .as_deref(),
            Some(devora_config::agent::COMPACT_THRESHOLD_REFUSED),
            "{outside}"
        );
    }
    for limit in [10, 90] {
        running
            .handle()
            .set_compact_threshold(Some(limit))
            .await
            .unwrap();
        assert_eq!(next_context(&mut running).await.threshold_percent, limit);
    }
    running
        .handle()
        .set_compact_threshold(Some(40))
        .await
        .unwrap();
    assert_eq!(next_context(&mut running).await.threshold_percent, 40);
    running.pause().await.unwrap();

    let mut running = start().await;
    let restarted = next_context(&mut running).await;
    assert_eq!(
        (
            restarted.threshold_percent,
            restarted.default_threshold_percent,
            restarted.own_threshold_percent
        ),
        (40, 70, Some(40)),
        "its own, beside the profile's"
    );
    running.handle().set_compact_threshold(None).await.unwrap();
    let cleared = next_context(&mut running).await;
    assert_eq!(
        (cleared.threshold_percent, cleared.own_threshold_percent),
        (70, None)
    );
    running.pause().await.unwrap();

    let mut running = start().await;
    assert_eq!(next_context(&mut running).await.threshold_percent, 70);
    running.pause().await.unwrap();

    // Stored before the range (1 to 100 was valid then): used as its nearest limit, kept as stored, not rewritten.
    let db = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .path()
        .join(".agent-space.db");
    let stored = || {
        rusqlite::Connection::open(&db)
            .unwrap()
            .query_row(
                "SELECT compact_threshold FROM space WHERE id=0",
                [],
                |row| row.get::<_, Option<u8>>(0),
            )
            .unwrap()
    };
    for (old, used) in [(100, 90), (3, 10)] {
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute("UPDATE space SET compact_threshold=?1 WHERE id=0", [old])
            .unwrap();
        let mut running = start().await;
        let context = next_context(&mut running).await;
        assert_eq!(
            (context.threshold_percent, context.own_threshold_percent),
            (used, Some(old))
        );
        running.pause().await.unwrap();
        assert_eq!(stored(), Some(old), "reading rewrites nothing");
    }
}

#[tokio::test]
async fn compact_now_sweeps_then_compacts_under_the_threshold_once_at_a_time() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    // The recorded turn fills about 2% of its window, far under the default threshold.
    let mut rows = BTreeMap::new();
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    turn_end(&mut running, &mut rows).await;

    running.handle().compact_now().await.unwrap();
    assert_eq!(
        running.handle().compact_now().await.unwrap_err(),
        "A compaction is already under way."
    );
    let mut progress = vec![];
    let mut announcements = vec![];
    let mut steps = BTreeMap::new();
    let mut results = 0;
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            match update {
                SpaceEvent::Context(context) => progress.push(context.progress),
                SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => {
                    if let TranscriptContent::System {
                        kind: SystemKind::Compaction,
                        text,
                        detail_json,
                    } = item.content
                    {
                        // A step's own turn is a row of its own (its detail names the turn), upserted again as it settles.
                        if detail_json.contains("\"turn\"") {
                            steps.insert(item.sequence, text);
                        } else {
                            announcements.push(text);
                        }
                    }
                }
                SpaceEvent::Session(SessionEvent::Message(Message::Known(
                    KnownMessage::Result(_),
                ))) => {
                    results += 1;
                    // The sweep, then `/compact`.
                    if results == 2 {
                        break;
                    }
                }
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    running.pause().await.unwrap();

    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    let prompts: Vec<String> = report
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(prompts.len(), 3, "{prompts:?}");
    assert!(
        prompts[1].starts_with("Devora: the user asked to compact"),
        "{}",
        prompts[1]
    );
    assert!(prompts[2].starts_with("/compact Keep"), "{}", prompts[2]);
    assert_eq!(steps.into_values().collect::<Vec<_>>(), prompts[1..]);
    assert!(
        announcements[0].starts_with("Compaction requested at"),
        "{announcements:?}"
    );
    assert!(announcements[1].contains("Devora compacts"));
    assert_eq!(
        progress.last(),
        Some(&devora_agent_space::CompactionProgress::Idle),
        "{progress:?}"
    );
}

// Once the context is too full for any ordinary turn, the sweep is refused, while `/compact` still works: Devora compacts
// without the sweep, and sends nothing after it. Should `/compact` fail too, the transcript says so. Either way, Claude
// Code's error comes first, then what Devora does about it.
#[tokio::test]
async fn a_sweep_refused_as_too_long_compacts_without_it_and_a_failed_compact_says_so() {
    let sweep = "Devora: the user asked to compact";
    for compact_fails in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        let too_long = if compact_fails {
            format!("{sweep}|/compact")
        } else {
            sweep.to_owned()
        };
        context
            .environment
            .insert("DEVORA_FAKE_TOO_LONG".into(), too_long);
        let space = fixture.create(fixture.form("Delta")).unwrap();
        let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
        let mut running = space.start(&context, log, &fixture.run).await.unwrap();
        running
            .handle()
            .send_turn("first turn".into())
            .await
            .unwrap();
        turn_end(&mut running, &mut BTreeMap::new()).await;

        running.handle().compact_now().await.unwrap();
        // Every row from the compaction on, in transcript order.
        let mut rows = BTreeMap::new();
        let mut progress = None;
        let turns = 2;
        let mut ended = 0;
        tokio::time::timeout(EXPECTED, async {
            while let Some(update) = running.next_update().await {
                match update {
                    SpaceEvent::Context(context) => progress = Some(context.progress),
                    SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => {
                        let row = match item.content {
                            TranscriptContent::Assistant { text, .. } => {
                                format!("assistant: {text}")
                            }
                            TranscriptContent::User { text, .. } => format!("user: {text}"),
                            TranscriptContent::System {
                                kind: SystemKind::CliText,
                                text,
                                ..
                            } => format!("cli: {text}"),
                            TranscriptContent::System {
                                kind: SystemKind::Compaction,
                                text,
                                ..
                            } => {
                                format!("compaction: {text}")
                            }
                            TranscriptContent::System {
                                kind: SystemKind::Warning,
                                text,
                                ..
                            } => {
                                format!("warning: {text}")
                            }
                            TranscriptContent::System {
                                kind: SystemKind::Failure,
                                text,
                                ..
                            } => {
                                format!("failure: {text}")
                            }
                            TranscriptContent::System {
                                kind: SystemKind::Result,
                                text,
                                ..
                            } => {
                                format!("result: {text}")
                            }
                            _ => continue,
                        };
                        rows.insert(item.sequence, row);
                    }
                    SpaceEvent::TurnEnded => ended += 1,
                    SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                    _ => {}
                }
                // A failure's row follows its turn's end.
                let failure_shown = rows.values().any(|row| row.starts_with("failure: "));
                if ended == turns && failure_shown == compact_fails {
                    break;
                }
            }
        })
        .await
        .unwrap();
        running.pause().await.unwrap();

        let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
        let prompts: Vec<String> = report
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter(|entry| entry["kind"] == "user")
            .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
            .collect();
        let rows: Vec<&str> = rows
            .values()
            .map(|row| match row.as_str() {
                "assistant: Prompt is too long" => row.as_str(),
                row if row.starts_with("assistant: ") => "assistant: (a reply)",
                row if row.starts_with(&format!("compaction: {sweep}")) => {
                    "compaction: (the sweep)"
                }
                row if row.starts_with("compaction: /compact Keep") => "compaction: (/compact)",
                row if row.starts_with("cli: This session is being continued") => {
                    "cli: (the summary)"
                }
                row => row,
            })
            .collect();
        assert!(prompts[1].starts_with(sweep), "{prompts:?}");
        assert!(prompts[2].starts_with("/compact Keep"), "{prompts:?}");
        assert_eq!(
            prompts.len(),
            3,
            "nothing after the compaction: {prompts:?}"
        );
        // Devora's two steps are its own rows, never the user's, and so is what the CLI writes as the user.
        let mut expected = vec![
            "compaction: Compaction requested at 1% full: Devora asks the agent for a short sweep, then compacts.",
            "compaction: (the sweep)",
            "assistant: Prompt is too long",
            "result: Turn ended with an error",
            "warning: The context is too full for the agent's sweep: Devora compacts the conversation now.",
            "compaction: (/compact)",
        ];
        if compact_fails {
            expected.extend([
                "assistant: Prompt is too long",
                "result: Turn ended with an error",
                "failure: Devora couldn't compact the conversation. Press Compact Now to try again, or send /compact as a prompt.",
            ]);
        } else {
            expected.extend([
                "compaction: Conversation compacted",
                "cli: (the summary)",
                "cli: Compacted",
                "result: Turn completed",
            ]);
        }
        assert_eq!(rows, expected);
        assert_eq!(progress, Some(devora_agent_space::CompactionProgress::Idle));
    }
}

// A quit asks every agent to pause, including one whose own pause after its
// turn (a hold's, say) has already stopped it. That isn't a problem: it gets
// the stop the actor recorded, graceful or forced, and only that one stop, so
// a forced one is reported and owes one notice.
#[tokio::test]
async fn pausing_an_agent_its_own_pause_already_stopped_reports_that_stop() {
    for forced in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
        fixture.create(fixture.form("Delta")).unwrap();
        launch_and_settle(&fixture, &context, &log, &fixture.run).await;
        if forced {
            context
                .environment
                .insert("DEVORA_FAKE_HANG_AT_EOF".into(), "1".into());
        }
        let mut running = Space::open(&fixture.profile, "Delta")
            .unwrap()
            .start(&context, log.clone(), &fixture.run)
            .await
            .unwrap();
        tokio::time::timeout(EXPECTED, running.handle().pause_after_turn())
            .await
            .unwrap()
            .unwrap();
        let stop = running.pause().await.unwrap();
        assert_eq!(stop.graceful, !forced);
        let mut persisted = vec![];
        while let Some(update) = running.next_update().await {
            if let SpaceEvent::Session(SessionEvent::Stopped(info)) = update {
                persisted.push(info);
            }
        }
        assert_eq!(
            persisted,
            vec![stop],
            "one stop, the one the actor persisted"
        );
        context.environment.remove("DEVORA_FAKE_HANG_AT_EOF");
        let rows = launch_and_settle(&fixture, &context, &log, &fixture.run).await;
        assert_eq!(rows.len(), usize::from(forced), "{rows:?}");
    }
}

/// Launches in the fixture's run, starts the fake CLI's background work
/// (`prompt`), lets the turn end, then pauses after it, as the Pause button does.
async fn pause_with_background_work(
    fixture: &Fixture,
    context: &LaunchContext,
    log: &Arc<Log>,
    prompt: &str,
) -> Vec<SpaceEvent> {
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(context, log.clone(), &fixture.run)
        .await
        .unwrap();
    running.handle().send_turn(prompt.into()).await.unwrap();
    let mut rows = std::collections::BTreeMap::new();
    turn_end(&mut running, &mut rows).await;
    let pausing = tokio::spawn(running.handle().pause_after_turn());
    let mut updates = vec![];
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            updates.push(update);
        }
    })
    .await
    .expect("the pause ends the space");
    pausing.await.unwrap().unwrap();
    updates
}

fn report_kinds(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| {
            ["stop_task", "notification_turn", "interrupt", "eof"]
                .contains(&entry["kind"].as_str().unwrap())
        })
        // The fake reports every control request by kind, and a stopped task again with its ID.
        .filter(|entry| entry["kind"] != "stop_task" || entry["task_id"].is_string())
        .map(|entry| match entry["task_id"].as_str() {
            Some(task) => format!("stop_task {task}"),
            None => entry["kind"].as_str().unwrap().to_owned(),
        })
        .collect()
}

// A pause stops the agent's background work through the CLI, shells first, cuts
// a stopped subagent's notification turn short (else the agent could start the
// work again), and only then closes the input, so the CLI exits by itself. The
// next launch tells the agent exactly what was stopped. With
// `DEVORA_FAKE_AGENT_TURN_DELAY` that turn starts only after the last
// `stop_task` returns, and the input must still stay open for it.
#[tokio::test]
async fn a_pause_stops_background_work_first_and_the_notice_names_it() {
    for late in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        if late {
            context
                .environment
                .insert("DEVORA_FAKE_AGENT_TURN_DELAY".into(), "0.5".into());
        }
        let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
        fixture.create(fixture.form("Delta")).unwrap();
        launch_and_settle(&fixture, &context, &log, &fixture.run).await;
        let updates = pause_with_background_work(&fixture, &context, &log, "background-work").await;
        let kinds = report_kinds(&fixture);
        let start = kinds
            .iter()
            .position(|kind| kind.starts_with("stop_task"))
            .unwrap();
        assert_eq!(
            kinds[start..],
            [
                "stop_task shell-1",
                "stop_task agent-1",
                "notification_turn",
                "interrupt",
                "eof"
            ],
            "late: {late}"
        );
        let stopped = updates
            .iter()
            .find_map(|update| match update {
                SpaceEvent::Session(SessionEvent::Stopped(info)) => Some(info.clone()),
                _ => None,
            })
            .unwrap();
        assert!(
            stopped.graceful,
            "nothing was left running, so the CLI exited by itself"
        );
        assert_eq!(
            launch_and_settle(&fixture, &context, &log, &fixture.run).await,
            vec![(
                "Devora paused the agent and stopped a watcher (shell), a CI wait (subagent): asked it to re-establish what it needs".into(),
                false
            )]
        );
        let sent = notices(&fixture);
        assert_eq!(sent.len(), 1);
        assert!(sent[0]["message"]["content"]
            .as_str()
            .unwrap()
            .contains("a watcher (shell), a CI wait (subagent)"));
    }
}

// A task that won't stop leaves the pause to the worker's grace and forced
// stop, and the notice still names everything the pause set out to stop.
#[tokio::test]
async fn a_task_that_wont_stop_falls_back_to_the_pause_and_its_notice_still_names_the_work() {
    let fixture = Fixture::new();
    let mut context = fixture.context();
    context
        .environment
        .insert("DEVORA_FAKE_STOP_FAILS".into(), "shell-1".into());
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let updates =
        pause_with_background_work(&fixture, &context, &log, "background-work:shell").await;
    assert!(updates.iter().any(|update| matches!(update,
        SpaceEvent::Session(SessionEvent::Warning(warning)) if warning.contains("couldn't stop a background task"))));
    let rows = launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].0.contains("stopped a watcher (shell)"), "{rows:?}");
}

async fn next_chosen(running: &mut RunningSpace) -> ChosenModel {
    tokio::time::timeout(EXPECTED, async {
        loop {
            if let Some(SpaceEvent::ChosenModel(chosen)) = running.next_update().await {
                return chosen;
            }
        }
    })
    .await
    .unwrap()
}

fn models_told(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "set_model")
        .map(|entry| entry["model"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_chosen_model_is_stored_at_once_and_told_to_the_cli_only_between_turns_the_last_one_winning(
) {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Foxtrot")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    let handle = running.handle();
    // The fake CLI holds this turn on a permission question until it is answered, then replies.
    handle
        .send_turn("permission-then-reply".into())
        .await
        .unwrap();
    let request = tokio::time::timeout(EXPECTED, async {
        loop {
            if let Some(SpaceEvent::Session(SessionEvent::PermissionRequested {
                request_id, ..
            })) = running.next_update().await
            {
                return request_id;
            }
        }
    })
    .await
    .unwrap();

    handle.set_model("claude-sonnet-5-5".into()).await.unwrap();
    handle.set_model("claude-opus-5-5".into()).await.unwrap();
    let chosen = ChosenModel {
        set_to: Some("claude-opus-5-5".into()),
        awaiting_reply: true,
        not_taken: None,
    };
    assert_eq!(
        next_chosen(&mut running).await.set_to.as_deref(),
        Some("claude-sonnet-5-5")
    );
    assert_eq!(next_chosen(&mut running).await, chosen);
    assert_eq!(
        models_told(&fixture),
        Vec::<String>::new(),
        "never mid-turn"
    );

    handle
        .answer_permission(request, devora_agent::session::PermissionAnswer::Allow)
        .await
        .unwrap();
    // The turn's own replies came from the model it started on, so the change still awaits one.
    assert_eq!(next_chosen(&mut running).await, chosen, "told, and taken");
    assert_eq!(models_told(&fixture), ["claude-opus-5-5"]);
    handle.send_turn("hello".into()).await.unwrap();
    assert_eq!(
        next_chosen(&mut running).await,
        ChosenModel {
            awaiting_reply: false,
            ..chosen
        },
        "the first reply since the change clears its mark"
    );

    // Idle: told at once. A CLI that refuses it keeps the stored choice, and says so.
    handle.set_model("refused".into()).await.unwrap();
    let refused = ChosenModel {
        set_to: Some("refused".into()),
        awaiting_reply: true,
        not_taken: None,
    };
    assert_eq!(next_chosen(&mut running).await, refused);
    assert_eq!(
        next_chosen(&mut running).await,
        ChosenModel {
            not_taken: Some("model refused".into()),
            awaiting_reply: false,
            ..refused
        },
        "a refused model never replies, so nothing awaits it"
    );
    assert!(running.pause().await.unwrap().graceful);
    let stored = Space::open(&fixture.profile, "Foxtrot").unwrap();
    assert_eq!(stored.form().model.as_ref().unwrap().model, "refused");
}

/// A space whose fake CLI starts turns of its own (as when a background task reports) on cues the test writes.
struct OwnTurns {
    fixture: Fixture,
    cues: PathBuf,
    log: Arc<Log>,
}

impl OwnTurns {
    fn new() -> Self {
        let fixture = Fixture::new();
        let cues = fixture.root.path().join("own-turns");
        std::fs::create_dir_all(&cues).unwrap();
        let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
        fixture.create(fixture.form("Delta")).unwrap();
        Self { fixture, cues, log }
    }

    async fn start(&self) -> RunningSpace {
        self.launch(self.fixture.context()).await
    }

    /// As `start`, with every turn taking the context over the threshold (`compacting_after_any_turn`).
    async fn start_compacting(&self) -> RunningSpace {
        self.launch(compacting_after_any_turn(&self.fixture)).await
    }

    async fn launch(&self, mut context: LaunchContext) -> RunningSpace {
        context.environment.insert(
            "DEVORA_FAKE_OWN_TURNS".into(),
            self.cues.display().to_string(),
        );
        Space::open(&self.fixture.profile, "Delta")
            .unwrap()
            .start(&context, self.log.clone(), &self.fixture.run)
            .await
            .unwrap()
    }

    fn cue(&self, name: &str) {
        std::fs::write(self.cues.join(name), "").unwrap();
    }

    /// Starts a turn of the CLI's own, and returns once the actor has seen it start.
    async fn begin(&self, running: &mut RunningSpace) {
        self.cue("start");
        until(running, "the agent's own turn to start", |update| {
            matches!(
                update,
                SpaceEvent::Session(SessionEvent::Message(Message::Known(KnownMessage::System(
                    devora_agent::protocol::System::Init { .. }
                ))))
            )
        })
        .await;
    }

    /// The fake's report, in order: what reached the CLI, and its own turns ending.
    fn reported(&self) -> Vec<String> {
        std::fs::read_to_string(self.fixture.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .filter_map(|entry| match entry["kind"].as_str().unwrap() {
                "own_turn_ended" | "eof" | "set_model" | "interrupt" => {
                    Some(entry["kind"].as_str().unwrap().to_owned())
                }
                "user" => Some(format!(
                    "user {}",
                    entry["message"]["content"].as_str().unwrap_or("")
                )),
                _ => None,
            })
            .collect()
    }
}

impl OwnTurns {
    /// The report once it has an entry starting with `prefix`: Devora publishes what it sends once it's committed,
    /// before the CLI has read it.
    async fn reported_with(&self, prefix: &str) -> Vec<String> {
        tokio::time::timeout(EXPECTED, async {
            loop {
                let reported = self.reported();
                if reported.iter().any(|entry| entry.starts_with(prefix)) {
                    return reported;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {prefix} in {:?}", self.reported()))
    }
}

/// Waits for an update `done` accepts; `what` names it in a failure, so a timeout says which wait it was.
async fn until(running: &mut RunningSpace, what: &str, mut done: impl FnMut(&SpaceEvent) -> bool) {
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            if done(&update) {
                return;
            }
        }
        panic!("the space ended waiting for {what}");
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

fn position(reported: &[String], prefix: &str) -> usize {
    reported
        .iter()
        .position(|entry| entry.starts_with(prefix))
        .unwrap_or_else(|| panic!("no {prefix} in {reported:?}"))
}

// A pause during a turn the CLI started itself waits for that turn's end, as it does for a turn Devora sent: the
// CLI's input closes only after it.
#[tokio::test]
async fn a_pause_waits_for_a_turn_the_cli_started_itself() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    space.begin(&mut running).await;
    let pausing = tokio::spawn(running.handle().pause_after_turn());
    // Commands are handled in order: once this one is answered, the actor has seen the pause.
    running.handle().set_compact_threshold(None).await.unwrap();
    assert!(!pausing.is_finished());
    space.cue("end");
    tokio::time::timeout(EXPECTED, pausing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reported = space.reported();
    assert!(
        position(&reported, "own_turn_ended") < position(&reported, "eof"),
        "{reported:?}"
    );
}

// What a launch that can't resume through a new command goes back to is the command that last actually ran.
#[tokio::test]
async fn a_changed_command_is_measured_against_the_last_launch_that_got_ready() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    write_command(
        &fixture,
        "claude-gateway",
        "#!/bin/sh\nexec claude \"$@\"\n",
    );
    fixture.create(fixture.form("Delta")).unwrap();
    let open = || Space::open(&fixture.profile, "Delta").unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    assert_eq!(open().changed_command().unwrap(), None);

    let mut space = open();
    space.set_command("claude-other").unwrap();
    assert_eq!(space.changed_command().unwrap().as_deref(), Some("claude"));
    // Changed again before any launch through a new one: still the one that ran.
    space.set_command("claude-gateway").unwrap();
    assert_eq!(space.changed_command().unwrap().as_deref(), Some("claude"));
    drop(space);

    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let mut space = open();
    assert_eq!(
        space.changed_command().unwrap(),
        None,
        "it got ready through the gateway"
    );
    space.set_command("claude").unwrap();
    assert_eq!(
        space.changed_command().unwrap().as_deref(),
        Some("claude-gateway")
    );
}

// A switch of command with a model stores both at once, and going back restores the command that last ran with the
// model the agent had before the switch, even after a second switch; a launch that got ready leaves nothing to restore.
#[tokio::test]
async fn going_back_from_a_switch_with_a_model_restores_the_model_it_had() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    let open = || Space::open(&fixture.profile, "Delta").unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let before = open().form().model.clone();
    let choice = |model: &str| ModelChoice {
        model: model.into(),
        effort: None,
    };

    let mut space = open();
    space
        .switch_command("claude-gateway", choice("acme-1"))
        .unwrap();
    space
        .switch_command("claude-other", choice("acme-2"))
        .unwrap();
    drop(space);
    let reopened = open();
    assert_eq!(
        reopened.command(),
        "claude-other",
        "stored, not only in memory"
    );
    assert_eq!(reopened.form().model, Some(choice("acme-2")));
    drop(reopened);

    let mut space = open();
    space.use_previous_command().unwrap();
    drop(space);
    let back = open();
    assert_eq!(back.command(), "claude");
    assert_eq!(
        back.form().model,
        before,
        "the model from before the first switch"
    );
    drop(back);

    // A plain change of command goes back to the command alone.
    let mut space = open();
    space.set_model("sonnet").unwrap();
    space.set_command("claude-other").unwrap();
    space.use_previous_command().unwrap();
    assert_eq!(
        space.form().model.as_ref().map(|m| m.model.as_str()),
        Some("sonnet")
    );
    // A launch through the new command that got ready leaves no model to go back to: a later plain change goes back to
    // that command alone.
    write_command(
        &fixture,
        "claude-gateway",
        "#!/bin/sh\nexec claude \"$@\"\n",
    );
    space
        .switch_command("claude-gateway", choice("haiku"))
        .unwrap();
    drop(space);
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let mut space = open();
    space.set_command("claude").unwrap();
    space.use_previous_command().unwrap();
    assert_eq!(space.command(), "claude-gateway");
    assert_eq!(space.form().model, Some(choice("haiku")));
}

// Clearing the conversation gives the agent a new one at its next launch, while Devora's record of the old one stays.
#[tokio::test]
async fn a_cleared_conversation_starts_anew_and_keeps_its_history_under_a_row_saying_so() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let mut space = Space::open(&fixture.profile, "Delta").unwrap();
    let before = space.saved_session().clone();
    assert!(before.has_conversation);
    let items_before = space.history().unwrap().len();

    space.clear_conversation().unwrap();
    let cleared = space.saved_session().clone();
    assert_ne!(cleared.session_id, before.session_id);
    assert!(!cleared.has_conversation);
    let history = space.history().unwrap();
    assert_eq!(
        history.len(),
        items_before + 1,
        "the old conversation stays"
    );
    assert!(
        matches!(
            &history.last().unwrap().content,
            TranscriptContent::System { kind: SystemKind::Warning, text, .. }
                if text == devora_agent_space::CONVERSATION_CLEARED
        ),
        "{:?}",
        history.last()
    );
    drop(space);

    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let launched = std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .rfind(|entry| entry["kind"] == "start")
        .unwrap();
    let args: Vec<&str> = launched["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg.as_str())
        .collect();
    assert!(!args.contains(&"--resume"), "{args:?}");
    let started = args[args.iter().position(|arg| *arg == "--session-id").unwrap() + 1];
    assert_ne!(started, before.session_id);
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(space.saved_session().has_conversation, "the new one");
    assert_eq!(space.saved_session().session_id, started);
    assert!(space.history().unwrap().len() > items_before + 1);
}

// A variant's suffix is what asks Claude Code for it, so it's stored, launched with and told exactly as listed.
#[tokio::test]
async fn a_models_variant_is_stored_launched_with_and_told_with_its_suffix() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let mut form = fixture.form("Delta");
    form.model = Some(ModelChoice {
        model: "claude-fable-5-2[1m]".into(),
        effort: None,
    });
    let space = fixture.create(form).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    let launched = std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .rfind(|entry| entry["kind"] == "start")
        .unwrap();
    let args: Vec<&str> = launched["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg.as_str())
        .collect();
    assert_eq!(
        args[args.iter().position(|arg| *arg == "--model").unwrap() + 1],
        "claude-fable-5-2[1m]"
    );

    running.handle().set_model("opus[1m]".into()).await.unwrap();
    assert_eq!(
        next_chosen(&mut running).await.set_to.as_deref(),
        Some("opus[1m]")
    );
    while models_told(&fixture).is_empty() {
        next_chosen(&mut running).await;
    }
    assert_eq!(models_told(&fixture), ["opus[1m]"]);
    running.pause().await.unwrap();
    let stored = Space::open(&fixture.profile, "Delta").unwrap();
    assert_eq!(stored.form().model.as_ref().unwrap().model, "opus[1m]");
}

// A model chosen during a turn the CLI started itself is told to the CLI once that turn ends, never mid-turn.
#[tokio::test]
async fn a_model_chosen_during_a_turn_the_cli_started_itself_is_told_after_it() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    space.begin(&mut running).await;
    running.handle().set_model("sonnet".into()).await.unwrap();
    assert!(!space.reported().iter().any(|entry| entry == "set_model"));
    space.cue("end");
    let reported = space.reported_with("set_model").await;
    assert!(
        position(&reported, "own_turn_ended") < position(&reported, "set_model"),
        "{reported:?}"
    );
    running.pause().await.unwrap();
}

// A compaction asked for during a turn the CLI started itself starts at that turn's end, as during Devora's own.
#[tokio::test]
async fn a_compaction_asked_for_during_a_turn_the_cli_started_itself_starts_at_its_end() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    space.begin(&mut running).await;
    running.handle().compact_now().await.unwrap();
    assert!(!space
        .reported()
        .iter()
        .any(|entry| entry.starts_with("user ")));
    space.cue("end");
    let reported = space.reported_with("user ").await;
    assert!(
        position(&reported, "own_turn_ended") < position(&reported, "user "),
        "{reported:?}"
    );
    running.pause().await.unwrap();
}

const SAVE_MEMORY: &str = "user Devora: your context is nearly full";

// An agent that works from its background tasks is compacted too: a turn the CLI started itself that ends over the
// threshold starts the sweep turn, as a turn Devora sent does.
#[tokio::test]
async fn a_turn_the_cli_started_itself_that_ends_over_the_threshold_starts_the_compaction() {
    let space = OwnTurns::new();
    let mut running = space.start_compacting().await;
    space.begin(&mut running).await;
    space.cue("end");
    let reported = space.reported_with(SAVE_MEMORY).await;
    assert!(
        position(&reported, "own_turn_ended") < position(&reported, SAVE_MEMORY),
        "{reported:?}"
    );
    running.pause().await.unwrap();
}

// A pause asked for during the agent's own turn wins over the compaction that turn's end would start, as it does after
// a turn Devora sent: the agent pauses at that end, and no sweep turn is sent.
#[tokio::test]
async fn a_pause_during_the_agents_own_turn_wins_over_the_compaction_its_end_would_start() {
    let space = OwnTurns::new();
    let mut running = space.start_compacting().await;
    space.begin(&mut running).await;
    let pausing = tokio::spawn(running.handle().pause_after_turn());
    // Commands are handled in order: once this one is answered, the actor has seen the pause.
    running.handle().set_compact_threshold(None).await.unwrap();
    space.cue("end");
    tokio::time::timeout(EXPECTED, pausing)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reported = space.reported();
    assert!(
        position(&reported, "own_turn_ended") < position(&reported, "eof"),
        "{reported:?}"
    );
    assert!(
        !reported.iter().any(|entry| entry.starts_with(SAVE_MEMORY)),
        "{reported:?}"
    );
}

// A prompt that joined the agent's own turn makes it Devora's: the compaction waits for that turn's end, and starts once.
#[tokio::test]
async fn a_compaction_waits_for_a_prompt_that_joined_the_agents_own_turn() {
    let space = OwnTurns::new();
    let mut running = space.start_compacting().await;
    space.begin(&mut running).await;
    running.handle().send_turn("drift".into()).await.unwrap();
    assert!(!space
        .reported()
        .iter()
        .any(|entry| entry.starts_with(SAVE_MEMORY)));
    space.cue("end");
    let reported = space.reported_with(SAVE_MEMORY).await;
    assert!(
        position(&reported, "user drift") < position(&reported, SAVE_MEMORY),
        "{reported:?}"
    );
    let reported = space.reported_with("user /compact").await;
    let saves = reported
        .iter()
        .filter(|entry| entry.starts_with(SAVE_MEMORY))
        .count();
    assert_eq!(saves, 1, "{reported:?}");
    running.pause().await.unwrap();
}

// A prompt sent during a turn the CLI started itself joins that turn, whose one result answers it (as the pinned CLI
// does): the turn is then Devora's, it ends with that result, and the agent pauses after it.
#[tokio::test]
async fn a_prompt_sent_during_a_turn_the_cli_started_itself_joins_it() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    space.begin(&mut running).await;
    running.handle().send_turn("drift".into()).await.unwrap();
    until(&mut running, "our turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    tokio::time::timeout(EXPECTED, running.handle().pause_after_turn())
        .await
        .expect("no turn is left running")
        .unwrap();
}

// However a turn the CLI started itself ends (its result, Stop's interrupted result, or the CLI crashing during it),
// it ends: nothing is left waiting for it, and the agent pauses at once afterwards.
#[tokio::test]
async fn a_turn_the_cli_started_itself_never_outlives_its_end() {
    for ending in ["result", "stop", "crash"] {
        let space = OwnTurns::new();
        let mut running = space.start().await;
        space.begin(&mut running).await;
        match ending {
            "result" => space.cue("end"),
            "stop" => {
                running.handle().interrupt().await.unwrap();
            }
            _ => space.cue("crash"),
        }
        until(
            &mut running,
            "the agent's own turn to end",
            |update| match ending {
                "crash" => matches!(update, SpaceEvent::Session(SessionEvent::Exited { .. })),
                _ => matches!(
                    update,
                    SpaceEvent::Session(SessionEvent::Message(Message::Known(
                        KnownMessage::Result(_)
                    )))
                ),
            },
        )
        .await;
        if ending == "crash" {
            // The worker restarts the CLI after a crash; the agent is idle again once it's back.
            until(
                &mut running,
                "the restarted session to be ready",
                |update| matches!(update, SpaceEvent::Session(SessionEvent::Ready { .. })),
            )
            .await;
        }
        tokio::time::timeout(EXPECTED, running.handle().pause_after_turn())
            .await
            .unwrap_or_else(|_| panic!("{ending}: the turn stuck"))
            .unwrap();
    }
}

async fn next_chosen_effort(running: &mut RunningSpace) -> ChosenEffort {
    tokio::time::timeout(EXPECTED, async {
        loop {
            if let Some(SpaceEvent::ChosenEffort(chosen)) = running.next_update().await {
                return chosen;
            }
        }
    })
    .await
    .unwrap()
}

fn efforts_told(fixture: &Fixture) -> Vec<serde_json::Value> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "apply_flag_settings")
        .map(|entry| entry["settings"]["effortLevel"].clone())
        .collect()
}

#[tokio::test]
async fn a_chosen_effort_is_stored_at_once_and_told_to_the_cli_only_between_turns_the_last_one_winning(
) {
    let fixture = Fixture::new();
    let mut context = fixture.context();
    context
        .environment
        .insert("DEVORA_FAKE_EFFORT_REFUSED".into(), "low".into());
    let space = fixture.create(fixture.form("Golf")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    let handle = running.handle();
    // The fake CLI holds this turn on a permission question until it is answered.
    handle.send_turn("permission".into()).await.unwrap();
    let request = tokio::time::timeout(EXPECTED, async {
        loop {
            if let Some(SpaceEvent::Session(SessionEvent::PermissionRequested {
                request_id, ..
            })) = running.next_update().await
            {
                return request_id;
            }
        }
    })
    .await
    .unwrap();

    handle.set_effort(Some("high".into())).await.unwrap();
    handle.set_effort(Some("max".into())).await.unwrap();
    let max = ChosenEffort {
        set_to: Some("max".into()),
        pending: true,
        not_taken: None,
    };
    assert_eq!(
        next_chosen_effort(&mut running).await.set_to.as_deref(),
        Some("high")
    );
    assert_eq!(next_chosen_effort(&mut running).await, max);
    assert!(efforts_told(&fixture).is_empty(), "never mid-turn");

    handle
        .answer_permission(request, devora_agent::session::PermissionAnswer::Allow)
        .await
        .unwrap();
    assert_eq!(
        next_chosen_effort(&mut running).await,
        ChosenEffort {
            pending: false,
            ..max
        },
        "told when the turn ended"
    );
    assert_eq!(efforts_told(&fixture), [serde_json::json!("max")]);

    // Idle: told at once. Claude Code default is no level; a CLI that refuses a level keeps it stored, and says why.
    handle.set_effort(None).await.unwrap();
    assert_eq!(next_chosen_effort(&mut running).await.set_to, None);
    handle.set_effort(Some("low".into())).await.unwrap();
    let refused = loop {
        let chosen = next_chosen_effort(&mut running).await;
        if chosen.not_taken.is_some() {
            break chosen;
        }
    };
    assert_eq!(
        refused,
        ChosenEffort {
            set_to: Some("low".into()),
            pending: false,
            not_taken: Some("effort refused".into())
        }
    );
    assert_eq!(
        efforts_told(&fixture),
        [
            serde_json::json!("max"),
            serde_json::Value::Null,
            serde_json::json!("low")
        ]
    );
    assert!(running.pause().await.unwrap().graceful);
    let stored = Space::open(&fixture.profile, "Golf").unwrap();
    assert_eq!(
        stored.form().model.as_ref().unwrap().effort.as_deref(),
        Some("low")
    );
}

// The chat learns of a turn the CLI started itself from the space: `AgentTurnStarted` and `AgentTurnEnded` bracket it.
// A prompt sent during it joins it, so that turn ends as the prompt's, with one `TurnEnded` and no `AgentTurnEnded`.
#[tokio::test]
async fn the_space_publishes_a_turn_the_cli_started_itself_and_its_end() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    space.cue("start");
    until(&mut running, "the agent's own turn to start", |update| {
        matches!(update, SpaceEvent::AgentTurnStarted)
    })
    .await;
    space.cue("end");
    until(&mut running, "the agent's own turn to end", |update| {
        matches!(update, SpaceEvent::AgentTurnEnded)
    })
    .await;

    space.cue("start");
    until(&mut running, "the agent's own turn to start", |update| {
        matches!(update, SpaceEvent::AgentTurnStarted)
    })
    .await;
    running.handle().send_turn("drift".into()).await.unwrap();
    let mut ends = vec![];
    until(&mut running, "our turn to end", |update| {
        match update {
            SpaceEvent::TurnEnded => ends.push("ours"),
            SpaceEvent::AgentTurnEnded => ends.push("the agent's"),
            _ => {}
        }
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    assert_eq!(ends, ["ours"]);
    running.pause().await.unwrap();
}

/// The user row with `text`, as `update` carries it, if it does.
fn user_row(update: &SpaceEvent, text: &str) -> Option<Option<devora_agent::transcript::Delivery>> {
    match update {
        SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => match &item.content {
            TranscriptContent::User {
                text: sent,
                delivery,
                ..
            } if sent == text => Some(*delivery),
            _ => None,
        },
        _ => None,
    }
}

fn stored_delivery(fixture: &Fixture, text: &str) -> Option<devora_agent::transcript::Delivery> {
    Space::history_before(&fixture.profile, "Delta", None, 500)
        .unwrap()
        .into_iter()
        .find_map(|item| match item.content {
            TranscriptContent::User {
                text: sent,
                delivery,
                ..
            } if sent == text => Some(delivery),
            _ => None,
        })
        .expect("the row is stored")
}

impl OwnTurns {
    /// As `start`, with a prompt sent into the CLI's own turn waiting for the agent's next step (the `step` cue).
    async fn start_waiting(&self) -> RunningSpace {
        let mut context = self.fixture.context();
        context
            .environment
            .insert("DEVORA_FAKE_FOLDED_WAITS".into(), "1".into());
        self.launch(context).await
    }
}

// A prompt sent into a turn the agent started itself waits for the agent's next step, and its row says so until the
// CLI reports the agent has it ("started"); stored, as every row is.
#[tokio::test]
async fn a_prompt_sent_into_the_agents_turn_waits_until_the_agent_has_it() {
    use devora_agent::transcript::Delivery;
    let space = OwnTurns::new();
    let mut running = space.start_waiting().await;
    space.begin(&mut running).await;
    running.handle().send_turn("Joins it".into()).await.unwrap();
    until(&mut running, "the row to wait", |update| {
        user_row(update, "Joins it") == Some(Some(Delivery::Waiting))
    })
    .await;
    assert_eq!(
        stored_delivery(&space.fixture, "Joins it"),
        Some(Delivery::Waiting)
    );
    space.cue("step");
    until(&mut running, "the row to clear", |update| {
        user_row(update, "Joins it") == Some(None)
    })
    .await;
    assert_eq!(stored_delivery(&space.fixture, "Joins it"), None);
    running.pause().await.unwrap();
}

// A prompt sent just as the agent starts a turn of its own, before Devora has read that turn's start, joins it and waits
// like one sent into it.
#[tokio::test]
async fn a_prompt_sent_as_the_agent_starts_its_own_turn_waits_until_the_agent_has_it() {
    use devora_agent::transcript::Delivery;
    let space = OwnTurns::new();
    let mut running = space.start_waiting().await;
    space.cue("race");
    running
        .handle()
        .send_turn("Just in time".into())
        .await
        .unwrap();
    until(&mut running, "the row to wait", |update| {
        user_row(update, "Just in time") == Some(Some(Delivery::Waiting))
    })
    .await;
    assert_eq!(
        stored_delivery(&space.fixture, "Just in time"),
        Some(Delivery::Waiting)
    );
    space.cue("step");
    until(&mut running, "the row to clear", |update| {
        user_row(update, "Just in time") == Some(None)
    })
    .await;
    assert_eq!(stored_delivery(&space.fixture, "Just in time"), None);
    running.pause().await.unwrap();
}

// A prompt sent while the agent is idle reaches it at once: its row is never marked.
#[tokio::test]
async fn a_prompt_sent_while_the_agent_is_idle_is_never_marked() {
    let space = OwnTurns::new();
    let mut running = space.start_waiting().await;
    running.handle().send_turn("drift".into()).await.unwrap();
    let mut marks = vec![];
    until(&mut running, "our turn to end", |update| {
        if let Some(delivery) = user_row(update, "drift") {
            marks.push(delivery);
        }
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    assert!(
        !marks.is_empty() && marks.iter().all(Option::is_none),
        "{marks:?}"
    );
    running.pause().await.unwrap();
}

// A crash while a prompt waits loses it (the resumed session never gets it, probed on the pinned CLI): its row says it
// wasn't delivered. So does a row a dead Devora left waiting, at the next launch.
#[tokio::test]
async fn a_prompt_whose_session_ends_before_the_agent_has_it_was_not_delivered() {
    use devora_agent::transcript::Delivery;
    let space = OwnTurns::new();
    let mut running = space.start_waiting().await;
    space.begin(&mut running).await;
    running
        .handle()
        .send_turn("Lost in a crash".into())
        .await
        .unwrap();
    until(&mut running, "the row to wait", |update| {
        user_row(update, "Lost in a crash") == Some(Some(Delivery::Waiting))
    })
    .await;
    space.cue("crash");
    until(
        &mut running,
        "the row to say it wasn't delivered",
        |update| user_row(update, "Lost in a crash") == Some(Some(Delivery::NotDelivered)),
    )
    .await;
    assert_eq!(
        stored_delivery(&space.fixture, "Lost in a crash"),
        Some(Delivery::NotDelivered)
    );
    running.pause().await.unwrap();

    // Devora dying leaves the row waiting: the next launch knows the message never reached the agent.
    let database = space
        .fixture
        .profile
        .join("agent-spaces/Delta/.agent-space.db");
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE events SET payload=json_set(payload,'$.content.User.delivery','Waiting') WHERE kind='user'",
            [],
        )
        .unwrap();
    let mut relaunched = space.start().await;
    let Some(SpaceEvent::Restored(restored)) = relaunched.next_update().await else {
        panic!("expected the restored tail")
    };
    assert!(restored.iter().any(|item| matches!(&item.content,
        TranscriptContent::User { text, delivery: Some(Delivery::NotDelivered), .. } if text == "Lost in a crash")));
    relaunched.pause().await.unwrap();
}

// A send while the CLI restarts after a crash isn't one that joined a turn: whether the worker refuses it or takes it,
// its row never waits.
#[tokio::test]
async fn a_send_during_a_crash_restart_leaves_no_waiting_row() {
    use devora_agent::transcript::Delivery;
    let space = OwnTurns::new();
    let mut running = space.start_waiting().await;
    space.begin(&mut running).await;
    space.cue("crash");
    until(&mut running, "the CLI to exit", |update| {
        matches!(update, SpaceEvent::Session(SessionEvent::Exited { .. }))
    })
    .await;
    let _ = running
        .handle()
        .send_turn("During the restart".into())
        .await;
    let mut marks = vec![];
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            if let Some(delivery) = user_row(&update, "During the restart") {
                marks.push(delivery);
            }
            if matches!(update, SpaceEvent::TurnEnded)
                || matches!(update, SpaceEvent::Session(SessionEvent::Ready { .. }))
                    && !marks.is_empty()
            {
                break;
            }
        }
    })
    .await
    .ok();
    assert!(!marks.contains(&Some(Delivery::Waiting)), "{marks:?}");
    assert_ne!(
        stored_delivery(&space.fixture, "During the restart"),
        Some(Delivery::Waiting)
    );
    running.pause().await.unwrap();
}

/// `context`, with the notifications' countdown shortened or lengthened to `ms`.
fn counting_down(mut context: LaunchContext, ms: u64) -> LaunchContext {
    context
        .environment
        .insert("DEVORA_TEST_MODE".into(), "1".into());
    context
        .environment
        .insert("DEVORA_TEST_NOTIFICATION_QUIET_MS".into(), ms.to_string());
    context
}

fn event(subject: &str, line: &str, pointer: Option<&str>) -> Notification {
    Notification::new(subject, line, pointer).unwrap()
}

/// Whether an entry of the fake's report is a batch of notifications: "user 3 notifications for you. …".
fn is_batch(entry: &str) -> bool {
    entry
        .strip_prefix("user ")
        .and_then(|prompt| prompt.split_once(' '))
        .is_some_and(|(count, rest)| {
            count.parse::<usize>().is_ok()
                && (rest.starts_with("notification for you.")
                    || rest.starts_with("notifications for you."))
        })
}

/// Where the first batch of notifications is in the fake's report.
fn batch_position(reported: &[String]) -> usize {
    reported
        .iter()
        .position(|entry| is_batch(entry))
        .unwrap_or_else(|| panic!("no batch in {reported:?}"))
}

/// The batches of notifications in the fake's report.
fn batches(reported: &[String]) -> Vec<&String> {
    reported.iter().filter(|entry| is_batch(entry)).collect()
}

impl OwnTurns {
    /// The report once the CLI has got `count` batches of notifications.
    async fn reported_batches(&self, count: usize) -> Vec<String> {
        tokio::time::timeout(EXPECTED, async {
            loop {
                let reported = self.reported();
                if batches(&reported).len() >= count {
                    return reported;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("fewer than {count} batches in {:?}", self.reported()))
    }

    fn queued(&self) -> Vec<Notification> {
        Space::open(&self.fixture.profile, "Delta")
            .unwrap()
            .queued_notifications()
            .unwrap()
    }
}

/// The stored rows of delivered batches: their text, state and detail.
fn batch_rows(fixture: &Fixture) -> Vec<(String, ItemState, serde_json::Value)> {
    Space::history_before(&fixture.profile, "Delta", None, 500)
        .unwrap()
        .into_iter()
        .filter_map(|item| match item.content {
            TranscriptContent::System {
                kind: SystemKind::Notifications,
                text,
                detail_json,
            } => Some((
                text,
                item.state,
                serde_json::from_str(&detail_json).unwrap(),
            )),
            _ => None,
        })
        .collect()
}

// The countdown is the watch script's: the first event starts it, and each further one starts it again, so what
// belongs together reaches the agent as one prompt, grouped by what it is about.
#[tokio::test]
async fn events_reach_an_idle_agent_as_one_batch_once_no_more_come() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 2000))
        .await;
    let handle = running.handle();
    handle
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    handle
        .notify(event("Task 12", "moved to Done", Some("vik show 12")))
        .await
        .unwrap();
    handle.notify(event("PR #7", "merged", None)).await.unwrap();
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    let reported = space.reported();
    let sent = batches(&reported);
    assert_eq!(sent.len(), 1, "{reported:?}");
    assert!(
        sent[0]
            .starts_with("user 3 notifications for you.\nThey are events collected from outside"),
        "{sent:?}"
    );
    assert!(
        sent[0].ends_with(
            "PR #7\n- CI passed\n- merged\n\nTask 12\n- moved to Done (full text: vik show 12)"
        ),
        "{sent:?}"
    );
    running.pause().await.unwrap();
    assert!(
        space.queued().is_empty(),
        "delivered events leave the queue"
    );
    let rows = batch_rows(&space.fixture);
    assert_eq!(rows.len(), 1);
    let (text, state, detail) = &rows[0];
    assert!(text.starts_with("Devora delivered 3 notifications to the agent:"));
    assert_eq!(*state, ItemState::Complete);
    assert_eq!(detail["events"].as_array().unwrap().len(), 3);
    assert_eq!(detail["events"][1]["subject"], "Task 12");
}

/// Reads the updates until a turn has started and a row of `kind` is shown, and fails unless the turn started first: a
/// chat that showed the row with no turn running would look idle to a sender, whose turn the actor then refuses.
async fn its_turn_runs_before_its_row_is_shown(running: &mut RunningSpace, kind: SystemKind) {
    let mut started = false;
    tokio::time::timeout(EXPECTED, async {
        loop {
            match running.next_update().await.expect("the space stopped") {
                SpaceEvent::TurnStarted => started = true,
                SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => {
                    if let TranscriptContent::System {
                        kind: shown, text, ..
                    } = &item.content
                    {
                        if *shown == kind {
                            assert!(started, "“{text}” was shown before its turn started");
                            return;
                        }
                    }
                }
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {kind:?} row within 10 s"));
}

#[tokio::test]
async fn a_batchs_turn_runs_before_its_row_is_shown() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    running
        .handle()
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    its_turn_runs_before_its_row_is_shown(&mut running, SystemKind::Notifications).await;
    running.pause().await.unwrap();
}

#[tokio::test]
async fn the_restart_notices_turn_runs_before_its_row_is_shown() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    fixture.create(fixture.form("Delta")).unwrap();
    // The first launch gives the agent a conversation, which a restart owes the notice for.
    launch_and_settle(&fixture, &context, &log, &fixture.run).await;
    let mut running = Space::open(&fixture.profile, "Delta")
        .unwrap()
        .start(&context, log, &AppRun::new())
        .await
        .unwrap();
    its_turn_runs_before_its_row_is_shown(&mut running, SystemKind::RestartNotice).await;
    running.pause().await.unwrap();
}

#[tokio::test]
async fn a_compaction_steps_turn_runs_before_its_row_is_shown() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    turn_end(&mut running, &mut BTreeMap::new()).await;
    running.handle().compact_now().await.unwrap();
    its_turn_runs_before_its_row_is_shown(&mut running, SystemKind::Compaction).await;
    running.pause().await.unwrap();
}

// An event never interrupts: it waits for the end of a turn the CLI started itself, and of one Devora sent.
#[tokio::test]
async fn a_batch_waits_for_a_turn_of_either_kind_to_end() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    space.begin(&mut running).await;
    running
        .handle()
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(batches(&space.reported()).is_empty());
    space.cue("end");
    let reported = space.reported_batches(1).await;
    assert!(
        position(&reported, "own_turn_ended") < batch_position(&reported),
        "{reported:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;

    running.handle().send_turn("stream".into()).await.unwrap();
    running
        .handle()
        .notify(event("PR #7", "merged", None))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(batches(&space.reported()).len(), 1);
    running.handle().interrupt().await.unwrap();
    let reported = space.reported_batches(2).await;
    let second = reported.iter().rposition(|entry| is_batch(entry)).unwrap();
    assert!(position(&reported, "interrupt") < second, "{reported:?}");
    running.pause().await.unwrap();
}

// A pause asked for during the countdown wins. What a paused or held agent is sent stays queued, and its next launch
// delivers all of it as one batch, with no countdown.
#[tokio::test]
async fn events_for_a_paused_or_held_agent_wait_and_arrive_as_one_batch_at_its_launch() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 300))
        .await;
    running
        .handle()
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    running.handle().pause_after_turn().await.unwrap();
    running.pause().await.unwrap();
    Space::open(&space.fixture.profile, "Delta")
        .unwrap()
        .notify(&event("PR #7", "merged", None))
        .unwrap();
    launch_held(
        &space.fixture,
        &counting_down(space.fixture.context(), 50),
        &space.log,
        &space.fixture.run,
    )
    .await;
    assert!(batches(&space.reported()).is_empty());
    assert_eq!(space.queued().len(), 2);

    let mut running = space
        .launch(counting_down(space.fixture.context(), 60_000))
        .await;
    let reported = space.reported_batches(1).await;
    assert!(
        batches(&reported)[0].starts_with("user 2 notifications for you."),
        "{reported:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    assert!(space.queued().is_empty());
}

// The restart notice stays the first turn a launch admits.
#[tokio::test]
async fn after_a_restart_the_notice_goes_first_and_then_what_was_queued() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    running.handle().send_turn("probe".into()).await.unwrap();
    until(&mut running, "the turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    Space::open(&space.fixture.profile, "Delta")
        .unwrap()
        .notify(&event("PR #7", "CI passed", None))
        .unwrap();

    let mut running = Space::open(&space.fixture.profile, "Delta")
        .unwrap()
        .start(
            &counting_down(space.fixture.context(), 60_000),
            space.log.clone(),
            &AppRun::new(),
        )
        .await
        .unwrap();
    let reported = space.reported_batches(1).await;
    assert!(
        position(&reported, "user Devora restarted your session") < batch_position(&reported),
        "{reported:?}"
    );
    running.pause().await.unwrap();
}

// At a turn's end a compaction that is due goes before the batch, which waits for all of its steps.
#[tokio::test]
async fn a_compaction_due_at_the_turns_end_goes_before_the_batch() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(compacting_after_any_turn(&space.fixture), 50))
        .await;
    space.begin(&mut running).await;
    running
        .handle()
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    space.cue("end");
    let reported = space.reported_batches(1).await;
    let batch = batch_position(&reported);
    assert!(
        position(&reported, SAVE_MEMORY) < position(&reported, "user /compact")
            && position(&reported, "user /compact") < batch,
        "{reported:?}"
    );
    running.pause().await.unwrap();
}

// The CLI dies on the batch and restarts in the same run. Whether it had taken the batch isn't known, and the agent's
// next launch may be days away, so its events go again at once, saying they may repeat.
#[tokio::test]
async fn a_batch_the_cli_died_on_goes_again_saying_it_may_repeat() {
    let space = OwnTurns::new();
    let mut context = counting_down(space.fixture.context(), 50);
    context.environment.insert(
        "DEVORA_FAKE_NOTICE_CRASH".into(),
        space
            .fixture
            .root
            .path()
            .join("crashed")
            .display()
            .to_string(),
    );
    let mut running = space.launch(context).await;
    running
        .handle()
        .notify(event("PR #7", "CI passed", None))
        .await
        .unwrap();
    let reported = space.reported_batches(2).await;
    let sent = batches(&reported);
    assert!(!sent[0].contains("may repeat"), "{sent:?}");
    assert!(
        sent[1].contains("may repeat notifications you already got"),
        "{sent:?}"
    );
    until(&mut running, "the second batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    assert!(space.queued().is_empty());
    assert!(batch_rows(&space.fixture)
        .last()
        .unwrap()
        .0
        .contains("(resent)"));
}

// Devora stops the agent (a quit, a forced pause) during the batch's turn, before any result. The next launch reads
// Claude's saved session, where a turn the CLI took keeps the ID it was sent with: there, the batch was delivered and
// isn't sent again; missing, its events go again, saying they may repeat.
#[tokio::test]
async fn a_batch_cut_short_is_sent_again_unless_claudes_session_saved_it() {
    for saved in [true, false] {
        let space = OwnTurns::new();
        let mut context = counting_down(space.fixture.context(), 50);
        context.environment.insert(
            "DEVORA_FAKE_BATCH_HANGS".into(),
            if saved { "saved" } else { "unsaved" }.into(),
        );
        let mut running = space.launch(context).await;
        running
            .handle()
            .notify(event("PR #7", "CI passed", None))
            .await
            .unwrap();
        space.reported_batches(1).await;
        let _ = running.pause().await;

        let mut running = space
            .launch(counting_down(space.fixture.context(), 50))
            .await;
        // The stop was forced, so this launch owes the restart notice first; `settle` waits for it and whatever
        // follows it.
        settle(&mut running).await;
        if saved {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let reported = space.reported();
            assert_eq!(batches(&reported).len(), 1, "{reported:?}");
        } else {
            let reported = space.reported_batches(2).await;
            assert!(
                batches(&reported)[1].contains("may repeat notifications you already got"),
                "{reported:?}"
            );
            until(&mut running, "the resent batch's turn to end", |update| {
                matches!(update, SpaceEvent::TurnEnded)
            })
            .await;
        }
        running.pause().await.unwrap();
        assert!(space.queued().is_empty(), "saved: {saved}");
    }
}

// A long backlog goes out in batches of a bounded size, one after the other.
#[tokio::test]
async fn a_backlog_over_the_limit_follows_in_the_next_batch() {
    let space = OwnTurns::new();
    {
        let mut stored = Space::open(&space.fixture.profile, "Delta").unwrap();
        for number in 0..101 {
            stored
                .notify(&event("PR #7", &format!("comment {number}"), None))
                .unwrap();
        }
    }
    let mut running = space
        .launch(counting_down(space.fixture.context(), 60_000))
        .await;
    let reported = space.reported_batches(2).await;
    let sent = batches(&reported);
    assert!(
        sent[0].starts_with("user 100 notifications for you."),
        "{sent:?}"
    );
    assert!(sent[0].ends_with("- comment 99"), "{sent:?}");
    assert!(
        sent[0].contains("1 more notification waits in the queue"),
        "{sent:?}"
    );
    assert!(sent[1].ends_with("PR #7\n- comment 100"), "{sent:?}");
    until(&mut running, "the second batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    assert!(space.queued().is_empty());
}

/// The fake CLI's whole report, in order.
fn report(fixture: &Fixture) -> Vec<serde_json::Value> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Has the agent (or, with `subagent`, one of its subagents) call one of Devora's tools, and returns what came of it:
/// the fake's `tool_answered` or `tool_refused` entry.
async fn call_tool(
    space: &OwnTurns,
    running: &mut RunningSpace,
    subagent: bool,
    tool: &str,
    arguments: serde_json::Value,
) -> serde_json::Value {
    let before = report(&space.fixture).len();
    let prompt = format!(
        "{}:{tool} {arguments}",
        if subagent {
            "devora-subagent-tool"
        } else {
            "devora-tool"
        }
    );
    running.handle().send_turn(prompt).await.unwrap();
    until(running, "the tool call's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    report(&space.fixture)[before..]
        .iter()
        .find(|entry| entry["kind"] == "tool_answered" || entry["kind"] == "tool_refused")
        .cloned()
        .expect("the tool call came to something")
}

/// What a tool said to the agent; it must not have refused.
async fn tool(
    space: &OwnTurns,
    running: &mut RunningSpace,
    name: &str,
    arguments: serde_json::Value,
) -> String {
    let answered = call_tool(space, running, false, name, arguments).await;
    assert_eq!(answered["is_error"], false, "{answered}");
    answered["text"].as_str().unwrap().to_owned()
}

// Devora serves an agent its tools from its own process. The CLI lists them to the agent's subagents too, so a
// subagent's call is refused where it is recognized: at the hook.
#[tokio::test]
async fn an_agent_is_served_devoras_tools_and_a_subagents_call_is_refused() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    assert_eq!(
        tool(&space, &mut running, "list", json!({})).await,
        "You have no subscriptions."
    );
    let entries = report(&space.fixture);
    let start = entries
        .iter()
        .find(|entry| entry["kind"] == "start")
        .unwrap();
    let args: Vec<&str> = start["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg.as_str())
        .collect();
    let declared = args.iter().position(|arg| *arg == "--mcp-config").unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(args[declared + 1]).unwrap(),
        json!({"mcpServers":{"devora":{"type":"sdk","name":"devora"}}})
    );
    let listed = entries
        .iter()
        .find(|entry| entry["kind"] == "tools_listed")
        .unwrap();
    assert_eq!(
        listed["tools"],
        json!([
            "submit_pr",
            "subscribe",
            "list",
            "unsubscribe",
            "message_user",
            "read_message",
            "watch_artifact",
            "unwatch_artifact",
            "reply_to_comment",
            "refresh_session"
        ])
    );

    let refused = call_tool(&space, &mut running, true, "list", json!({})).await;
    assert_eq!(refused["kind"], "tool_refused", "{refused}");
    assert_eq!(refused["decision"], "deny");
    assert!(refused["reason"]
        .as_str()
        .unwrap()
        .contains("Only the main agent"));
    let unknown = call_tool(&space, &mut running, false, "explode", json!({})).await;
    assert_eq!(unknown["is_error"], true, "{unknown}");
    running.pause().await.unwrap();
}

// What a subscribed command prints reaches the agent through its queue, as one batch about the subscription's
// subject; the agent sees how it runs, and ends it.
#[tokio::test]
async fn a_subscribed_commands_lines_reach_the_agent_as_notifications() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 300))
        .await;
    let subscribed = tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"PR #7","command":"echo CI passed; echo merged","every_seconds":3600}),
    )
    .await;
    assert!(
        subscribed.starts_with(
            "Subscribed (#1). Devora runs `echo CI passed; echo merged` in your space"
        ),
        "{subscribed}"
    );
    let reported = space.reported_batches(1).await;
    assert!(
        batches(&reported)[0].ends_with("PR #7\n- CI passed\n- merged"),
        "{reported:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    let listed = tool(&space, &mut running, "list", json!({})).await;
    assert!(
        listed.starts_with(
            "#1: command `echo CI passed; echo merged`, run again 3600 s after each run; about \"PR #7\"; last run ended "
        ),
        "{listed}"
    );
    assert_eq!(
        tool(&space, &mut running, "unsubscribe", json!({"id":1})).await,
        "Subscription #1 ended."
    );
    let again = call_tool(&space, &mut running, false, "unsubscribe", json!({"id":1})).await;
    assert_eq!(again["is_error"], true, "{again}");
    let wrong = call_tool(
        &space,
        &mut running,
        false,
        "subscribe",
        json!({"subject":"s"}),
    )
    .await;
    assert_eq!(wrong["is_error"], true, "{wrong}");
    assert!(wrong["text"].as_str().unwrap().contains("exactly one of"));
    running.pause().await.unwrap();
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

// A subscription is the agent's for good, and at work only while the agent runs: a pause stops its command, and
// the next launch runs it again.
#[tokio::test]
async fn a_subscription_outlives_a_pause_and_runs_only_while_its_agent_does() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    // As the watch script does: it reports, then blocks.
    let command = "echo $$ >> pids; echo tick; sleep 600";
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"Board","command":command}),
    )
    .await;
    let pids = space.fixture.profile.join("agent-spaces/Delta/pids");
    let runs = || {
        std::fs::read_to_string(&pids)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    space.reported_batches(1).await;
    assert_eq!(runs().len(), 1);
    assert!(alive(&runs()[0]), "the command blocks, as a watcher does");
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    tokio::time::timeout(EXPECTED, async {
        while alive(&runs()[0]) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the pause stops the command");
    assert_eq!(
        runs().len(),
        1,
        "and nothing runs it while the agent is paused"
    );

    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    space.reported_batches(2).await;
    assert_eq!(runs().len(), 2, "the launch runs it again");
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
}

// A timer's time is an absolute one: whether it comes due while the agent runs or while it is paused, the agent
// hears of it once, and the timer is over.
#[tokio::test]
async fn a_timer_that_came_due_during_a_pause_reaches_the_agent_at_its_next_launch() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    let subscribed = tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"Stand-up","in_seconds":2}),
    )
    .await;
    assert!(
        subscribed.contains("one notification about \"Stand-up\""),
        "{subscribed}"
    );
    running.pause().await.unwrap();
    tokio::time::sleep(Duration::from_millis(2100)).await;

    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    let reported = space.reported_batches(1).await;
    let sent = batches(&reported);
    assert_eq!(sent.len(), 1, "{reported:?}");
    assert!(
        sent[0].contains("Stand-up\n- The timer you set for "),
        "{sent:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    assert_eq!(
        tool(&space, &mut running, "list", json!({})).await,
        "You have no subscriptions."
    );
    running.pause().await.unwrap();
}

#[tokio::test]
async fn an_agent_holds_a_bounded_number_of_subscriptions() {
    let space = OwnTurns::new();
    let mut running = space.start().await;
    for number in 0..20 {
        tool(
            &space,
            &mut running,
            "subscribe",
            json!({"subject":format!("Timer {number}"),"in_seconds":86_400}),
        )
        .await;
    }
    let refused = call_tool(
        &space,
        &mut running,
        false,
        "subscribe",
        json!({"subject":"One too many","in_seconds":86_400}),
    )
    .await;
    assert_eq!(refused["is_error"], true, "{refused}");
    assert!(refused["text"]
        .as_str()
        .unwrap()
        .starts_with("You have 20 subscriptions, the most Devora keeps for one agent."));
    running.pause().await.unwrap();
}

/// A fake `gh` (`tests/support/fake_gh.py`) in `dir`, answering from `world`; its path.
fn fake_gh(dir: &Path, world: &serde_json::Value) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let program = dir.join("gh");
    devora_test_programs::write_python_program(
        &program,
        include_str!("support/fake_gh.py")
            .split_once('\n')
            .unwrap()
            .1,
    );
    set_github(dir, world);
    program
}

/// What the fake `gh` in `dir` answers from its next poll on: a poll under way keeps answering from what it began with.
fn set_github(dir: &Path, world: &serde_json::Value) {
    let next = dir.join("github.json.next");
    std::fs::write(&next, world.to_string()).unwrap();
    std::fs::rename(next, dir.join("github.json")).unwrap();
}

fn github_item(id: u64, author: &str, body: &str, made: &str) -> serde_json::Value {
    json!({"id": id, "user": {"login": author}, "body": body, "created_at": made, "updated_at": made,
        "submitted_at": made, "html_url": format!("https://github.com/o/r/pull/7#{id}")})
}

/// The launch for an agent whose `gh` is the fake one in `github`, polled every 100 ms.
fn polling_github(context: LaunchContext, github: &Path) -> LaunchContext {
    let mut context = counting_down(context, 50);
    context
        .environment
        .insert("DEVORA_TEST_GITHUB_POLL_MS".into(), "100".into());
    let path = format!("{}:{}", github.display(), context.environment["PATH"]);
    context.environment.insert("PATH".into(), path);
    context
}

/// The next batch's lines, without where to read each in full, once its turn has ended.
async fn next_batch(space: &OwnTurns, running: &mut RunningSpace, count: usize) -> String {
    let reported = space.reported_batches(count).await;
    until(running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    let batch = batches(&reported)[count - 1];
    batch
        .lines()
        .map(|line| line.split(" (full text: ").next().unwrap())
        .collect::<Vec<_>>()
        .join("\n")
}

// The agent hears what happens on a pull request with no script running, through its own `gh`, and not its own
// comments, which carry its marker, even on a login it shares with its user; the merge ends the subscription.
#[tokio::test]
async fn a_subscribed_pull_request_reports_reviews_pushes_ci_and_its_merge() {
    let space = OwnTurns::new();
    let github = space.fixture.root.path().join("github");
    let mut world = json!({
        "user": "agent",
        "pull": {"state": "open", "merged": false, "head": {"sha": "aaaaaaa1111"}},
        "comments": [github_item(1, "reviewer", "from before", "2026-12-01T08:00:00Z")],
        "checks": [{"id": 1, "name": "test", "status": "completed", "conclusion": "success",
            "started_at": "2026-12-01T08:00:00Z"}],
    });
    fake_gh(&github, &world);
    let mut running = space
        .launch(polling_github(space.fixture.context(), &github))
        .await;
    let subscribed = tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"PR #7","pull_request":"o/r#7"}),
    )
    .await;
    assert!(
        subscribed.starts_with("Subscribed (#1). Devora polls o/r#7 every 120 s while you run"),
        "{subscribed}"
    );
    // CI had passed already; the comment from before isn't news.
    assert!(
        next_batch(&space, &mut running, 1)
            .await
            .ends_with("PR #7\n- CI passed"),
        "{:?}",
        space.reported()
    );

    world["reviews"] = json!([github_item(
        2,
        "reviewer",
        "Ship it.",
        "2026-12-01T09:00:00Z"
    )]);
    world["reviews"][0]["state"] = json!("APPROVED");
    world["comments"].as_array_mut().unwrap().push(github_item(
        3,
        "agent",
        "my own\n\n<!-- devora-agent:Delta -->",
        "2026-12-01T09:01:00Z",
    ));
    // The user, on the login the agent shares with them.
    world["comments"].as_array_mut().unwrap().push(github_item(
        4,
        "agent",
        "and mine",
        "2026-12-01T09:02:00Z",
    ));
    world["pull"]["head"]["sha"] = json!("bbbbbbb2222");
    set_github(&github, &world);
    let batch = next_batch(&space, &mut running, 2).await;
    assert!(
        batch.ends_with(
            "PR #7\n- comment by agent: and mine\n- review (approved) by reviewer: Ship it.\n- pushed bbbbbbb\n- CI passed"
        ),
        "{batch}"
    );

    world["pull"]["state"] = json!("closed");
    world["pull"]["merged"] = json!(true);
    set_github(&github, &world);
    assert!(next_batch(&space, &mut running, 3)
        .await
        .ends_with("PR #7\n- merged"));
    assert_eq!(
        tool(&space, &mut running, "list", json!({})).await,
        "You have no subscriptions."
    );
    let asked = std::fs::read_to_string(github.join("asked.log")).unwrap();
    assert!(
        asked.contains(r#""path": "repos/o/r/pulls/7", "conditional": true"#),
        "an unchanged pull request is asked conditionally: {asked}"
    );
    running.pause().await.unwrap();
}

// A failed poll is said once and isn't "nothing happened": what came meanwhile is reported when GitHub answers again,
// and a relaunch repeats nothing already reported.
#[tokio::test]
async fn a_pull_requests_failed_polls_are_said_once_and_a_relaunch_repeats_nothing() {
    let space = OwnTurns::new();
    let github = space.fixture.root.path().join("github");
    let mut world = json!({
        "user": "agent",
        "pull": {"state": "open", "merged": false, "head": {"sha": "aaaaaaa1111"}},
        "checks": [{"id": 1, "name": "test", "status": "completed", "conclusion": "failure",
            "started_at": "2026-12-01T08:00:00Z"}],
    });
    fake_gh(&github, &world);
    let mut running = space
        .launch(polling_github(space.fixture.context(), &github))
        .await;
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"PR #7","pull_request":"o/r#7"}),
    )
    .await;
    assert!(next_batch(&space, &mut running, 1)
        .await
        .ends_with("PR #7\n- CI failed: test"));
    running.pause().await.unwrap();

    let mut running = space
        .launch(polling_github(space.fixture.context(), &github))
        .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(batches(&space.reported()).len(), 1, "nothing is repeated");

    world["fail"] = json!(502);
    set_github(&github, &world);
    let failed = next_batch(&space, &mut running, 2).await;
    assert!(
        failed.contains(
            "PR #7\n- Polling the pull request failed (GitHub answered 502 for repos/o/r/"
        ) && failed.ends_with(
            ": Server Error). Devora keeps polling it and tells you when it works again."
        ),
        "{failed}"
    );
    world["fail"] = json!(null);
    world["comments"] = json!([github_item(
        4,
        "reviewer",
        "Meanwhile.",
        "2026-12-01T09:00:00Z"
    )]);
    set_github(&github, &world);
    let back = next_batch(&space, &mut running, 3).await;
    assert!(
        back.contains(
            "- comment by reviewer: Meanwhile.\n- Polling the pull request works again, after "
        ),
        "{back}"
    );
    running.pause().await.unwrap();
}

// With a GitHub identity set (a token in a file of the user's alone), the polls run `gh` as the token and leave out
// what the agent posted through its `gh` (recorded, by ID) from the token's login, with no marker; the user, on another
// login, is heard. `submit_pr` runs `debi pr submit` in the worktree, subscribes the agent to what it opened, and asks
// whether the pull request carries what was learned on it.
#[tokio::test]
async fn a_pull_request_is_polled_as_the_agents_identity_and_submit_pr_subscribes_to_what_it_opens()
{
    let space = OwnTurns::new();
    let github = space.fixture.root.path().join("github");
    let token = space.fixture.root.path().join("token");
    std::fs::write(&token, "ghp_the_identity\n").unwrap();
    std::fs::set_permissions(&token, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    Space::open(&space.fixture.profile, "Delta")
        .unwrap()
        .set_github_identity(Some(
            &devora_agent_space::github_identity::GitHubIdentity::Token {
                secret: devora_agent_space::github_identity::Secret::File(
                    token.display().to_string(),
                ),
            },
        ))
        .unwrap();
    let mut world = json!({
        "user": "tal",
        "tokens": {"ghp_the_identity": "helper"},
        "pull": {"state": "open", "merged": false, "head": {"sha": "aaaaaaa1111"}},
        "checks": [{"id": 1, "name": "test", "status": "in_progress", "conclusion": null,
            "started_at": "2026-12-01T08:00:00Z"}],
    });
    fake_gh(&github, &world);
    let worktree = space.fixture.profile.join("agent-spaces/Delta/Devora");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join(".git"), "gitdir: elsewhere\n").unwrap();
    let debi = github.join("debi");
    devora_test_programs::write_program(
        &debi,
        &format!(
            "#!/bin/sh\necho \"$PWD $*\" > '{}'\necho '{{\"number\": 7, \"url\": \"https://github.com/o/r/pull/7\", \"title\": \"Add it\"}}'\n",
            github.join("debi.log").display()
        ),
    );
    let mut running = space
        .launch({
            // The user's own tokens, which an agent with an identity mustn't act as.
            let mut context = polling_github(space.fixture.context(), &github);
            context
                .environment
                .insert("GH_TOKEN".into(), "ghp_the_users".into());
            context
                .environment
                .insert("GITHUB_TOKEN".into(), "ghp_the_users_too".into());
            context
        })
        .await;

    let submitted = tool(
        &space,
        &mut running,
        "submit_pr",
        json!({"directory": "Devora", "message": "Add it", "draft": true}),
    )
    .await;
    assert!(
        submitted.starts_with("Opened https://github.com/o/r/pull/7 (\"Add it\"). Subscribed (#1). Devora polls o/r#7"),
        "{submitted}"
    );
    // What was learned on it can still ride it, and the question says that "nothing" is a complete answer.
    let (_, asked) = submitted.split_once("\n\n").expect(&submitted);
    assert!(
        asked.starts_with("Does this pull request carry the `CLAUDE.md` or code comment updates")
            && asked.contains("\"nothing\" is a complete answer"),
        "{submitted}"
    );
    assert_eq!(
        std::fs::read_to_string(github.join("debi.log")).unwrap(),
        format!(
            "{} pr submit --json -m Add it --draft\n",
            worktree.canonicalize().unwrap().display()
        )
    );
    // The first poll, which reports nothing new, has asked for the head's statuses, its last request.
    while !std::fs::read_to_string(github.join("asked.log"))
        .unwrap_or_default()
        .contains("/status\"")
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    running
        .handle()
        .posted(devora_agent_space::github::Posted {
            repo: "o/r".into(),
            id: Some(2),
            text: None,
            at: 0,
        })
        .await
        .unwrap();
    world["comments"] = json!([
        github_item(
            2,
            "helper",
            "Posted through its gh.",
            "2026-12-01T09:00:00Z"
        ),
        github_item(3, "tal", "From the user.", "2026-12-01T09:01:00Z"),
    ]);
    world["checks"][0]["status"] = json!("completed");
    world["checks"][0]["conclusion"] = json!("success");
    set_github(&github, &world);
    let batch = next_batch(&space, &mut running, 1).await;
    assert!(
        batch.ends_with("PR #7\n- comment by tal: From the user.\n- CI passed"),
        "{batch}"
    );
    let asked = std::fs::read_to_string(github.join("asked.log")).unwrap();
    assert!(
        asked
            .lines()
            .all(|line| line.contains(r#""token": "ghp_the_identity""#)),
        "every request is the identity's: {asked}"
    );
    running.pause().await.unwrap();
    let started = report(&space.fixture)
        .into_iter()
        .find(|entry| entry["kind"] == "start")
        .unwrap();
    assert!(
        started["environment"].get("GH_TOKEN").is_none()
            && started["environment"].get("GITHUB_TOKEN").is_none(),
        "the agent's CLI has none of the user's tokens"
    );
}

// A pull request `submit_pr` opens after its agent was paused isn't lost: it is subscribed to, and the agent is told
// by a notification, since its call's answer can't reach it.
#[tokio::test]
async fn a_pull_request_opened_after_the_agent_paused_is_subscribed_to_and_told() {
    let space = OwnTurns::new();
    let github = space.fixture.root.path().join("github");
    fake_gh(
        &github,
        &json!({"user": "agent", "pull": {"state": "open", "merged": false, "head": {"sha": "a1"}}}),
    );
    let worktree = space.fixture.profile.join("agent-spaces/Delta/Devora");
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(worktree.join(".git"), "gitdir: elsewhere\n").unwrap();
    let debi = github.join("debi");
    let release = github.join("release");
    devora_test_programs::write_program(
        &debi,
        &format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\necho '{{\"number\": 8, \"url\": \"https://github.com/o/r/pull/8\", \"title\": \"Late\"}}'\n",
            github.join("started").display(),
            release.display()
        ),
    );
    let mut running = space
        .launch(polling_github(space.fixture.context(), &github))
        .await;
    running
        .handle()
        .send_turn(format!(
            "devora-tool:submit_pr {}",
            json!({"directory": "Devora", "message": "Late"})
        ))
        .await
        .unwrap();
    // `debi` runs, held until released, while the agent pauses.
    while !github.join("started").exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    running.pause().await.unwrap();
    std::fs::write(&release, "").unwrap();
    let database = space
        .fixture
        .profile
        .join("agent-spaces/Delta/.agent-space.db");
    let stored = || {
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .query_row("SELECT count(*) FROM subscriptions", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    let started = std::time::Instant::now();
    while stored() == 0 {
        assert!(
            started.elapsed() < EXPECTED,
            "the opened pull request was lost"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let queued = Space::open(&space.fixture.profile, "Delta")
        .unwrap()
        .queued_notifications()
        .unwrap();
    assert!(
        queued
            .iter()
            .any(|event| event.line().contains("ended after you were paused")
                && event
                    .line()
                    .contains("Opened https://github.com/o/r/pull/8 (\"Late\")")
                && event.line().contains("Subscribed (#1)")),
        "{queued:?}"
    );
}

/// Waits until `alive` is false for `pid`, or fails saying what outlived its subscription.
async fn gone(pid: &str, what: &str) {
    tokio::time::timeout(EXPECTED, async {
        while alive(pid) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what} outlived its subscription"));
}

/// The pids a command or a fake `gh` wrote to `file`, a line each, once there is one.
async fn pids(file: &Path) -> Vec<String> {
    tokio::time::timeout(EXPECTED, async {
        loop {
            let pids: Vec<String> = std::fs::read_to_string(file)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect();
            if !pids.is_empty() {
                return pids;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("it ran")
}

// The user sees a running agent's subscriptions and removes one in the middle of a long run: the removal doesn't
// wait for the run, kills what it started, and nothing it printed after is queued; the agent is told, with the
// user's message, and the view's summary follows.
#[tokio::test]
async fn the_user_removes_a_running_agents_subscription_mid_run_and_the_agent_is_told() {
    let space = OwnTurns::new();
    // Nothing is sent while the test looks at the queue.
    let mut running = space
        .launch(counting_down(space.fixture.context(), 60_000))
        .await;
    let command = "echo $$ > pid; while true; do echo tick; sleep 0.05; done";
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"Nightly build","command":command,"every_seconds":3600}),
    )
    .await;
    let pid = pids(&space.fixture.profile.join("agent-spaces/Delta/pid")).await[0].clone();
    let inbox = running.handle().inbox().await.unwrap();
    assert_eq!(inbox.subscriptions.len(), 1);
    let seen = &inbox.subscriptions[0];
    assert_eq!(
        (
            seen.id,
            seen.kind,
            seen.subject.as_str(),
            seen.watches.as_str()
        ),
        (1, SubscriptionKind::Command, "Nightly build", command)
    );
    assert_eq!(
        (seen.every_seconds, seen.once, &seen.health),
        (Some(3600), false, &SubscriptionHealth::Ok)
    );

    // A removal held up by the subscription's task fails here rather than hanging the test.
    tokio::time::timeout(
        EXPECTED,
        running
            .handle()
            .remove_subscription(1, Some("it's broken\nfor now".into())),
    )
    .await
    .expect("the removal waits on the subscription's task")
    .unwrap();
    gone(&pid, "the command").await;
    let after = running.handle().inbox().await.unwrap();
    assert!(after.subscriptions.is_empty());
    let notice = after.queued.last().unwrap();
    assert_eq!(
        (notice.subject.as_str(), notice.line.as_str()),
        (
            "Nightly build",
            "The user removed your subscription #1 (Nightly build): it's broken for now"
        )
    );
    assert!(after.queued[..after.queued.len() - 1]
        .iter()
        .all(|queued| queued.line == "tick"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        running.handle().inbox().await.unwrap(),
        after,
        "nothing more is queued for it"
    );
    until(&mut running, "the summary without the subscription", |update| {
        matches!(update, SpaceEvent::Inbox(summary) if summary.subscriptions == 0 && summary.queued as usize == after.queued.len())
    })
    .await;
    assert_eq!(
        running.handle().remove_subscription(1, None).await,
        Err("There is no subscription #1 any more.".into())
    );
    running.pause().await.unwrap();
}

// A pull request's poll waiting on `gh` doesn't hold a removal up either: `gh` is killed with it.
#[tokio::test]
async fn removing_a_pull_request_subscription_mid_poll_kills_its_gh() {
    let space = OwnTurns::new();
    let github = space.fixture.root.path().join("github");
    std::fs::create_dir_all(&github).unwrap();
    let program = github.join("gh");
    devora_test_programs::write_program(
        &program,
        &format!(
            "#!/bin/sh\necho $$ >> {}\nexec sleep 600\n",
            github.join("pids").display()
        ),
    );
    let mut running = space
        .launch(polling_github(space.fixture.context(), &github))
        .await;
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"PR #7","pull_request":"o/r#7"}),
    )
    .await;
    let pid = pids(&github.join("pids")).await[0].clone();
    tokio::time::timeout(EXPECTED, running.handle().remove_subscription(1, None))
        .await
        .expect("the removal waits on gh")
        .unwrap();
    gone(&pid, "gh").await;
    let inbox = running.handle().inbox().await.unwrap();
    assert!(inbox.subscriptions.is_empty());
    assert_eq!(
        inbox
            .queued
            .iter()
            .map(|queued| queued.line.as_str())
            .collect::<Vec<_>>(),
        ["The user removed your subscription #1 (PR #7)."]
    );
    running.pause().await.unwrap();
}

// A paused agent's subscriptions are read and removed through its space; it hears of the removal at its next launch.
#[tokio::test]
async fn the_user_sees_and_removes_a_paused_agents_subscription() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"Stand-up","in_seconds":3600}),
    )
    .await;
    running.pause().await.unwrap();
    {
        let mut paused = Space::open(&space.fixture.profile, "Delta").unwrap();
        let inbox = paused.inbox().unwrap();
        assert_eq!(inbox.subscriptions.len(), 1);
        assert_eq!(inbox.subscriptions[0].kind, SubscriptionKind::Timer);
        assert!(inbox.subscriptions[0].due_at.is_some());
        assert_eq!(inbox.summary().subscriptions, 1);
        paused.remove_subscription(1, Some("not needed")).unwrap();
        assert_eq!(paused.inbox().unwrap().summary().queued, 1);
        assert_eq!(
            paused.remove_subscription(1, None),
            Err("There is no subscription #1 any more.".into())
        );
    }
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    let reported = space.reported_batches(1).await;
    assert!(
        batches(&reported)[0]
            .contains("The user removed your subscription #1 (Stand-up): not needed"),
        "{reported:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
}

// The user drops a running agent's queued notification: it leaves the queue unbeknown to the agent, the log keeps a
// line of it, the summary follows, and the agent's next batch carries only the rest.
#[tokio::test]
async fn the_user_drops_a_running_agents_queued_notification_and_the_agent_never_gets_it() {
    let space = OwnTurns::new();
    // Nothing is sent while the test looks at the queue.
    let mut running = space
        .launch(counting_down(space.fixture.context(), 60_000))
        .await;
    for line in ["CI failed", "CI passed"] {
        running
            .handle()
            .notify(event("PR #7", line, None))
            .await
            .unwrap();
    }
    // `until` reads on from here, so the summary of the first notification, which also says 1, is behind it.
    until(
        &mut running,
        "the summary with both",
        |update| matches!(update, SpaceEvent::Inbox(summary) if summary.queued == 2),
    )
    .await;
    let stale = running.handle().inbox().await.unwrap().queued[0].id;
    running.handle().drop_queued(stale).await.unwrap();
    let lines = |inbox: devora_agent_space::inbox::Inbox| {
        inbox
            .queued
            .into_iter()
            .map(|queued| queued.line)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        lines(running.handle().inbox().await.unwrap()),
        ["CI passed"]
    );
    until(
        &mut running,
        "the summary without it",
        |update| matches!(update, SpaceEvent::Inbox(summary) if summary.queued == 1),
    )
    .await;
    assert_eq!(
        running.handle().drop_queued(stale).await,
        Err(
            "This notification isn't queued any more: it went to the agent, or was dropped.".into()
        )
    );
    let log = std::fs::read_to_string(space.fixture.root.path().join("log")).unwrap();
    assert!(
        log.contains("Delta: the user dropped a queued notification (PR #7)"),
        "{log}"
    );
    running.pause().await.unwrap();

    // What was queued goes out at the next launch.
    let mut running = space
        .launch(counting_down(space.fixture.context(), 60_000))
        .await;
    let reported = space.reported_batches(1).await;
    let batch = batches(&reported)[0];
    assert!(
        batch.contains("CI passed") && !batch.contains("CI failed"),
        "{reported:?}"
    );
    until(&mut running, "the batch's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
}

// The countdown of a notification the user dropped ends on an empty queue, and sends no batch.
#[tokio::test]
async fn a_countdown_whose_only_notification_was_dropped_sends_no_batch() {
    let space = OwnTurns::new();
    let mut running = space
        .launch(counting_down(space.fixture.context(), 50))
        .await;
    // The agent's own turn holds the batch back until the drop is done.
    space.begin(&mut running).await;
    running
        .handle()
        .notify(event("PR #7", "CI failed", None))
        .await
        .unwrap();
    let stale = running.handle().inbox().await.unwrap().queued[0].id;
    running.handle().drop_queued(stale).await.unwrap();
    space.cue("end");
    until(&mut running, "the agent's own turn to end", |update| {
        matches!(update, SpaceEvent::AgentTurnEnded)
    })
    .await;
    // Ten times the countdown: an empty batch, if one were sent, would be reported before the probe's turn. Under
    // heavy load the countdown may end later, which can only let the test pass without proving it, never fail it.
    tokio::time::sleep(Duration::from_millis(500)).await;
    running.handle().send_turn("probe".into()).await.unwrap();
    until(&mut running, "the probe's turn to end", |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    assert!(
        batches(&space.reported()).is_empty(),
        "{:?}",
        space.reported()
    );
    running.pause().await.unwrap();
}

// A paused agent's queued notification is dropped through its space.
#[tokio::test]
async fn the_user_drops_a_paused_agents_queued_notification() {
    let space = OwnTurns::new();
    let mut paused = Space::open(&space.fixture.profile, "Delta").unwrap();
    for line in ["due", "still due"] {
        paused.notify(&event("Stand-up", line, None)).unwrap();
    }
    let stale = paused.inbox().unwrap().queued[0].id;
    paused.drop_queued(stale, &space.log).unwrap();
    assert!(paused.drop_queued(stale, &space.log).is_err());
    let inbox = paused.inbox().unwrap();
    assert_eq!(inbox.summary().queued, 1);
    assert_eq!(inbox.queued[0].line, "still due");
}

// A subscription failing while online asks for the user once it has failed long enough, without waiting for its next
// run (an hour away here): the actor publishes the summary at the crossing.
#[tokio::test]
async fn a_failing_subscription_needs_attention_at_the_crossing_without_another_run() {
    let space = OwnTurns::new();
    let mut context = counting_down(space.fixture.context(), 60_000);
    // The time the actor has to handle the failed run before the crossing, so the test sees it Failing first: a loaded
    // runner has taken longer than 400 ms. Don't shorten it to save time.
    context
        .environment
        .insert("DEVORA_TEST_WARN_AFTER_MS".into(), "3000".into());
    let mut running = space.launch(context).await;
    tool(
        &space,
        &mut running,
        "subscribe",
        json!({"subject":"Nightly build","command":"echo no >&2; exit 1","every_seconds":3600}),
    )
    .await;
    // Read from the inbox itself, not a summary, which is counts only: the failed run's queued event and its state
    // reach the actor apart, and a summary changes with the first.
    let failing = tokio::time::timeout(EXPECTED, async {
        loop {
            let inbox = running.handle().inbox().await.unwrap();
            if inbox.subscriptions[0].health != SubscriptionHealth::Ok {
                return inbox;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the run's failure within 10 s");
    assert_eq!(failing.subscriptions[0].health, SubscriptionHealth::Failing);
    assert_eq!(
        failing.subscriptions[0].last_failure.as_deref(),
        Some("exit code 1: no")
    );
    until(
        &mut running,
        "the summary asking for the user",
        |update| matches!(update, SpaceEvent::Inbox(summary) if summary.attention == 1),
    )
    .await;
    let warning = running.handle().inbox().await.unwrap();
    assert_eq!(warning.subscriptions[0].health, SubscriptionHealth::Warning);
    assert_eq!(
        warning.subscriptions[0].failed_runs, 1,
        "no other run made it so"
    );
    running.pause().await.unwrap();
}

/// The user inbox, as a test sees what agents post to it: each message gets the thread 42.
#[derive(Default)]
struct PostedToUser(std::sync::Mutex<Vec<devora_agent_space::user_messages::Outgoing>>);

impl devora_agent_space::user_messages::UserMessages for PostedToUser {
    fn post(
        &self,
        _: &devora_agent_space::user_messages::Agent,
        message: devora_agent_space::user_messages::Outgoing,
    ) -> Result<i64, String> {
        self.0.lock().unwrap().push(message);
        Ok(42)
    }

    fn read(
        &self,
        _: &devora_agent_space::user_messages::Agent,
        _: i64,
    ) -> Result<Vec<devora_agent_space::user_messages::Read>, String> {
        Ok(vec![])
    }

    fn post_from_devora(&self, _: &std::path::Path, _: &str, _: &str) -> Result<i64, String> {
        Ok(42)
    }
}

/// Compacts through the fake CLI (its `/compact` ends with a `compact_boundary`), and returns the budget the boundary
/// counted, once the turn has ended.
async fn boundary(running: &mut RunningSpace) -> devora_agent_space::memory_core::Budget {
    running.handle().send_turn("/compact".into()).await.unwrap();
    let mut counted = None;
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            match update {
                SpaceEvent::MemoryBudget(budget) => counted = Some(budget),
                SpaceEvent::TurnEnded => {
                    return counted.expect("the boundary counted before the turn ended")
                }
                SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                _ => {}
            }
        }
        panic!("the space's events ended before the boundary");
    })
    .await
    .expect("boundary deadline")
}

// The memory core's budget, as the actor counts it at each compaction boundary: by the core's size as it is then
// (after the sweep); the second boundary in a row over budget tells the user once, by the core's full path; a boundary
// within budget starts the count again; the count outlives a relaunch. The space's name has a space and a quote in it,
// which reach the file and the message as they are.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_memory_core_is_counted_at_compaction_boundaries_and_the_user_told_once_at_the_second_over_budget(
) {
    use devora_agent_space::memory_core::Budget;
    let fixture = Fixture::new();
    let name = "Delta's notes";
    let space = fixture.create(fixture.form(name)).unwrap();
    let core = space.path().join("memory/README.md");
    std::fs::create_dir_all(core.parent().unwrap()).unwrap();
    std::fs::write(&core, "o".repeat(5000)).unwrap();
    let posted = Arc::new(PostedToUser::default());
    let mut context = fixture.context();
    context.user_messages = posted.clone();
    let log = Arc::new(Log::open(&fixture.root.path().join("core.log")).unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();

    assert_eq!(
        boundary(&mut running).await,
        Budget {
            over: 1,
            thread: None
        }
    );
    assert!(posted.0.lock().unwrap().is_empty());
    assert_eq!(
        boundary(&mut running).await,
        Budget {
            over: 2,
            thread: Some(42)
        }
    );
    let told = posted.0.lock().unwrap().clone();
    assert_eq!(told.len(), 1);
    assert_eq!(
        told[0].subject,
        "Delta's notes's memory core is over its 4 KB budget"
    );
    assert!(told[0].body.starts_with(&format!(
        "Delta's notes's memory core ({}) is 5000 bytes",
        core.display()
    )));
    assert_eq!(
        boundary(&mut running).await,
        Budget {
            over: 3,
            thread: Some(42)
        }
    );
    assert_eq!(posted.0.lock().unwrap().len(), 1, "told once");

    // Pruned in the sweep: the boundary finds it within budget, and the count starts again.
    std::fs::write(&core, "- one rule\n").unwrap();
    assert_eq!(boundary(&mut running).await, Budget::default());
    std::fs::write(&core, "o".repeat(5000)).unwrap();
    assert_eq!(
        boundary(&mut running).await,
        Budget {
            over: 1,
            thread: None
        }
    );
    running.pause().await.unwrap();

    let reopened = Space::open(&fixture.profile, name).unwrap();
    assert_eq!(
        reopened.memory_budget().unwrap(),
        Budget {
            over: 1,
            thread: None
        }
    );
    assert_eq!(posted.0.lock().unwrap().len(), 1);
}

// The memory core's hook is added only to a launch the app can answer it for: one with the app's IPC port and the
// agent's key (the registry sets both when the app's IPC server runs); without them every session start would fail it.
#[test]
fn the_memory_core_hook_is_added_only_to_a_launch_with_the_apps_port_and_the_agents_key() {
    let fixture = Fixture::new();
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let hooks = |context: &LaunchContext| {
        space.session_options(context).unwrap().settings["hooks"]["SessionStart"].clone()
    };
    let mut context = fixture.context();
    assert_eq!(hooks(&context), serde_json::Value::Null);
    context
        .environment
        .insert(devora_agent_space::AGENT_KEY.into(), "key".into());
    context
        .environment
        .insert("DEVORA_IPC_PORT".into(), "4242".into());
    assert_eq!(
        hooks(&context),
        json!([{"hooks": [{"type": "command", "command": "debi agent memory-core"}]}])
    );
}

#[test]
fn without_knowledge_bases_the_built_in_template_renders_as_it_did_before_them() {
    let fixture = Fixture::new();
    let form = fixture.form("Echo");
    let now = devora_agent_space::preview(&fixture.profile, &fixture.global, &form).unwrap();
    let before: String = devora_agent_space::template::DEFAULT
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("{{knowledge."))
        .collect();
    std::fs::write(fixture.profile.join("before.md"), before).unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"template-file":"before.md"}}).to_string(),
    )
    .unwrap();
    let then = devora_agent_space::preview(&fixture.profile, &fixture.global, &form).unwrap();
    assert_eq!(now, then);
}

#[test]
fn the_instructions_list_each_folder_base_and_each_repo_base_the_agent_has_a_worktree_of() {
    use devora_agent_space::bases::{Base, Location};
    let fixture = Fixture::new();
    let notes = fixture.repo("notes");
    fixture.repo("api");
    let handbook = fixture.root.path().join("handbook");
    std::fs::create_dir(&handbook).unwrap();
    let handbook = std::fs::canonicalize(handbook).unwrap();
    for (location, purpose, contribute) in [
        (Location::Repo("notes".into()), "Shared rules", "Open a PR."),
        (
            Location::Folder(handbook.clone()),
            "The handbook.",
            "Read only",
        ),
        (Location::Folder("/no/such/folder".into()), "Gone", "Gone"),
        (Location::Repo("gone".into()), "Gone", "Gone"),
    ] {
        let base = Base {
            location,
            purpose: purpose.into(),
            contribute: contribute.into(),
        };
        devora_agent_space::bases::write(&fixture.profile, None, Some(&base)).unwrap();
    }
    let preview = |repos: Vec<String>| {
        let form = CreationForm {
            repos,
            ..fixture.form("Echo")
        };
        devora_agent_space::preview(&fixture.profile, &fixture.global, &form).unwrap()
    };

    let with_notes = preview(vec![notes.to_string_lossy().into_owned()]);
    assert!(
        with_notes.contains(&format!(
            "## Knowledge bases\n\nWe keep what every agent should know in these KBs:\n\
             - `./notes`, a repo.\n\t- Purpose: Shared rules.\n\t- To contribute: Open a PR.\n\
             - `{}`, a folder.\n\t- Purpose: The handbook.\n\t- To contribute: Read only.\n\n## Our relationship",
            handbook.display()
        )),
        "{with_notes}"
    );
    assert!(with_notes.contains(
        "in your current or next PR.\n- A lesson worth sharing goes in one of the KBs (below).\n"
    ));
    assert!(
        !with_notes.contains("Gone"),
        "a base that doesn't resolve isn't listed"
    );

    let without_notes = preview(vec![]);
    assert!(
        without_notes.contains(&format!(
            "## Knowledge base\n\nWe keep what every agent should know in this KB:\n- `{}`, a folder.",
            handbook.display()
        )),
        "a repo base without its worktree isn't listed: {without_notes}"
    );
    assert!(without_notes.contains("goes in the KB (below)."));
}

/// A profile whose template shows the role and three inputs, with `config` as its agent section.
fn with_template(fixture: &Fixture, agent: serde_json::Value) {
    std::fs::write(
        fixture.profile.join("instructions.md"),
        "{{agent.role}}|{{value}}|{{other}}|{{intro}}",
    )
    .unwrap();
    let mut agent = agent;
    agent["template-file"] = json!("instructions.md");
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command": "true", "agent": agent}).to_string(),
    )
    .unwrap();
}

fn with_sections_template(fixture: &Fixture) {
    std::fs::write(
        fixture.profile.join("instructions.md"),
        "{{intro}}|{{custom.sections}}",
    )
    .unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command": "true", "agent": {
            "template-file": "instructions.md",
            "intro": "The profile's intro.",
            "custom-sections": "The profile's sections.",
        }})
        .to_string(),
    )
    .unwrap();
}

fn link(scope: SectionScope, name: &str) -> SectionLink {
    SectionLink {
        scope,
        name: name.into(),
    }
}

// An intro written for an agent alone takes its values too, whether or not the agent links a section.
#[test]
fn an_agents_own_intro_takes_its_values_beside_a_linked_section() {
    let fixture = Fixture::new();
    with_sections_template(&fixture);
    let profile = inventory::folder(&fixture.profile);
    inventory::save(&profile, "Quoted", "## Quoted\n\nRead it whole.\n").unwrap();
    for links in [false, true] {
        let mut form = fixture.form(if links { "Delta" } else { "Echo" });
        form.inputs = BTreeMap::from([("intro".into(), "You work with {{agent.name}}.".into())]);
        form.sections = Sections {
            list: if links {
                vec![link(SectionScope::Profile, "Quoted")]
            } else {
                vec![]
            },
            ..Sections::new()
        };
        let name = form.name.clone();
        let instructions = fixture.create(form).unwrap().instructions().to_owned();
        assert!(
            instructions.starts_with(&format!("You work with {name}.")),
            "{instructions}"
        );
        assert!(
            !instructions.contains("{{agent.name}}"),
            "the intro.s placeholder is filled: {instructions}"
        );
    }
}

// The intro and a section take the agent's values, under the rule for text a user wrote: a well-formed name Devora
// doesn't know is an error naming it, and braces that aren't a placeholder are copied as written.
#[test]
fn an_intros_and_a_sections_placeholders_take_the_agents_values() {
    let fixture = Fixture::new();
    let log = Log::open(&fixture.root.path().join("log")).unwrap();
    with_sections_template(&fixture);
    let global = inventory::global_folder(&fixture.global);
    let profile = inventory::folder(&fixture.profile);
    inventory::save(
        &global,
        "Intro",
        "You work with {{agent.name}} in {{space.path}}.\n{{knowledge.lesson}}\n",
    )
    .unwrap();
    inventory::save(
        &profile,
        "Quoted",
        "## Quoted\n\n- ${{ secrets.TOKEN }}\n- {{ agent.nmae }}\n- {{agent.name}} again\n",
    )
    .unwrap();

    let mut form = fixture.form("Delta");
    form.sections = Sections {
        intro: Some(link(SectionScope::Global, "Intro")),
        list: vec![link(SectionScope::Profile, "Quoted")],
        ..Sections::new()
    };
    let mut space = fixture.create(form).unwrap();
    let instructions = space.instructions().to_owned();
    assert!(
        instructions.starts_with("You work with Delta in "),
        "{instructions}"
    );
    assert!(
        instructions.contains(
            "profile/agent-spaces/Delta.
|"
        ),
        "{instructions}"
    );
    assert!(
        instructions.contains("- ${{ secrets.TOKEN }}\n- {{ agent.nmae }}\n- Delta again"),
        "{instructions}"
    );

    // A name Devora doesn't know is an error naming it: an edit that puts one in an entry leaves the agent on the
    // instructions it has.
    inventory::save(&profile, "Quoted", "## Quoted\n\n{{agent.nmae}}\n").unwrap();
    assert_eq!(
        space.current_instructions(&fixture.global, &log),
        Err("In the section \"Quoted\": missing template value: agent.nmae".into())
    );
    inventory::save(&profile, "Quoted", "## Quoted\n\nRead it whole.\n").unwrap();
    inventory::save(&global, "Intro", "{{agent.nmae}}\n").unwrap();
    assert_eq!(
        space.current_instructions(&fixture.global, &log),
        Err("In the intro: missing template value: agent.nmae".into())
    );
    assert_eq!(space.instructions(), instructions, "it keeps what it has");
}

#[test]
fn an_agent_renders_its_linked_entries_in_order_and_never_the_profiles_intro_or_sections() {
    let fixture = Fixture::new();
    let log = Log::open(&fixture.root.path().join("log")).unwrap();
    with_sections_template(&fixture);
    let global = inventory::global_folder(&fixture.global);
    let profile = inventory::folder(&fixture.profile);
    inventory::save(&global, "Maintainer", "I maintain the core.\n").unwrap();
    inventory::save(
        &profile,
        "Guidelines",
        "## Guidelines\n\nOne item at a time.\n",
    )
    .unwrap();
    inventory::save(&global, "Review", "## Review\n\nRead it whole.\n").unwrap();

    let mut form = fixture.form("Delta");
    form.sections = Sections {
        intro: Some(link(SectionScope::Global, "maintainer")),
        list: vec![
            link(SectionScope::Profile, "Guidelines"),
            link(SectionScope::Global, "Review"),
        ],
        ..Sections::new()
    };
    let mut space = fixture.create(form).unwrap();
    assert_eq!(
        space.instructions(),
        "I maintain the core.\n|## Guidelines\n\nOne item at a time.\n\n## Review\n\nRead it whole.\n"
    );

    inventory::save(
        &profile,
        "Guidelines",
        "## Guidelines\n\nTwo items at a time.\n",
    )
    .unwrap();
    assert!(
        space
            .current_instructions(&fixture.global, &log)
            .unwrap()
            .1
            .contains("Two items at a time."),
        "an edit to an entry reaches the agent"
    );
    assert!(space.section_problems().is_empty());

    // Without an intro entry, the agent has its own intro, or none: never the profile's.
    let mut own = fixture.form("Echo");
    own.inputs = BTreeMap::from([("intro".into(), "The profile's intro.".into())]);
    own.sections = Sections::new();
    assert_eq!(
        fixture.create(own).unwrap().instructions(),
        "The profile's intro.|\n",
        "an own intro equal to the profile's is kept"
    );
    let mut none = fixture.form("Foxtrot");
    none.sections = Sections::new();
    assert_eq!(fixture.create(none).unwrap().instructions(), "|\n");
}

#[test]
fn an_entry_that_cant_be_read_renders_as_its_last_text_and_says_so() {
    let fixture = Fixture::new();
    let log = Log::open(&fixture.root.path().join("log")).unwrap();
    with_sections_template(&fixture);
    let profile = inventory::folder(&fixture.profile);
    let kept = fixture.root.path().join("checklist.md");
    std::fs::write(&kept, "## Checklist\n\nTag it.\n").unwrap();
    inventory::link(&profile, "Checklist", &kept).unwrap();

    let mut form = fixture.form("Delta");
    form.sections = Sections {
        list: vec![
            link(SectionScope::Profile, "Checklist"),
            link(SectionScope::Profile, "Never written"),
        ],
        ..Sections::new()
    };
    let mut space = fixture.create(form).unwrap();
    let before = space.instructions().to_owned();
    assert_eq!(before, "|## Checklist\n\nTag it.\n");

    std::fs::remove_file(&kept).unwrap();
    let (_, after) = space.current_instructions(&fixture.global, &log).unwrap();
    assert_eq!(
        after, before,
        "a missing file leaves the instructions as they were"
    );
    let problems: Vec<_> = space
        .section_problems()
        .iter()
        .map(|problem| {
            (
                problem.link.name.as_str(),
                problem.why.clone(),
                problem.kept_from.is_some(),
            )
        })
        .collect();
    assert_eq!(
        problems,
        [
            ("Checklist", format!("{} is missing.", kept.display()), true),
            (
                "Never written",
                "There's no section named \"Never written\".".to_string(),
                false
            ),
        ]
    );

    inventory::remove(&profile, "Checklist").unwrap();
    assert_eq!(
        space.current_instructions(&fixture.global, &log).unwrap().1,
        before,
        "so does a deleted entry"
    );
}

#[test]
fn an_agent_follows_its_profile_except_for_the_values_it_was_created_with_its_own() {
    let fixture = Fixture::new();
    let log = Log::open(&fixture.root.path().join("log")).unwrap();
    with_template(
        &fixture,
        json!({"role": "profile role", "inputs": {"value": "profile", "other": "profile other"}}),
    );
    // As the creation form sends them: every value it showed, one changed and one cleared.
    let mut form = fixture.form("Delta");
    form.inputs = BTreeMap::from([
        ("agent.role".into(), "profile role".into()),
        ("value".into(), "mine".into()),
        ("other".into(), String::new()),
    ]);
    let mut space = fixture.create(form).unwrap();
    assert_eq!(space.instructions(), "profile role|mine||\n");

    with_template(
        &fixture,
        json!({"role": "new role", "intro": "New intro.", "inputs": {"value": "changed", "other": "changed other"}}),
    );
    assert_eq!(
        space.current_instructions(&fixture.global, &log).unwrap(),
        ("new role".into(), "new role|mine||New intro.\n".into()),
        "the typed and the cleared values stay; the shown ones follow the profile"
    );
}

#[test]
fn a_form_from_before_keeps_as_its_own_only_what_differs_from_its_profile_now() {
    let fixture = Fixture::new();
    let log_path = fixture.root.path().join("log");
    let log = Log::open(&log_path).unwrap();
    with_template(
        &fixture,
        json!({"role": "profile role", "inputs": {"value": "profile", "other": "edited since"}}),
    );
    let mut form = fixture.form("Delta");
    form.inputs = BTreeMap::from([
        ("agent.role".into(), "profile role".into()),
        ("value".into(), "profile".into()),
        ("other".into(), "as created".into()),
        ("role.details".into(), "Reviews PRs.".into()),
        ("user.details".into(), "The user.".into()),
        ("extra.details".into(), "Dropped.".into()),
    ]);
    let (database, _) = legacy_space_with(&fixture, &form);
    let mut space = Space::open(&fixture.profile, "Delta").unwrap();
    // `other` was edited in the profile after the agent was created, which the form from before can't tell from a
    // value the user typed: it stays the agent's own. This is the migration's known cost, not a choice.
    assert_eq!(
        space.current_instructions(&fixture.global, &log).unwrap().1,
        "profile role|profile|as created|Reviews PRs.\n\nThe user.\n",
        "the first template's details compose the intro"
    );
    let original: String = rusqlite::Connection::open(&database)
        .unwrap()
        .query_row("SELECT original_form FROM space", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<CreationForm>(&original)
            .unwrap()
            .inputs,
        form.inputs,
        "the form from before is kept, since the migration guesses"
    );
    let logged = std::fs::read_to_string(&log_path).unwrap();
    assert!(
        logged.contains(
            "Delta: its creation form now keeps only its own values; kept as its own: intro, other"
        ),
        "{logged}"
    );

    with_template(
        &fixture,
        json!({"role": "later role", "inputs": {"value": "later", "other": "later"}}),
    );
    drop(space);
    let mut space = Space::open(&fixture.profile, "Delta").unwrap();
    assert_eq!(
        space.current_instructions(&fixture.global, &log).unwrap().1,
        "later role|later|as created|Reviews PRs.\n\nThe user.\n",
        "the values that matched the profile follow it from then on"
    );
    assert_eq!(
        std::fs::read_to_string(&log_path)
            .unwrap()
            .matches("kept as its own")
            .count(),
        1,
        "a form is migrated once"
    );
}

#[test]
fn an_edited_knowledge_base_reaches_the_agents_that_list_it() {
    use devora_agent_space::bases::{Base, Location};
    let fixture = Fixture::new();
    let log = Log::open(&fixture.root.path().join("log")).unwrap();
    let handbook = fixture.root.path().join("handbook");
    std::fs::create_dir(&handbook).unwrap();
    let handbook = std::fs::canonicalize(handbook).unwrap();
    let base = |purpose: &str| Base {
        location: Location::Folder(handbook.clone()),
        purpose: purpose.into(),
        contribute: "Read only.".into(),
    };
    devora_agent_space::bases::write(&fixture.profile, None, Some(&base("The handbook."))).unwrap();
    let mut space = fixture.create(fixture.form("Echo")).unwrap();
    assert!(space.instructions().contains("Purpose: The handbook."));

    devora_agent_space::bases::write(
        &fixture.profile,
        Some(&Location::Folder(handbook.clone())),
        Some(&base("The team's handbook.")),
    )
    .unwrap();
    let (_, now) = space.current_instructions(&fixture.global, &log).unwrap();
    assert!(now.contains("Purpose: The team's handbook."), "{now}");
}

/// The text a launch of the fake CLI was given with `--append-system-prompt`, for each launch so far.
fn launched_prompts(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "start")
        .filter_map(|entry| {
            let args: Vec<String> = serde_json::from_value(entry["args"].clone()).unwrap();
            let at = args
                .iter()
                .position(|arg| arg == "--append-system-prompt")?;
            Some(args[at + 1].clone())
        })
        .collect()
}

/// The updates of `running` until `done` says so, or ten seconds.
async fn updates_until(
    running: &mut RunningSpace,
    mut done: impl FnMut(&SpaceEvent) -> bool,
) -> Vec<SpaceEvent> {
    let mut updates = vec![];
    tokio::time::timeout(EXPECTED, async {
        while let Some(update) = running.next_update().await {
            if let SpaceEvent::Session(SessionEvent::Failed(error)) = &update {
                panic!("{error}");
            }
            let stop = done(&update);
            updates.push(update);
            if stop {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out; updates so far: {}", updates.len()));
    updates
}

fn instructions_shown(
    updates: &[SpaceEvent],
) -> Vec<devora_agent_space::refresh::InstructionsState> {
    updates
        .iter()
        .filter_map(|update| match update {
            SpaceEvent::Instructions(state) => Some(state.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_launch_runs_on_the_profiles_instructions_as_they_are_then() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(
        &fixture,
        json!({"inputs": {"value": "before", "other": "o"}}),
    );
    let space = fixture.create(fixture.form("Delta")).unwrap();
    with_template(
        &fixture,
        json!({"inputs": {"value": "after", "other": "o"}}),
    );

    let mut running = space
        .start(&fixture.context(), log, &fixture.run)
        .await
        .unwrap();
    let updates = updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::Instructions(_))
    })
    .await;
    running.pause().await.unwrap();

    assert_eq!(
        launched_prompts(&fixture),
        ["a general-purpose assistant|after|o|\n"]
    );
    assert_eq!(
        instructions_shown(&updates),
        [devora_agent_space::refresh::InstructionsState::default()],
        "a new conversation starts on them, so nothing is pending"
    );
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(space.queued_notifications().unwrap().is_empty());
}

#[tokio::test]
async fn changes_while_the_agent_runs_ask_it_once_to_refresh_its_session() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(
        &fixture,
        json!({"inputs": {"value": "first", "other": "o"}}),
    );
    let space = fixture.create(fixture.form("Delta")).unwrap();
    // The notice waits in the queue for the test to see.
    let context = counting_down(fixture.context(), 60_000);
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    let turn_ended = |update: &SpaceEvent| matches!(update, SpaceEvent::TurnEnded);

    let mut updates = vec![];
    for value in ["second", "third"] {
        with_template(&fixture, json!({"inputs": {"value": value, "other": "o"}}));
        running
            .handle()
            .send_turn(format!("after {value}"))
            .await
            .unwrap();
        updates.extend(updates_until(&mut running, turn_ended).await);
    }
    // A render that fails leaves the agent on what it has, and says why.
    std::fs::write(
        fixture.profile.join("instructions.md"),
        "{{value}}|{{nobody.fills}}",
    )
    .unwrap();
    running
        .handle()
        .send_turn("after a broken template".into())
        .await
        .unwrap();
    updates.extend(
        updates_until(&mut running, |update| {
            matches!(update, SpaceEvent::Instructions(_))
        })
        .await,
    );
    running.pause().await.unwrap();

    let shown = instructions_shown(&updates);
    assert_eq!(
        shown.first().map(|state| state.pending),
        Some(false),
        "{shown:?}"
    );
    assert!(shown[1].pending && shown[1].failure.is_none(), "{shown:?}");
    let failed = shown.last().unwrap();
    assert!(failed.pending, "{shown:?}");
    assert!(
        failed
            .failure
            .as_deref()
            .is_some_and(|failure| failure.contains("nobody.fills")),
        "{shown:?}"
    );
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert_eq!(
        space.instructions(),
        "a general-purpose assistant|third|o|\n",
        "the last text that rendered"
    );
    assert!(space.instructions_pending().unwrap());
    let queued = space.queued_notifications().unwrap();
    assert_eq!(queued.len(), 1, "two changes, one notice: {queued:?}");
    assert_eq!(queued[0].line(), devora_agent_space::refresh::NOTICE_LINE);
    assert_eq!(launched_prompts(&fixture).len(), 1);
}

#[tokio::test]
async fn devora_restarts_an_agent_on_older_instructions_before_it_compacts_it() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let agent =
        |value: &str| json!({"compact-threshold": 10, "inputs": {"value": value, "other": "o"}});
    with_template(&fixture, agent("old"));
    let mut context = fixture.context();
    context
        .environment
        .insert("DEVORA_FAKE_CONTEXT_WINDOW".into(), "100000".into());
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    // A conversation to resume, on the old text.
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    // Its turn, then the compaction it brings, on the text it was launched with: the sweep, then `/compact`.
    let mut updates = vec![];
    for _ in 0..3 {
        updates.extend(
            updates_until(&mut running, |update| {
                matches!(update, SpaceEvent::TurnEnded)
            })
            .await,
        );
    }
    with_template(&fixture, agent("new"));
    running
        .handle()
        .send_turn("second turn".into())
        .await
        .unwrap();
    // Over the threshold again, on a process launched with the old text: it stops instead of compacting.
    updates.extend(updates_until(&mut running, |_| false).await);
    drop(running);

    let announced = updates.iter().any(|update| matches!(update,
        SpaceEvent::Transcript(TranscriptChange::Upsert { item })
            if matches!(&item.content, TranscriptContent::System { text, .. } if text == devora_agent_space::RELAUNCH_TO_COMPACT)));
    assert!(announced, "the transcript says why the agent restarts");

    let space = Space::open(&fixture.profile, "Delta").unwrap();
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    let updates = updates_until(
        &mut running,
        |update| matches!(update, SpaceEvent::Instructions(state) if !state.pending),
    )
    .await;
    running.pause().await.unwrap();
    assert!(updates
        .iter()
        .any(|update| matches!(update, SpaceEvent::Instructions(state) if !state.pending)));
    let launched = launched_prompts(&fixture);
    assert_eq!(
        launched.last().unwrap(),
        "a general-purpose assistant|new|o|\n",
        "{launched:?}"
    );
}

#[tokio::test]
async fn a_compact_the_user_types_on_older_instructions_restarts_the_agent_first() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(&fixture, json!({"inputs": {"value": "old", "other": "o"}}));
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut running = space
        .start(&fixture.context(), log, &fixture.run)
        .await
        .unwrap();
    with_template(&fixture, json!({"inputs": {"value": "new", "other": "o"}}));
    running.handle().send_turn("a turn".into()).await.unwrap();
    updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;

    running
        .handle()
        .send_turn("/compact keep it short".into())
        .await
        .unwrap();
    let updates = updates_until(&mut running, |_| false).await;
    assert!(updates.iter().any(|update| matches!(update,
        SpaceEvent::Transcript(TranscriptChange::Upsert { item })
            if matches!(&item.content, TranscriptContent::System { text, .. } if text == devora_agent_space::RELAUNCH_TO_COMPACT))));
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    assert!(
        !report.contains("/compact keep it short"),
        "the process on the old text never gets it"
    );
}

fn relaunch_announced(updates: &[SpaceEvent]) -> bool {
    updates.iter().any(|update| matches!(update,
        SpaceEvent::Transcript(TranscriptChange::Upsert { item })
            if matches!(&item.content, TranscriptContent::System { text, .. } if text == devora_agent_space::RELAUNCH_TO_COMPACT)))
}

#[tokio::test]
async fn compact_now_on_older_instructions_restarts_the_agent_first() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(&fixture, json!({"inputs": {"value": "old", "other": "o"}}));
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut running = space
        .start(&fixture.context(), log, &fixture.run)
        .await
        .unwrap();
    with_template(&fixture, json!({"inputs": {"value": "new", "other": "o"}}));
    running.handle().send_turn("a turn".into()).await.unwrap();
    updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;

    running.handle().compact_now().await.unwrap();
    // The user's prompt meanwhile is refused for what is happening: no one paused the agent.
    assert_eq!(
        running
            .handle()
            .send_turn("meanwhile".into())
            .await
            .unwrap_err(),
        "This agent is starting a new session. Send your message again in a moment."
    );
    let updates = updates_until(&mut running, |_| false).await;
    assert!(relaunch_announced(&updates));
    assert!(
        updates
            .iter()
            .any(|update| matches!(update, SpaceEvent::Relaunching)),
        "the host is told to launch it again"
    );
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    assert!(
        !report.contains("/compact"),
        "the process on the old text compacts nothing"
    );
}

#[tokio::test]
async fn a_pause_the_user_asked_for_wins_over_the_restart_and_the_resume_runs_on_the_new_text() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let agent =
        |value: &str| json!({"compact-threshold": 10, "inputs": {"value": value, "other": "o"}});
    with_template(&fixture, agent("old"));
    let mut context = fixture.context();
    context
        .environment
        .insert("DEVORA_FAKE_CONTEXT_WINDOW".into(), "100000".into());
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    with_template(&fixture, agent("new"));
    running.handle().send_turn("a turn".into()).await.unwrap();
    let paused = running.handle().pause_after_turn();
    let updates = updates_until(&mut running, |_| false).await;
    paused.await.unwrap();
    assert!(
        !relaunch_announced(&updates),
        "the pause comes first, with no compaction"
    );
    let report = std::fs::read_to_string(fixture.root.path().join("report.jsonl")).unwrap();
    assert!(!report.contains("/compact"));

    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(space.instructions_pending().unwrap());
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    running
        .handle()
        .send_turn("after the resume".into())
        .await
        .unwrap();
    let updates = updates_until(
        &mut running,
        |update| matches!(update, SpaceEvent::Instructions(state) if !state.pending),
    )
    .await;
    running.pause().await.unwrap();
    assert!(
        !relaunch_announced(&updates),
        "its process runs on the new text, so it compacts there"
    );
    assert_eq!(
        launched_prompts(&fixture).last().unwrap(),
        "a general-purpose assistant|new|o|\n"
    );
}

#[tokio::test]
async fn a_change_taken_back_before_the_notice_went_out_withdraws_it() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(
        &fixture,
        json!({"inputs": {"value": "first", "other": "o"}}),
    );
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let context = counting_down(fixture.context(), 60_000);
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    let shown = |update: &SpaceEvent| matches!(update, SpaceEvent::Instructions(_));
    let mut updates = updates_until(&mut running, shown).await;
    for value in ["edited", "first"] {
        with_template(&fixture, json!({"inputs": {"value": value, "other": "o"}}));
        running
            .handle()
            .send_turn(format!("after {value}"))
            .await
            .unwrap();
        updates.extend(updates_until(&mut running, shown).await);
    }
    running.pause().await.unwrap();

    let pending: Vec<bool> = instructions_shown(&updates)
        .iter()
        .map(|state| state.pending)
        .collect();
    assert_eq!(pending, [false, true, false]);
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(space.queued_notifications().unwrap().is_empty());
}

#[tokio::test]
async fn the_users_ask_to_refresh_is_queued_once_and_withdrawn_when_the_session_refreshes() {
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let context = fixture.context();
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    running.handle().ask_session_refresh().await.unwrap();
    running.handle().ask_session_refresh().await.unwrap();
    let asks = |inbox: &devora_agent_space::inbox::Inbox| {
        inbox
            .queued
            .iter()
            .filter(|queued| queued.line == devora_agent_space::session_refresh::USER_ASKS_LINE)
            .count()
    };
    assert_eq!(
        asks(&running.handle().inbox().await.unwrap()),
        1,
        "a second press asks nothing more"
    );

    // The agent refreshes by itself before the ask goes out: the new session isn't asked to refresh again.
    running
        .handle()
        .send_turn(r#"devora-tool:refresh_session {"handoff":"PR 612 waits for CI."}"#.into())
        .await
        .unwrap();
    updates_until(&mut running, |_| false).await;
    drop(running);
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    // Neither sent to the new session (a launch sends what it finds queued at once) nor still waiting.
    let report: Vec<serde_json::Value> =
        std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let new_session = report
        .iter()
        .rposition(|entry| entry["kind"] == "start")
        .unwrap();
    assert!(
        !report[new_session..]
            .iter()
            .any(|entry| entry["kind"] == "user"
                && entry["message"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(devora_agent_space::session_refresh::USER_ASKS_LINE)),
        "the new session isn't asked to refresh"
    );
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(space
        .queued_notifications()
        .unwrap()
        .iter()
        .all(|queued| queued.line() != devora_agent_space::session_refresh::USER_ASKS_LINE));
}

#[tokio::test]
async fn refresh_session_ends_the_session_and_the_next_starts_from_the_handoff_on_the_current_text()
{
    let fixture = Fixture::new();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    with_template(&fixture, json!({"inputs": {"value": "old", "other": "o"}}));
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let context = fixture.context();
    let mut running = space
        .start(&context, log.clone(), &fixture.run)
        .await
        .unwrap();
    running
        .handle()
        .send_turn("Review PR 610, please.".into())
        .await
        .unwrap();
    updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    with_template(&fixture, json!({"inputs": {"value": "new", "other": "o"}}));
    running
        .handle()
        .send_turn(r#"devora-tool:refresh_session {"handoff":"PR 612 waits for CI."}"#.into())
        .await
        .unwrap();
    // The session ends with the turn that called it.
    updates_until(&mut running, |_| false).await;
    drop(running);

    let space = Space::open(&fixture.profile, "Delta").unwrap();
    let mut running = space.start(&context, log, &fixture.run).await.unwrap();
    let updates = updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();

    let report: Vec<serde_json::Value> =
        std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let answered = report
        .iter()
        .find(|entry| entry["kind"] == "tool_answered")
        .unwrap();
    assert_eq!(answered["is_error"], false, "{answered}");
    let starts: Vec<&serde_json::Value> = report
        .iter()
        .filter(|entry| entry["kind"] == "start")
        .collect();
    assert_eq!(starts.len(), 2);
    let resumed = |start: &serde_json::Value| {
        start["args"]
            .as_array()
            .unwrap()
            .iter()
            .any(|arg| arg == "--resume")
    };
    assert!(
        !resumed(starts[1]),
        "a new conversation, not the old one resumed"
    );
    assert_eq!(
        launched_prompts(&fixture).last().unwrap(),
        "a general-purpose assistant|new|o|\n"
    );
    let first = report
        .iter()
        .rfind(|entry| entry["kind"] == "user")
        .unwrap()["message"]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        first.contains("Your handoff:\n\nPR 612 waits for CI."),
        "{first}"
    );
    assert!(first.contains("> Review PR 610, please."), "{first}");

    let rows: Vec<(SystemKind, String)> = updates
        .iter()
        .filter_map(|update| match update {
            SpaceEvent::Restored(items) => Some(items.clone()),
            SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => {
                Some(vec![(**item).clone()])
            }
            _ => None,
        })
        .flatten()
        .filter_map(|item| match item.content {
            TranscriptContent::System { kind, text, .. } => Some((kind, text)),
            _ => None,
        })
        .collect();
    assert!(
        rows.contains(&(
            SystemKind::SessionRestarted,
            devora_agent_space::session_refresh::SESSION_RESTARTED.into()
        )),
        "{rows:?}"
    );
    assert!(
        rows.iter()
            .any(|(kind, text)| *kind == SystemKind::SessionRefresh
                && text.starts_with("Started the new session from the agent's handoff")),
        "{rows:?}"
    );
    // The row keeps what the new session started from, for the user to see.
    let started_from = updates
        .iter()
        .find_map(|update| match update {
            SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => match &item.content {
                TranscriptContent::System {
                    kind: SystemKind::SessionRefresh,
                    detail_json,
                    ..
                } => serde_json::from_str::<serde_json::Value>(detail_json).ok(),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!(started_from["prompt"].as_str().unwrap(), first);
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    assert!(
        !space.instructions_pending().unwrap(),
        "the new session runs on the current text"
    );
    assert!(
        space.queued_notifications().unwrap().is_empty(),
        "the notice is withdrawn"
    );

    // The app restarts, and the launch after it finds the handoff stored again, its cut made: as after a crash between
    // the new session's first turn and its result. It sends the handoff again into that session, first and alone.
    let database = space.path().join(".agent-space.db");
    drop(space);
    rusqlite::Connection::open(&database)
        .unwrap()
        .execute(
            "UPDATE space SET refresh_handoff='PR 612 waits for CI.', refresh_cut=1 WHERE id=0",
            [],
        )
        .unwrap();
    let space = Space::open(&fixture.profile, "Delta").unwrap();
    let mut running = space
        .start(
            &context,
            Arc::new(Log::open(&fixture.root.path().join("log")).unwrap()),
            &AppRun::new(),
        )
        .await
        .unwrap();
    let updates = updates_until(&mut running, |update| {
        matches!(update, SpaceEvent::TurnEnded)
    })
    .await;
    running.pause().await.unwrap();
    let report: Vec<serde_json::Value> =
        std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let start = report
        .iter()
        .rfind(|entry| entry["kind"] == "start")
        .unwrap();
    assert!(resumed(start), "the session the cut started, resumed");
    let sent: Vec<&str> = report
        .iter()
        .skip_while(|entry| !std::ptr::eq(*entry, start))
        .filter(|entry| entry["kind"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        sent.len(),
        1,
        "the handoff alone, no restart notice: {sent:?}"
    );
    assert!(sent[0].contains("Your handoff:\n\nPR 612 waits for CI."));
    let cuts = updates
        .iter()
        .filter_map(|update| match update {
            SpaceEvent::Transcript(TranscriptChange::Upsert { item }) => Some(item),
            _ => None,
        })
        .filter(|item| matches!(&item.content, TranscriptContent::System { text, .. } if text == devora_agent_space::session_refresh::SESSION_RESTARTED))
        .count();
    assert_eq!(cuts, 0, "no second cut");
}

/// The user's prompts, in the order the fake CLI received them.
fn prompts_received(fixture: &Fixture) -> Vec<String> {
    std::fs::read_to_string(fixture.root.path().join("report.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|entry| entry["kind"] == "user")
        .map(|entry| entry["message"]["content"].as_str().unwrap().to_owned())
        .collect()
}

/// Holds the compaction's `/compact` step until the returned file exists, so a test acts while the compaction runs.
fn gated_compact(fixture: &Fixture, context: &mut LaunchContext) -> std::path::PathBuf {
    let gate = fixture.root.path().join("compact-gate");
    context.environment.insert(
        "DEVORA_FAKE_GATE".into(),
        format!("/compact|{}", gate.display()),
    );
    gate
}

/// Asks for a compaction after one turn, and returns once its first step's turn has started.
async fn compacting(fixture: &Fixture, context: &LaunchContext) -> RunningSpace {
    let space = fixture.create(fixture.form("Delta")).unwrap();
    let log = Arc::new(Log::open(&fixture.root.path().join("log")).unwrap());
    let mut running = space.start(context, log, &fixture.run).await.unwrap();
    running
        .handle()
        .send_turn("first turn".into())
        .await
        .unwrap();
    turn_end(&mut running, &mut BTreeMap::new()).await;
    running.handle().compact_now().await.unwrap();
    tokio::time::timeout(EXPECTED, async {
        while !matches!(
            running.next_update().await.unwrap(),
            SpaceEvent::TurnStarted
        ) {}
    })
    .await
    .expect("the compaction's first step starts");
    running
}

// A prompt that meets a compaction waits for the whole of it, the steps after the running one included, since one read
// between its steps would be summarised away; then it goes, whether the compaction compacted or failed.
#[tokio::test]
async fn a_prompt_sent_during_a_compaction_goes_once_the_compaction_has_ended_or_failed() {
    let sweep = "Devora: the user asked to compact";
    for compact_fails in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        if compact_fails {
            context
                .environment
                .insert("DEVORA_FAKE_TOO_LONG".into(), format!("{sweep}|/compact"));
        }
        let gate = gated_compact(&fixture, &mut context);
        let mut running = compacting(&fixture, &context).await;
        let during = tokio::spawn({
            let handle = running.handle();
            async move { handle.send_turn("during".into()).await }
        });
        // On this single-threaded runtime, the yield runs the send up to its wait for the reply: it is queued while the
        // compaction can't end yet.
        tokio::task::yield_now().await;
        std::fs::write(&gate, "").unwrap();
        let mut idle_before_it = false;
        tokio::time::timeout(EXPECTED, async {
            loop {
                match running.next_update().await.unwrap() {
                    SpaceEvent::Context(context) => {
                        idle_before_it = context.progress == devora_agent_space::CompactionProgress::Idle
                    }
                    SpaceEvent::Transcript(TranscriptChange::Upsert { item })
                        if matches!(&item.content, TranscriptContent::User { text, .. } if text == "during") =>
                    {
                        break
                    }
                    SpaceEvent::Session(SessionEvent::Failed(error)) => panic!("{error}"),
                    _ => {}
                }
            }
        })
        .await
        .expect("the held prompt is shown");
        assert!(
            idle_before_it,
            "the prompt waited for the compaction's end (fails: {compact_fails})"
        );
        tokio::time::timeout(EXPECTED, during)
            .await
            .unwrap()
            .unwrap()
            .expect("the held prompt is sent");
        turn_end(&mut running, &mut BTreeMap::new()).await;
        running.pause().await.unwrap();
        let prompts = prompts_received(&fixture);
        let compact = prompts
            .iter()
            .position(|prompt| prompt.starts_with("/compact"))
            .unwrap();
        assert_eq!(
            prompts.last().map(String::as_str),
            Some("during"),
            "{prompts:?}"
        );
        assert!(compact < prompts.len() - 1, "{prompts:?}");
    }
}

// A prompt held during a compaction is refused when the agent pauses after the running step, or is stopped, before the
// compaction ends: never sent, never lost, since its sender keeps the draft on the refusal.
#[tokio::test]
async fn a_prompt_held_during_a_compaction_is_refused_by_a_pause_or_a_stop_meanwhile() {
    for stop in [false, true] {
        let fixture = Fixture::new();
        let mut context = fixture.context();
        let gate = gated_compact(&fixture, &mut context);
        let mut running = compacting(&fixture, &context).await;
        let during = tokio::spawn({
            let handle = running.handle();
            async move { handle.send_turn("during".into()).await }
        });
        // On this single-threaded runtime, the yield runs the send up to its wait for the reply: it is queued first.
        tokio::task::yield_now().await;
        if stop {
            running.pause().await.unwrap();
        } else {
            // Queued at once, after the prompt; it applies once the running step ends.
            let pausing = running.handle().pause_after_turn();
            std::fs::write(&gate, "").unwrap();
            pausing.await.unwrap();
        }
        let refused = tokio::time::timeout(EXPECTED, during)
            .await
            .unwrap()
            .unwrap()
            .err()
            .unwrap_or_else(|| {
                panic!(
                    "the held prompt was sent (stop: {stop}); the CLI got: {:?}",
                    prompts_received(&fixture)
                )
            });
        // A pause refuses it as the actor does any prompt while pausing; a stop ends the actor, which answers that it never
        // ran, so the user is told it wasn't sent.
        if stop {
            assert!(
                devora_agent_space::stopped_before_running(&refused),
                "{refused}"
            );
        } else {
            assert_eq!(
                refused,
                "This agent is pausing. It starts no new turn until it resumes."
            );
        }
        if !stop {
            running.pause().await.unwrap();
        }
        assert!(
            !prompts_received(&fixture)
                .iter()
                .any(|prompt| prompt == "during"),
            "the held prompt never reached the CLI (stop: {stop})"
        );
    }
}

// Template v2: an agent's instructions made of its template's sections are the very text the first version rendered,
// for each shape of agent the migration moves: no intro and no sections, its own intro (whose placeholders take its
// values), and sections it picked, which a template extending the built-in one lists after it.
#[test]
fn a_templates_sections_render_the_text_the_built_in_template_and_the_agents_picks_did() {
    use devora_agent_space::sections::{TemplateLink, TemplateScope};
    use devora_config::agent::templates;
    let fixture = Fixture::new();
    // Knowledge bases, whose multi-line values now sit inside a section ("Memory").
    use devora_agent_space::bases::{Base, Location};
    let notes = fixture.repo("notes");
    let handbook = fixture.root.path().join("handbook");
    std::fs::create_dir(&handbook).unwrap();
    for (location, purpose, contribute) in [
        (Location::Repo("notes".into()), "Shared rules", "Open a PR."),
        (
            Location::Folder(std::fs::canonicalize(&handbook).unwrap()),
            "The handbook.",
            "Read only",
        ),
    ] {
        let base = Base {
            location,
            purpose: purpose.into(),
            contribute: contribute.into(),
        };
        devora_agent_space::bases::write(&fixture.profile, None, Some(&base)).unwrap();
    }
    let profile = inventory::folder(&fixture.profile);
    inventory::save(
        &profile,
        "Review",
        "## Review\n\nRead {{agent.name}}'s diffs whole.\n",
    )
    .unwrap();
    inventory::save(&profile, "Quoted", "## Quoted\n\n${{ secrets.TOKEN }}\n").unwrap();
    templates::save(
        &templates::folder(&fixture.profile),
        "Picks",
        "extends: built-in/Devora\nReview\nQuoted\n",
    )
    .unwrap();
    let shapes: [(&str, Option<&str>, Vec<&str>); 3] = [
        ("Echo", None, vec![]),
        (
            "Delta",
            Some("You work with {{agent.name}} on billing."),
            vec![],
        ),
        (
            "Golf",
            Some("Mind the {{ braces }}."),
            vec!["Review", "Quoted"],
        ),
    ];
    for (name, intro, picks) in shapes {
        let mut before = CreationForm {
            repos: vec![notes.to_string_lossy().into_owned()],
            ..fixture.form(name)
        };
        if let Some(intro) = intro {
            before.inputs.insert("intro".into(), intro.into());
        }
        before.sections = Sections {
            list: picks
                .iter()
                .map(|pick| link(SectionScope::Profile, pick))
                .collect(),
            ..Sections::new()
        };
        let mut after = before.clone();
        after.sections = Sections {
            template: Some(if picks.is_empty() {
                TemplateLink::default_builtin()
            } else {
                TemplateLink {
                    scope: TemplateScope::Profile,
                    name: "Picks".into(),
                }
            }),
            ..Sections::new()
        };
        let then = devora_agent_space::preview(&fixture.profile, &fixture.global, &before).unwrap();
        let now = devora_agent_space::preview(&fixture.profile, &fixture.global, &after).unwrap();
        assert_eq!(now, then, "{name}");
        assert!(now.contains("## Knowledge bases"), "{now}");
    }
}

// Template v2: the creation form's fields are the placeholders of the chosen template's sections, braces that aren't
// one aside, and the profile's template file isn't read for a form with a template, so a broken one doesn't stop it.
#[test]
fn a_templates_fields_come_from_its_sections_and_the_template_file_is_not_read() {
    use devora_agent_space::sections::{TemplateLink, TemplateScope};
    use devora_config::agent::templates;
    let fixture = Fixture::new();
    inventory::save(
        &inventory::folder(&fixture.profile),
        "Ticket",
        "## Ticket\n\nWork on {{ticket.id}}; ${{ secrets.TOKEN }} stays.\n",
    )
    .unwrap();
    templates::save(
        &templates::folder(&fixture.profile),
        "Tickets",
        "extends: built-in/Devora\nTicket\n",
    )
    .unwrap();
    std::fs::write(
        fixture.profile.join("config.json"),
        json!({"prepare-command":"true","agent":{"template-file":"missing.md"}}).to_string(),
    )
    .unwrap();
    let mut form = fixture.form("Echo");
    form.sections = Sections {
        template: Some(TemplateLink {
            scope: TemplateScope::Profile,
            name: "Tickets".into(),
        }),
        ..Sections::new()
    };
    let keys: Vec<String> = devora_agent_space::fields(&fixture.profile, &fixture.global, &form)
        .unwrap()
        .into_iter()
        .map(|field| field.key)
        .collect();
    for key in ["ticket.id", "agent.name", "agent.role", "intro"] {
        assert!(keys.iter().any(|found| found == key), "{key} in {keys:?}");
    }
    assert!(
        !keys.iter().any(|found| found.contains("secrets")),
        "{keys:?}"
    );
    form.inputs.insert("ticket.id".into(), "BILL-7".into());
    let text = devora_agent_space::preview(&fixture.profile, &fixture.global, &form).unwrap();
    assert!(
        text.contains("Work on BILL-7; ${{ secrets.TOKEN }} stays."),
        "{text}"
    );
}
