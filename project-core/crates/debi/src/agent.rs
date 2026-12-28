//! `debi agent`: what an agent's launch runs for it.
//!
//! `debi agent memory-core` is Devora's SessionStart hook (`devora_agent_space::memory_core::HOOK`): it asks the app
//! what loads the agent's memory core, the same at every source, and prints it, within a few seconds. It
//! fails, saying why on stderr, outside an agent or when the app can't answer: Claude Code then starts the session
//! anyway, without the core, and Devora logs the failed hook.

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use crate::app::App;

/// How long the hook waits for the app: Claude Code holds back the session's start until the hook has finished.
const LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

const USAGE: &str =
    "usage: debi agent memory-core (Devora's SessionStart hook, with the hook's input on stdin)";

pub fn run(args: &[OsString]) -> ExitCode {
    match args {
        [command] if command == "memory-core" => match memory_core() {
            Ok(text) => {
                let _ = std::io::stdout().write_all(text.as_bytes());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("debi agent memory-core: {error}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn memory_core() -> Result<String, String> {
    // The hook's input is read before anything can fail, though the answer is the same at every source, so the
    // caller's write never fails.
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
    let app = App::from_environment().ok_or("not in an agent launched by Devora")?;
    let answer = app.ask_within(
        "/agent/memory-core",
        serde_json::json!({"key": app.key}),
        Some(LIMIT),
    )?;
    Ok(answer["text"].as_str().unwrap_or_default().to_owned())
}
