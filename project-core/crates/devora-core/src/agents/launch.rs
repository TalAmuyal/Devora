//! What an Agent Space session is launched with when the app supplies nothing
//! (ADR-009, ADR-012): the user's login shell's environment, the bundled plugins,
//! and Devora's defaults as inline settings.
//!
//! A Finder-launched app has a minimal environment, so the login shell is asked,
//! as the Health check does. Its environment reaches Claude, and so the agent's
//! tools, as it reaches `ccc` in a terminal, less [`REMOVED`] and with the bundle's
//! directories first on `PATH`, the agents' shims first of all (`gh`, which runs
//! `debi gh`; `devora_agent_space::SHIMS` names their directory). Each agent's
//! Claude Code command is looked up on that `PATH` when the agent launches
//! (`devora_agent_space::claude_program`).
//!
//! The `detached-flow` plugin (the submit-pr skill and its commands) is CCC's alone: an agent submits through Devora's
//! own `submit_pr` tool, so its launch has neither the plugin nor its `bin` on `PATH`.
use super::{LaunchContext, Plugin};
use devora_app::log::{Level, Log};
use devora_config::config;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// Bounds a login shell that hangs in its rc files.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(30);

/// Inherited variables that belong to another Claude session, terminal or app.
const REMOVED: [&str; 10] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_PARENT_SESSION_ID",
    "CLAUDE_CODE_SSE_PORT",
    "NVIM",
    "NVIM_LISTEN_ADDRESS",
    "DEVORA_IPC_PORT",
    "DEVORA_PTY_ID",
    // Set by the terminals of older builds, which may be what started the app.
    "DEVORA_SAPPHIRE",
];
/// Prefixes of inherited variables that a terminal exported for `ccc` before `ccc` read the config itself, which a
/// terminal opened before then still holds: an agent's settings come from the config at its own launch.
const REMOVED_PREFIXES: [&str; 1] = ["DEVORA_CCC_"];
/// The bundled plugin an agent is launched without.
const CCC_ONLY_PLUGIN: &str = "detached-flow";

/// What an agent launches with, which may still be being read, as the user's login shell can take seconds: its tab opens
/// meanwhile, and its task waits (`run`). Clones share the one read.
#[derive(Clone)]
pub struct Launch(watch::Receiver<Option<Read>>);

type Read = Result<LaunchContext, String>;

impl From<LaunchContext> for Launch {
    fn from(context: LaunchContext) -> Self {
        Self(watch::channel(Some(Ok(context))).1)
    }
}

impl Launch {
    /// Reads it with `read`, which stops once nothing waits for it: its agent's tab closed, or the agent was open already.
    pub(super) fn reading(
        read: impl std::future::Future<Output = Read> + Send + 'static,
    ) -> (Self, impl std::future::Future<Output = ()> + Send + 'static) {
        let (done, reading) = watch::channel(None);
        let work = async move {
            tokio::select! {
                read = read => {
                    done.send_replace(Some(read));
                }
                _ = done.closed() => {}
            }
        };
        (Self(reading), work)
    }

    /// The context once it is read; none when `pause` is signalled first.
    pub(super) async fn context(
        &mut self,
        pause: &mut watch::Receiver<bool>,
    ) -> Result<Option<LaunchContext>, String> {
        tokio::select! {
            biased;
            _ = pause.wait_for(|pause| *pause) => Ok(None),
            read = self.0.wait_for(Option::is_some) => match read.as_deref() {
                Ok(Some(read)) => read.clone().map(Some),
                _ => Err("reading what the agent launches with stopped".into()),
            },
        }
    }
}

pub(super) async fn resolve(
    global_config: PathBuf,
    resources: Option<PathBuf>,
    log: &Log,
) -> Result<LaunchContext, String> {
    // The acceptance harness runs a fake CLI with the app's own environment.
    let inherited = if super::test_run_with_fake_claude() {
        held_by_a_test().await;
        std::env::vars().collect()
    } else {
        capture_login_shell(log).await?
    };
    Ok(context(global_config, resources.as_deref(), inherited))
}

