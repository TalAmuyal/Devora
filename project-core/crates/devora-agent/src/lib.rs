//! Claude Code launch specifications and stream-json/control messages (ADR-007, ADR-009).
//!
//! [`ccc`] turns a `ccc` command line into what to run: Claude Code with Devora's plugins, the effort and permission mode Devora resolved for the session, and Devora's environment defaults.
//! The session's settings are resolved from the config at each run by `debi` (`devora_config::config::claude_launch_lenient`) and passed to [`ccc`] as parameters, so that a Settings change reaches the next run in an open terminal.

/// The slash commands an agent can be sent, from Claude Code's initialize reply.
pub mod commands;
/// The models Claude Code offers, from its initialize reply.
pub mod models;
/// Where the account stands against its plan's limits, from either of the CLI's reports of them.
pub mod plan;
/// Which file a Claude Code command runs.
pub mod program;
/// Typed wire messages and forward-compatible parsing, verified against recorded CLI fixtures.
pub mod protocol;
/// Persistent process lifecycle, interactive control and in-process Judgess.
pub mod session;
/// The shared minimum CLI version check for future runtime and Rust health consumers.
pub mod version;

use std::ffi::OsString;
use std::path::Path;

/// How Claude Code reads a variable, which decides what a user's "0" in it means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Any non-empty value is on, "0" included.
    NonEmpty,
    /// "1", "true", "yes" or "on" is on; a false word ([`FALSE_WORDS`]) is off.
    Boolean,
}

/// The values Claude Code reads as off in a [`Reading::Boolean`] variable, case-insensitive and trimmed as it does.
const FALSE_WORDS: [&str; 4] = ["0", "false", "no", "off"];

/// Devora's environment defaults for Claude Code, each with how Claude Code reads it ([`env_defaults`] applies them).
///
/// They keep Claude Code from sending usage data, error reports and feedback, and from updating itself (`ccc -u`
/// updates it; the agents' protocol is tested against a known version), each by its own switch rather than
/// `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, which also turns off the Artifact tools, and Projects, cloud sessions,
/// file uploads and plugin downloads with them. `CLAUDE_CODE_ARTIFACT` turns the Artifact tools on in `claude -p`,
/// as the agents run, where they are off unless it's set.
pub const ENV_DEFAULTS: [(&str, &str, Reading); 9] = [
    ("CLAUDE_CODE_ARTIFACT", "1", Reading::Boolean),
    (
        "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
        "1",
        Reading::NonEmpty,
    ),
    ("CLAUDE_CODE_ENABLE_TELEMETRY", "0", Reading::Boolean),
    (
        "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS",
        "1",
        Reading::NonEmpty,
    ),
    ("DISABLE_AUTOUPDATER", "1", Reading::Boolean),
    ("DISABLE_BUG_COMMAND", "1", Reading::NonEmpty),
    ("DISABLE_ERROR_REPORTING", "1", Reading::NonEmpty),
    ("DISABLE_FEEDBACK_COMMAND", "1", Reading::NonEmpty),
    ("DISABLE_TELEMETRY", "1", Reading::NonEmpty),
];

/// Variables Devora no longer defaults that Claude Code reads as [`Reading::NonEmpty`]: a user who set one to "0"
/// to opt out of Devora's old default would otherwise turn it on. An entry stays for good, since that "0" may sit in
/// a shell profile long after.
const FORMER_DEFAULTS: [&str; 1] = ["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"];

/// What Devora's environment defaults change in one launch's environment.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct EnvChanges {
    /// Defaults the launching environment leaves unset or empty.
    pub set: Vec<(String, String)>,
    /// Variables Claude Code would read as on, where the user's value is a false word that means off.
    pub remove: Vec<String>,
}

