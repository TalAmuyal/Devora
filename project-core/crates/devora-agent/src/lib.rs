//! Claude Code launch specifications and stream-json/control messages (ADR-007, ADR-009).
//!
//! [`ccc`] turns a `ccc` command line into what to run: Claude Code with Devora's plugins, the effort and permission mode Devora resolved for the session, and Devora's telemetry defaults.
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

/// Environment defaults applied when the variable is unset or empty.
pub const ENV_DEFAULTS: [(&str, &str); 3] = [
    ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ("CLAUDE_CODE_ENABLE_TELEMETRY", "0"),
    ("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1"),
];

/// What a `ccc` command line asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Ccc {
    /// `-u`, `--update` or `update` anywhere on the command line: run `claude --update` and nothing else.
    Update,
    /// Launch Claude Code.
    Launch(LaunchSpec),
}

/// A Claude Code launch: arguments plus the environment variables to set on top of the inherited environment.
#[derive(Debug, PartialEq, Eq)]
pub struct LaunchSpec {
    pub args: Vec<OsString>,
    pub env: Vec<(String, String)>,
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

    let non_empty = |name: &str| env_var(name).filter(|v| !v.is_empty());
    let env = ENV_DEFAULTS
        .iter()
        .filter(|(name, _)| non_empty(name).is_none())
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    Ccc::Launch(LaunchSpec { args, env })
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

    #[test]
    fn telemetry_defaults_fill_only_unset_or_empty() {
        let spec = launch(
            &[],
            (None, None),
            &[
                ("CLAUDE_CODE_ENABLE_TELEMETRY", "1"),
                ("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", ""),
            ],
        );
        assert_eq!(
            spec.env,
            vec![
                (
                    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_string(),
                    "1".to_string()
                ),
                (
                    "CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS".to_string(),
                    "1".to_string()
                ),
            ]
        );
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
