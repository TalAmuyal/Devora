//! `debi`, Devora's CLI.
//!
//! Commands ported to Rust run here: `repo` and `ccc`, also reachable as a `ccc` symlink to this binary, `gh`, an
//! agent's `gh` (`gh.rs`), `agent`, what an agent's launch runs for it (`agent.rs`), and `artifact`, which has no Go
//! counterpart (`artifact.rs`).
//! Every other command is handed to the Go `debi-go` by `exec`, so its arguments, stdio, exit code and signals pass through untouched.
//! Command groups move here one at a time, and `debi-go` is retired once none is left (ADR-007, TalAmuyal/Devora#210).

use std::ffi::OsString;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

use devora_agent::Ccc;
use devora_config::config;

mod agent;
mod app;
mod artifact;
mod gh;
mod repo;

/// The Go CLI that runs every command not yet ported.
const DEBI_GO: &str = "debi-go";

/// What a shell reports for a command it cannot run.
const EXIT_CANNOT_RUN: u8 = 127;

fn main() -> ExitCode {
    let mut argv = std::env::args_os();
    let invoked_as = argv.next().unwrap_or_default();
    let args: Vec<OsString> = argv.collect();

    if Path::new(&invoked_as)
        .file_name()
        .is_some_and(|name| name == "ccc")
    {
        return ccc(&args);
    }
    match args.split_first() {
        Some((command, rest)) if command == "ccc" => ccc(rest),
        Some((command, rest)) if command == "repo" => ExitCode::from(repo::run(rest)),
        Some((command, rest)) if command == "gh" => gh::run(rest),
        Some((command, rest)) if command == "agent" => agent::run(rest),
        Some((command, rest)) if command == "artifact" => artifact::run(rest),
        _ => delegate(&args),
    }
}

/// The directory this binary lives in, with symlinks resolved, so a `ccc` symlink finds the bundle it belongs to.
fn own_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    exe.parent().map(Path::to_path_buf)
}

/// The Claude Code launch settings for this run, read from the config at each run so that a Settings change reaches
/// the next `ccc` in a terminal that is already open: the profile its terminal names in `DEBI_PROFILE_PATH`, or User
/// Defaults alone. A config that can't be read counts as absent, since the user's command should still run; `command`
/// names the command in the warning.
fn launch(command: &str) -> config::ClaudeLaunchSettings {
    let (launch, unreadable) = config::claude_launch_lenient(
        config::global_config_path().ok().as_deref(),
        // An empty variable names no profile: left in, it would make the profile's config a file of the current directory.
        std::env::var("DEBI_PROFILE_PATH")
            .ok()
            .filter(|path| !path.is_empty())
            .as_deref(),
    );
    if let Some(unreadable) = unreadable {
        eprintln!(
            "{command}: a config can't be read, so its settings count as unset: {unreadable}"
        );
    }
    launch
}

fn ccc(args: &[OsString]) -> ExitCode {
    // In the app bundle: `Resources/bundled-apps/debi` next to `Resources/cc-plugins/`.
    let plugins_dir =
        own_dir().and_then(|dir| dir.parent().map(|parent| parent.join("cc-plugins")));
    let launch = launch("ccc");
    let ccc = devora_agent::ccc(
        args,
        plugins_dir.as_deref(),
        launch.effort.value.as_deref(),
        launch.permission_mode.as_deref(),
        |name| std::env::var(name).ok(),
    );
    let command = &launch.command;
    let Some(program) =
        devora_agent::program::expand(command, std::env::var("HOME").ok().as_deref())
    else {
        eprintln!("ccc: cannot run {command}: there is no home directory (HOME) for ~/");
        return ExitCode::from(EXIT_CANNOT_RUN);
    };
    match ccc {
        Ccc::Update => match Command::new(&program).arg("--update").status() {
            Ok(status) => exit_code(status),
            Err(error) => cannot_run(command, &error),
        },
        Ccc::Launch(spec) => {
            let mut child = Command::new(&program);
            child.args(&spec.args).envs(spec.env);
            for variable in spec.env_remove {
                child.env_remove(variable);
            }
            // What the terminal exported when it opened may be stale: each model variable becomes what the config says
            // now, or is removed when the config leaves the choice to Claude Code.
            for (variable, value) in launch.model_vars() {
                match value {
                    Some(value) => {
                        child.env(variable, value);
                    }
                    None => {
                        child.env_remove(variable);
                    }
                }
            }
            let error = child.exec();
            cannot_run(command, &error)
        }
    }
}

fn delegate(args: &[OsString]) -> ExitCode {
    let sibling = own_dir()
        .map(|dir| dir.join(DEBI_GO))
        .filter(|path| path.is_file());
    let program = sibling.map_or_else(|| OsString::from(DEBI_GO), PathBuf::into_os_string);
    let error = Command::new(&program).args(args).exec();
    cannot_run(DEBI_GO, &error)
}

/// A child's exit status as a shell reports it: its code, or 128 + the signal that killed it.
fn exit_code(status: ExitStatus) -> ExitCode {
    let code = status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal));
    ExitCode::from(code.and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

fn cannot_run(program: &str, error: &std::io::Error) -> ExitCode {
    eprintln!("debi: cannot run {program}: {error}");
    ExitCode::from(EXIT_CANNOT_RUN)
}
