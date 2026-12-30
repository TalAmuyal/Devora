//! `ccc` must launch Claude as the `ccc.sh` script it replaced did, for everything but its settings.
//! `fixtures/ccc_golden.json` was recorded from `ccc.sh` (arguments and environment a fake `claude` received, and the exit code) before the script was removed.
//! Its cases were kept up to date as `ccc` changed: its effort and permission mode come from the config now (each case's `config` is User Defaults), so a case with none launches with Devora's defaults, as in a Devora terminal.
//! Each case runs the real `debi` binary, through a `ccc` symlink in a fake app bundle, against the same fake `claude`.

use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};

use devora_test_programs::{copy_program, write_program};

use serde_json::{json, Value};

/// Devora's environment defaults (`devora_agent::ENV_DEFAULTS`), and the switch it no longer defaults.
const ENV_KEYS: [&str; 10] = [
    "CLAUDE_CODE_ARTIFACT",
    "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
    "CLAUDE_CODE_ENABLE_TELEMETRY",
    "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS",
    "DISABLE_AUTOUPDATER",
    "DISABLE_BUG_COMMAND",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_FEEDBACK_COMMAND",
    "DISABLE_TELEMETRY",
];

/// The variables Claude Code reads its models from: the default model, which is the user's own, and the tiers, which
/// Devora's settings reach it as.
const MODEL_KEYS: [&str; 4] = [
    "ANTHROPIC_MODEL",
    "ANTHROPIC_DEFAULT_OPUS_MODEL",
    "ANTHROPIC_DEFAULT_SONNET_MODEL",
    "ANTHROPIC_DEFAULT_HAIKU_MODEL",
];

/// The `debi` under test, copied to `dest`.
fn copy_debi(dest: &Path) {
    copy_program(Path::new(env!("CARGO_BIN_EXE_debi")), dest);
}

/// A fake `claude` that prints the arguments and the relevant environment it received as JSON.
fn write_fake_claude(dir: &Path) {
    write_fake_claude_recording(dir, &ENV_KEYS);
}

/// A fake `claude` that records the environment variables named in `keys`.
fn write_fake_claude_recording(dir: &Path, keys: &[&str]) {
    let script = format!(
        "#!/usr/bin/env python3\nimport json, os, sys\nkeys = {keys:?}\nprint(json.dumps({{\"args\": sys.argv[1:], \"env\": {{k: os.environ.get(k) for k in keys}}}}))\nsys.exit(int(os.environ.get(\"FAKE_CLAUDE_EXIT\", \"0\")))\n",
        keys = keys
    );
    write_program(&dir.join("claude"), &script);
}

/// `<root>/bundled-apps/{debi, ccc -> debi}` and, unless `no_plugins`, three plugin directories and a stray file in `<root>/cc-plugins`.
fn fake_bundle(root: &Path, no_plugins: bool) {
    let apps = root.join("bundled-apps");
    std::fs::create_dir_all(&apps).unwrap();
    copy_debi(&apps.join("debi"));
    symlink("debi", apps.join("ccc")).unwrap();
    if !no_plugins {
        for plugin in ["judgess", "detached-flow", "code-cleanup"] {
            std::fs::create_dir_all(root.join("cc-plugins").join(plugin)).unwrap();
        }
        std::fs::write(root.join("cc-plugins").join("not-a-dir.txt"), "").unwrap();
    }
}

fn run_case(case: &Value, via_symlink: bool) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fake_bundle(&root, case["no_plugins"].as_bool().unwrap());
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    write_fake_claude(&bin);
    if let Some(config) = case.get("config") {
        let user_config = root.join(".config/devora");
        std::fs::create_dir_all(&user_config).unwrap();
        std::fs::write(user_config.join("config.json"), config.to_string()).unwrap();
    }

    let user_args: Vec<&str> = case["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap())
        .collect();
    let mut command = if via_symlink {
        Command::new(root.join("bundled-apps/ccc"))
    } else {
        let mut command = Command::new(root.join("bundled-apps/debi"));
        command.arg("ccc");
        command
    };
    command
        .args(&user_args)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &root);
    for (key, value) in case["env"].as_object().unwrap() {
        command.env(key, value.as_str().unwrap());
    }
    let output = command.output().unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let claude = stdout.lines().last().map_or(Value::Null, |line| {
        let mut received: Value = serde_json::from_str(line).unwrap();
        let root = root.to_string_lossy().into_owned();
        for arg in received["args"].as_array_mut().unwrap() {
            *arg = Value::String(arg.as_str().unwrap().replace(&root, "<root>"));
        }
        received
    });
    json!({ "exit_code": output.status.code().unwrap(), "claude": claude })
}

#[test]
fn ccc_matches_the_recorded_ccc_sh_behavior() {
    let fixtures: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/ccc_golden.json")).expect("fixtures parse");
    assert!(!fixtures.is_empty());
    for case in &fixtures {
        for via_symlink in [true, false] {
            assert_eq!(
                run_case(case, via_symlink),
                case["expected"],
                "case {} (via {})",
                case["name"],
                if via_symlink {
                    "ccc symlink"
                } else {
                    "debi ccc"
                }
            );
        }
    }
}