/// The user's login-shell environment, for their own subscriptions (`crate::user_subscriptions`): what an agent's launch
/// starts from, without the agents' shims and bundle paths. A test run uses the app's own.
pub(super) async fn user_environment(log: &Log) -> Result<BTreeMap<String, String>, String> {
    let inherited = if super::test_run() {
        std::env::vars().collect()
    } else {
        capture_login_shell(log).await?
    };
    Ok(filtered(inherited))
}

/// `inherited` without what a terminal's or Devora's own session set for itself.
fn filtered(inherited: BTreeMap<String, String>) -> BTreeMap<String, String> {
    inherited
        .into_iter()
        .filter(|(key, _)| {
            !REMOVED.contains(&key.as_str())
                && !REMOVED_PREFIXES
                    .iter()
                    .any(|prefix| key.starts_with(prefix))
        })
        .collect()
}

/// The pure part of [`resolve`], given what the login shell reported.
fn context(
    global_config: PathBuf,
    resources: Option<&Path>,
    inherited: BTreeMap<String, String>,
) -> LaunchContext {
    let mut environment = filtered(inherited);
    let mut plugins = vec![];
    if let Some(resources) = resources {
        let mut path = vec![];
        let shims = resources.join("agent-shims");
        if shims.is_dir() {
            path.push(shims.display().to_string());
            environment.insert(
                devora_agent_space::SHIMS.into(),
                shims.display().to_string(),
            );
        }
        let ccc_only = resources
            .join("cc-plugins")
            .join(CCC_ONLY_PLUGIN)
            .join("bin");
        path.extend(
            devora_terminal::bundle_paths(resources, config::get_git_shortcuts_enabled(None))
                .into_iter()
                .filter(|dir| Path::new(dir) != ccc_only),
        );
        if let Some(login) = environment.get("PATH") {
            path.push(login.clone());
        }
        environment.insert("PATH".into(), path.join(":"));
        plugins = devora_agent::plugin_dirs(Some(&resources.join("cc-plugins")))
            .into_iter()
            .map(PathBuf::from)
            .filter(|directory| !directory.ends_with(CCC_ONLY_PLUGIN))
            .map(|directory| Plugin {
                name: directory
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                directory,
            })
            .collect();
    }
    // The defaults go in the settings, which Claude Code applies over its environment, so only those the user's
    // environment leaves unset; a false word that would read as on leaves the environment instead.
    let defaults = devora_agent::env_defaults(|name| environment.get(name).cloned());
    for name in &defaults.remove {
        environment.remove(name);
    }
    let env: serde_json::Map<_, _> = defaults
        .set
        .into_iter()
        .map(|(key, value)| (key, serde_json::json!(value)))
        .collect();
    LaunchContext {
        global_config,
        plugins,
        settings: serde_json::json!({ "env": env }),
        environment,
        keychain: devora_platform::credentials::keychain(),
        // The FFI builds the launch the agents use, with the app's user inbox; this one only carries what was resolved.
        user_messages: Arc::new(devora_agent_space::user_messages::Unavailable),
        artifacts: Arc::new(devora_agent_space::artifacts::Unavailable),
        // As the user messages: the FFI's launch sets the app's.
        app_version: String::new(),
    }
}