/// Devora's environment defaults ([`ENV_DEFAULTS`]) against the launching environment, read through `env_var`: a
/// variable the user set keeps their value, except a false word in one Claude Code reads as on whenever it's
/// non-empty, which is removed so that it means off, as the user meant.
pub fn env_defaults(env_var: impl Fn(&str) -> Option<String>) -> EnvChanges {
    let mut changes = EnvChanges::default();
    let is_false_word = |value: &str| FALSE_WORDS.contains(&value.trim().to_lowercase().as_str());
    let defaults = ENV_DEFAULTS
        .iter()
        .map(|&(name, value, reading)| (name, Some(value), reading));
    let former = FORMER_DEFAULTS
        .iter()
        .map(|&name| (name, None, Reading::NonEmpty));
    for (name, default, reading) in defaults.chain(former) {
        match env_var(name).filter(|value| !value.is_empty()) {
            None => changes
                .set
                .extend(default.map(|value| (name.to_string(), value.to_string()))),
            Some(value) if reading == Reading::NonEmpty && is_false_word(&value) => {
                changes.remove.push(name.to_string())
            }
            Some(_) => {}
        }
    }
    changes
}

/// What a `ccc` command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Ccc {
    /// `-u`, `--update` or `update` anywhere on the command line: run `claude --update` and nothing else.
    Update,
    /// Launch Claude Code.
    Launch(LaunchSpec),
}

/// A Claude Code launch: arguments, the environment variables to set on top of the inherited environment, and those to
/// remove from it.
#[derive(Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub args: Vec<OsString>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
}

