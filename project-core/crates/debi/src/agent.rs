//! `debi agent`: what an agent's launch runs for it.
//!
//! `debi agent memory-core` is Devora's SessionStart hook (`devora_agent_space::memory_core::HOOK`): it reads the
//! hook's input on stdin, asks the app what loads the agent's memory core for the hook's `source`, and prints it. It
//! fails, saying why on stderr, outside an agent or when the app can't answer: Claude Code then starts the session
//! anyway, without the core, and Devora logs the failed hook.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::ExitCode;

use crate::app::App;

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
    let app = App::from_environment().ok_or("not in an agent launched by Devora")?;
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    // A hook input without a source is read as a session's start, which only reads the core.
    let source = serde_json::from_str::<serde_json::Value>(&input)
        .ok()
        .and_then(|hook| hook["source"].as_str().map(str::to_owned))
        .unwrap_or_else(|| "startup".to_owned());
    let answer = app.ask(
        "/agent/memory-core",
        serde_json::json!({"key": app.key, "source": source}),
    )?;
    Ok(answer["text"].as_str().unwrap_or_default().to_owned())
}