/// Stands for a slow login shell in a test run with a fake CLI: waits while the file `DEVORA_TEST_LOGIN_SHELL_HOLD` names exists.
async fn held_by_a_test() {
    let Some(hold) = std::env::var_os("DEVORA_TEST_LOGIN_SHELL_HOLD") else {
        return;
    };
    while Path::new(&hold).exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// `read_login_shell`, logging how long the shell took: an agent that is slow to open is most often waiting for it.
async fn capture_login_shell(log: &Log) -> Result<BTreeMap<String, String>, String> {
    let started = Instant::now();
    let read = read_login_shell().await;
    let took = started.elapsed().as_millis();
    match &read {
        Ok(_) => log.write(Level::Info, &format!("the login shell took {took} ms")),
        Err(error) => log.write(Level::Warn, &format!("after {took} ms: {error}")),
    }
    read
}

/// Runs the user's login shell once to read its environment.
/// The shell's own stdout (rc-file noise) is discarded; the result goes to a file.
async fn read_login_shell() -> Result<BTreeMap<String, String>, String> {
    let directory = tempfile::tempdir().map_err(|e| e.to_string())?;
    let env_file = directory.path().join("env");
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let mut command = tokio::process::Command::new(shell);
    command
        .args(["-l", "-i", "-c", "env -0 > \"$1\"", "devora-agent"])
        .arg(&env_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let status = tokio::time::timeout(CAPTURE_TIMEOUT, command.status())
        .await
        .map_err(|_| "your login shell didn't finish within 30 seconds".to_string())?
        .map_err(|e| format!("couldn't run your login shell: {e}"))?;
    if !status.success() {
        return Err(format!("your login shell exited with {status}"));
    }
    let env = std::fs::read(&env_file).map_err(|e| e.to_string())?;
    let inherited = env
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let entry = String::from_utf8_lossy(entry);
            let (key, value) = entry.split_once('=')?;
            Some((key.to_string(), value.to_string()))
        })
        .collect();
    Ok(inherited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_login_environment_less_other_sessions_with_the_agents_shims_then_the_bundle_first_on_path(
    ) {
        let resources = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(resources.path().join("bundled-apps")).unwrap();
        std::fs::create_dir_all(resources.path().join("agent-shims")).unwrap();
        std::fs::create_dir_all(resources.path().join("cc-plugins/judgess")).unwrap();
        std::fs::create_dir_all(resources.path().join("cc-plugins/code-cleanup")).unwrap();
        std::fs::create_dir_all(resources.path().join("cc-plugins/detached-flow/bin")).unwrap();
        std::fs::create_dir_all(resources.path().join("cc-plugins/judgess/bin")).unwrap();
        let inherited = BTreeMap::from(
            [
                ("PATH", "/opt/homebrew/bin:/usr/bin"),
                ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
                ("GH_TOKEN", "token"),
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_SESSION_ID", "parent"),
                ("DEVORA_CCC_EFFORT", "high"),
                ("NVIM", "/tmp/nvim.sock"),
            ]
            .map(|(k, v)| (k.to_string(), v.to_string())),
        );
        let context = context("/config.json".into(), Some(resources.path()), inherited);
        assert_eq!(
            context.environment.keys().collect::<Vec<_>>(),
            ["DEVORA_AGENT_SHIMS", "GH_TOKEN", "PATH", "SSH_AUTH_SOCK"]
        );
        assert_eq!(
            context.environment["PATH"],
            format!(
                "{}:{}:{}:/opt/homebrew/bin:/usr/bin",
                resources.path().join("agent-shims").display(),
                resources.path().join("bundled-apps").display(),
                resources.path().join("cc-plugins/judgess/bin").display()
            ),
            "detached-flow's commands are CCC's only"
        );
        assert_eq!(
            context.environment["DEVORA_AGENT_SHIMS"],
            resources.path().join("agent-shims").display().to_string()
        );
        assert_eq!(
            context
                .plugins
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["code-cleanup", "judgess"],
            "the submit-pr skill is CCC's only"
        );
        assert_eq!(context.settings["env"]["CLAUDE_CODE_ENABLE_TELEMETRY"], "0");
    }

    #[test]
    fn the_defaults_leave_the_users_own_values_and_a_false_word_means_off() {
        let inherited = BTreeMap::from([
            ("DISABLE_AUTOUPDATER".to_string(), "0".to_string()),
            ("DISABLE_TELEMETRY".to_string(), "0".to_string()),
            (
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".to_string(),
                "1".to_string(),
            ),
        ]);
        let context = context(PathBuf::from("/config.yaml"), None, inherited);
        let env = &context.settings["env"];
        assert_eq!(
            env["CLAUDE_CODE_ARTIFACT"], "1",
            "a default the user left unset"
        );
        assert!(
            env.get("DISABLE_AUTOUPDATER").is_none(),
            "the settings would win over the user's own value"
        );
        assert_eq!(
            context.environment["DISABLE_AUTOUPDATER"], "0",
            "read as false by Claude Code, so it stays"
        );
        assert!(env.get("DISABLE_TELEMETRY").is_none());
        assert!(
            !context.environment.contains_key("DISABLE_TELEMETRY"),
            "Claude Code would read its \"0\" as on"
        );
        assert_eq!(
            context.environment["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"], "1",
            "the user's own choice"
        );
    }
}