/// A fake bundle to run `ccc` in more than once, as in a terminal that stays open while its config changes.
struct Bundle {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
    /// The value of `DEBI_PROFILE_PATH` for a terminal of the profile whose config `set_profile_config` writes.
    profile: String,
}

impl Bundle {
    fn new(no_plugins: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fake_bundle(&root, no_plugins);
        let bin = root.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let mut keys: Vec<&str> = ENV_KEYS.to_vec();
        keys.extend(MODEL_KEYS);
        write_fake_claude_recording(&bin, &keys);
        let profile = root.join("profile").display().to_string();
        Self {
            _tmp: tmp,
            root,
            profile,
        }
    }

    /// Writes a config file, creating its directory.
    fn write_config(&self, file: &Path, config: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, config).unwrap();
    }

    /// User Defaults, the config a terminal without a profile reads.
    fn set_user_config(&self, config: &str) {
        self.write_config(&self.root.join(".config/devora/config.json"), config);
    }

    /// The config of the profile `DEBI_PROFILE_PATH` can name.
    fn set_profile_config(&self, config: &str) {
        self.write_config(&self.root.join("profile/config.json"), config);
    }

    /// Runs `ccc` from the bundle's root with `env` on top of a bare environment; what the fake `claude` printed, `ccc`'s stderr and its exit code.
    fn ccc(&self, args: &[&str], env: &[(&str, &str)]) -> (String, String, i32) {
        let mut command = Command::new(self.root.join("bundled-apps/ccc"));
        command
            .current_dir(&self.root)
            .args(args)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("HOME", &self.root);
        for (key, value) in env {
            command.env(key, value);
        }
        let output = command.output().unwrap();
        (
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            output.status.code().unwrap(),
        )
    }

    fn profile_env(&self) -> (&'static str, &str) {
        ("DEBI_PROFILE_PATH", self.profile.as_str())
    }
}

/// What the fake `claude` printed, as JSON.
fn printed(output: &str) -> Value {
    serde_json::from_str(output).unwrap()
}

/// The model variables the fake `claude` was started with.
fn models(output: &str) -> serde_json::Map<String, Value> {
    MODEL_KEYS
        .iter()
        .map(|key| ((*key).to_owned(), printed(output)["env"][*key].clone()))
        .collect()
}