/// Resolves a `ccc` command line.
///
/// - The user's arguments come first, unchanged.
/// - Then one `--plugin-dir` per directory in `plugins_dir`, in name order.
/// - Then `--effort` and `--permission-mode` from `effort` and `permission_mode`, the launch's settings, unless the user passed their own (`--flag value` or `--flag=value`); a `None` adds no flag.
///
/// `env_var` reads the launching environment; it is a parameter so the resolution is testable.
pub fn ccc(
    user_args: &[OsString],
    plugins_dir: Option<&Path>,
    effort: Option<&str>,
    permission_mode: Option<&str>,
    env_var: impl Fn(&str) -> Option<String>,
) -> Ccc {
    let mut user_set_effort = false;
    let mut user_set_permission_mode = false;
    for arg in user_args {
        match arg.to_str() {
            Some("-u" | "--update" | "update") => return Ccc::Update,
            Some(flag) if is_flag(flag, "--effort") => user_set_effort = true,
            Some(flag) if is_flag(flag, "--permission-mode") => user_set_permission_mode = true,
            _ => {}
        }
    }

    let mut args = user_args.to_vec();
    for plugin in plugin_dirs(plugins_dir) {
        args.push("--plugin-dir".into());
        args.push(plugin);
    }
    if let Some(effort) = effort.filter(|_| !user_set_effort) {
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(mode) = permission_mode.filter(|_| !user_set_permission_mode) {
        args.extend(["--permission-mode".into(), mode.into()]);
    }

    let env = env_defaults(env_var);
    Ccc::Launch(LaunchSpec {
        args,
        env: env.set,
        env_remove: env.remove,
    })
}

fn is_flag(arg: &str, flag: &str) -> bool {
    arg == flag
        || arg
            .strip_prefix(flag)
            .is_some_and(|rest| rest.starts_with('='))
}

/// The plugin directories under `plugins_dir`, sorted by name; non-directories are skipped and a missing directory yields none.
pub fn plugin_dirs(plugins_dir: Option<&Path>) -> Vec<OsString> {
    let Some(entries) = plugins_dir.and_then(|dir| std::fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    dirs.into_iter().map(|path| path.into_os_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    /// A launch with both settings, as a Devora terminal gives unless the user cleared one.
    const SETTINGS: (Option<&str>, Option<&str>) = (Some("high"), Some("plan"));

    fn launch(
        user_args: &[&str],
        (effort, permission_mode): (Option<&str>, Option<&str>),
        env: &[(&str, &str)],
    ) -> LaunchSpec {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        match ccc(&args(user_args), None, effort, permission_mode, |name| {
            env.get(name).cloned()
        }) {
            Ccc::Launch(spec) => spec,
            Ccc::Update => panic!("expected a launch"),
        }
    }

    #[test]
    fn update_wins_anywhere() {
        for line in [&["-u"][..], &["--update"], &["--resume", "update", "x"]] {
            assert_eq!(ccc(&args(line), None, None, None, |_| None), Ccc::Update);
        }
    }

    #[test]
    fn effort_and_mode_follow_user_args() {
        let spec = launch(&["-p", "hi"], SETTINGS, &[]);
        assert_eq!(
            spec.args,
            args(&["-p", "hi", "--effort", "high", "--permission-mode", "plan"])
        );
    }

    #[test]
    fn a_cleared_setting_adds_no_flag() {
        assert_eq!(launch(&[], (None, None), &[]).args, Vec::<OsString>::new());
    }

    #[test]
    fn user_flags_win_in_both_forms() {
        assert_eq!(
            launch(&["--effort", "low"], SETTINGS, &[]).args,
            args(&["--effort", "low", "--permission-mode", "plan"])
        );
        assert_eq!(
            launch(&["--permission-mode=auto"], SETTINGS, &[]).args,
            args(&["--permission-mode=auto", "--effort", "high"])
        );
        // A flag that merely starts with the same letters is not the user's effort.
        assert_eq!(
            launch(&["--effortless"], SETTINGS, &[]).args,
            args(&[
                "--effortless",
                "--effort",
                "high",
                "--permission-mode",
                "plan"
            ])
        );
    }

    fn changes(env: &[(&str, &str)]) -> EnvChanges {
        let env: HashMap<&str, &str> = env.iter().copied().collect();
        env_defaults(|name| env.get(name).map(|value| value.to_string()))
    }

    fn set_names(changes: &EnvChanges) -> Vec<&str> {
        changes.set.iter().map(|(name, _)| name.as_str()).collect()
    }

    #[test]
    fn an_unset_environment_gets_every_default() {
        let all = changes(&[]);
        assert_eq!(
            all.set,
            ENV_DEFAULTS
                .map(|(name, value, _)| (name.to_string(), value.to_string()))
                .to_vec()
        );
        assert!(all.remove.is_empty());
        // The big switch turns the Artifact tools off; its parts are defaulted one by one instead.
        assert!(!set_names(&all).contains(&"CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"));
    }

    #[test]
    fn a_default_fills_only_an_unset_or_empty_variable() {
        let some = changes(&[
            ("CLAUDE_CODE_ENABLE_TELEMETRY", "1"),
            ("DISABLE_TELEMETRY", ""),
        ]);
        assert!(
            !set_names(&some).contains(&"CLAUDE_CODE_ENABLE_TELEMETRY"),
            "the user's own value stays"
        );
        assert!(
            set_names(&some).contains(&"DISABLE_TELEMETRY"),
            "empty is unset"
        );
        assert!(some.remove.is_empty());
    }

    #[test]
    fn a_false_word_is_removed_only_where_claude_code_would_read_it_as_on() {
        for word in ["0", "false", "No", " off "] {
            let off = changes(&[
                ("DISABLE_TELEMETRY", word),
                ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", word),
                ("CLAUDE_CODE_ARTIFACT", word),
                ("DISABLE_AUTOUPDATER", word),
            ]);
            assert_eq!(
                off.remove,
                [
                    "DISABLE_TELEMETRY",
                    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"
                ],
                "{word:?}: read as on whenever non-empty, so it goes"
            );
            for kept in [
                "DISABLE_TELEMETRY",
                "CLAUDE_CODE_ARTIFACT",
                "DISABLE_AUTOUPDATER",
            ] {
                assert!(
                    !set_names(&off).contains(&kept),
                    "{word:?}: no default over the user's {kept}"
                );
            }
        }
        let on = changes(&[
            ("DISABLE_TELEMETRY", "1"),
            ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ]);
        assert!(on.remove.is_empty(), "a value that means on stays");
    }

    #[test]
    fn plugin_dirs_are_sorted_directories_only() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["judgess", "code-cleanup"] {
            std::fs::create_dir(tmp.path().join(name)).unwrap();
        }
        std::fs::write(tmp.path().join("notes.txt"), "").unwrap();
        let Ccc::Launch(spec) = ccc(&[], Some(tmp.path()), None, None, |_| None) else {
            panic!("expected a launch")
        };
        let expected: Vec<OsString> = ["code-cleanup", "judgess"]
            .iter()
            .flat_map(|name| {
                [
                    "--plugin-dir".into(),
                    tmp.path().join(name).into_os_string(),
                ]
            })
            .collect();
        assert_eq!(spec.args, expected);
    }
}

/// Typed live and durable transcript projection.
pub mod transcript;