// A launch's settings come from the config at each run: the command a profile or User Defaults sets is what runs in
// place of `claude`.
#[test]
fn ccc_runs_the_configured_claude_code_command() {
    let bundle = Bundle::new(true);
    std::fs::create_dir_all(bundle.root.join("tools")).unwrap();
    bundle.set_user_config(r#"{"claude":{"command":"claude-gateway","effort":"high"}}"#);
    write_program(
        &bundle.root.join("bin/claude-gateway"),
        "#!/bin/sh\necho on-path \"$@\"\n",
    );
    write_program(
        &bundle.root.join("tools/gateway"),
        "#!/bin/sh\necho in-home \"$@\"\n",
    );
    let (launched, _, code) = bundle.ccc(&["--resume"], &[]);
    assert_eq!(
        launched,
        "on-path --resume --effort high --permission-mode plan"
    );
    assert_eq!(code, 0);
    assert_eq!(
        bundle.ccc(&["--update"], &[]).0,
        "on-path --update",
        "an update runs the same command"
    );
    bundle.set_user_config(r#"{"claude":{"command":"~/tools/gateway"}}"#);
    assert_eq!(bundle.ccc(&["--update"], &[]).0, "in-home --update");

    // With no command configured, `claude` runs, as ever.
    bundle.set_user_config("{}");
    assert_eq!(
        printed(&bundle.ccc(&[], &[]).0)["args"],
        json!(["--effort", "medium", "--permission-mode", "plan"])
    );

    bundle.set_user_config(r#"{"claude":{"command":"claude-missing"}}"#);
    let (_, error, code) = bundle.ccc(&[], &[]);
    assert!(
        error.starts_with("debi: cannot run claude-missing: "),
        "{error}"
    );
    assert_eq!(code, 127);
}

// What this item is for: a setting changed in the config after the terminal opened is what the next `ccc` uses, in an
// environment that still holds what the terminal exported when it opened.
#[test]
fn a_settings_change_reaches_the_next_ccc_in_an_open_terminal() {
    let bundle = Bundle::new(true);
    bundle.set_user_config(
        r#"{"claude":{"effort":"high","permission-mode":"acceptEdits","opus-model":"claude-opus-5-5"}}"#,
    );
    // What the terminal exported when it opened, and variables from before `ccc` read the config itself.
    let exported = [
        ("ANTHROPIC_DEFAULT_OPUS_MODEL", "claude-opus-5-5"),
        ("ANTHROPIC_DEFAULT_SONNET_MODEL", "stale-sonnet"),
        ("DEVORA_CCC_EFFORT", "max"),
    ];
    let (first, error, _) = bundle.ccc(&[], &exported);
    assert_eq!(error, "");
    assert_eq!(
        printed(&first)["args"],
        json!(["--effort", "high", "--permission-mode", "acceptEdits"])
    );
    assert_eq!(
        models(&first),
        json!({
            "ANTHROPIC_MODEL": null,
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5-5",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": null,
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": null,
        })
        .as_object()
        .unwrap()
        .clone()
    );

    // The user changes the settings while the terminal is open: none of the stale exports survive.
    bundle
        .set_user_config(r#"{"claude":{"effort":"low","permission-mode":null,"opus-model":null}}"#);
    let (second, error, _) = bundle.ccc(&[], &exported);
    assert_eq!(error, "");
    assert_eq!(printed(&second)["args"], json!(["--effort", "low"]));
    assert!(
        models(&second).values().all(Value::is_null),
        "{}",
        Value::Object(models(&second))
    );
}

// The default model is the user's own: one they export reaches Claude Code as it is, whatever a config from before says.
#[test]
fn the_users_own_default_model_reaches_claude_code() {
    let bundle = Bundle::new(true);
    bundle.set_user_config(r#"{"claude":{"default-model":"opusplan"}}"#);
    let default_model = |exported: &[(&str, &str)]| {
        let (output, error, _) = bundle.ccc(&[], exported);
        assert_eq!(error, "");
        models(&output)["ANTHROPIC_MODEL"].clone()
    };
    assert_eq!(default_model(&[]), Value::Null);
    assert_eq!(
        default_model(&[("ANTHROPIC_MODEL", "haiku")]),
        json!("haiku")
    );
}

// A terminal of a profile resolves its profile's settings over User Defaults; a terminal without a profile has User Defaults alone.
#[test]
fn a_profiles_settings_win_over_user_defaults() {
    let bundle = Bundle::new(true);
    bundle.set_user_config(r#"{"claude":{"effort":"high"}}"#);
    bundle.set_profile_config(r#"{"claude":{"effort":"max"}}"#);
    assert_eq!(
        printed(&bundle.ccc(&[], &[bundle.profile_env()]).0)["args"],
        json!(["--effort", "max", "--permission-mode", "plan"])
    );
    assert_eq!(
        printed(&bundle.ccc(&[], &[]).0)["args"],
        json!(["--effort", "high", "--permission-mode", "plan"])
    );
}

// A config that can't be read doesn't stop the user's command: the launch goes on with what the other levels say, and says what it couldn't read.
#[test]
fn an_unreadable_config_still_launches_and_says_so() {
    let bundle = Bundle::new(true);
    bundle.set_user_config("{not json");
    bundle.set_profile_config(r#"{"claude":{"effort":"max"}}"#);
    let (launched, error, code) = bundle.ccc(&[], &[bundle.profile_env()]);
    assert_eq!(code, 0);
    assert_eq!(
        printed(&launched)["args"],
        json!(["--effort", "max", "--permission-mode", "plan"])
    );
    assert!(
        error.starts_with("ccc: a config can't be read, so its settings count as unset: "),
        "{error}"
    );
    assert!(error.contains("config.json"), "{error}");
}

// A terminal without a profile has no `DEBI_PROFILE_PATH`. An empty one must not name the profile of the current
// directory, whose config Claude Code would then be started with.
#[test]
fn an_empty_profile_variable_names_no_profile() {
    let bundle = Bundle::new(true);
    bundle.write_config(
        &bundle.root.join("config.json"),
        r#"{"claude":{"effort":"max"}}"#,
    );
    let (launched, error, code) = bundle.ccc(&[], &[("DEBI_PROFILE_PATH", "")]);
    assert_eq!((code, error.as_str()), (0, ""));
    assert_eq!(
        printed(&launched)["args"],
        json!(["--effort", "medium", "--permission-mode", "plan"])
    );
}
#[test]
fn other_commands_are_delegated_to_debi_go() {
    let tmp = tempfile::tempdir().unwrap();
    let apps = tmp.path().join("bundled-apps");
    std::fs::create_dir_all(&apps).unwrap();
    copy_debi(&apps.join("debi"));
    write_program(
        &apps.join("debi-go"),
        "#!/bin/sh\nprintf '%s|' \"$@\"\ncat\nexit 5\n",
    );

    let mut child = Command::new(apps.join("debi"))
        .args(["health", "--json", "a b"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"from-stdin")
        .unwrap();
    let output = child.wait_with_output().unwrap();

    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "health|--json|a b|from-stdin"
    );
    assert_eq!(output.status.code(), Some(5));
}

#[test]
fn a_missing_debi_go_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let debi = tmp.path().join("debi");
    copy_debi(&debi);
    let output = Command::new(&debi)
        .arg("health")
        .env("PATH", tmp.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot run debi-go"));
}
