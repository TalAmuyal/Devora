//! The slash commands an agent can be sent: the `commands` of Claude Code's initialize reply that aren't its own.
//!
//! Only the user's, the project's and plugins' skills and commands are kept. Claude Code marks its own `builtin`, and
//! some of them work against Devora when sent as a prompt (`/clear` ends the session, `/model` and `/compact` go around
//! Devora's own controls); the skills bundled with Claude Code are marked the same way, and leave with them.
//! The list depends on the directory Claude Code runs in, which adds the project's.
use crate::protocol::InitializeResponse;
use serde_json::Value;

/// A command as the prompt's first word runs it: `/<name>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    /// What it does, as its skill or command file says, with Claude Code's note of where it comes from: "(user)",
    /// "(project)".
    pub description: String,
    /// What it takes after its name ("<file>"); empty when nothing.
    pub argument_hint: String,
}

/// `reply`'s commands that aren't Claude Code's own, in its order.
pub fn decode(reply: &InitializeResponse) -> Vec<SlashCommand> {
    reply
        .commands
        .iter()
        .filter(|command| command["builtin"] != Value::Bool(true))
        .filter_map(|command| {
            let text = |key: &str| command[key].as_str().unwrap_or_default().to_owned();
            Some(SlashCommand {
                name: command["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())?
                    .to_owned(),
                description: text("description"),
                argument_hint: text("argumentHint"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reply(commands: Value) -> InitializeResponse {
        serde_json::from_value(json!({"commands": commands, "models": []})).unwrap()
    }

    /// The shape recorded from the pinned CLI: the user's skill, the project's command, and Claude Code's own.
    #[test]
    fn only_the_commands_that_arent_claude_codes_own_are_kept() {
        let commands = decode(&reply(json!([
            {"name": "userskill", "description": "Does a thing (user)", "argumentHint": "<thing>"},
            {"name": "projcmd", "description": "Does another (project)", "argumentHint": ""},
            {"name": "clear", "description": "Start a new session", "argumentHint": "[name]", "builtin": true, "aliases": ["reset"]},
            {"name": "simplify", "description": "A bundled skill", "argumentHint": "", "builtin": true},
        ])));
        assert_eq!(
            commands,
            vec![
                SlashCommand {
                    name: "userskill".into(),
                    description: "Does a thing (user)".into(),
                    argument_hint: "<thing>".into(),
                },
                SlashCommand {
                    name: "projcmd".into(),
                    description: "Does another (project)".into(),
                    argument_hint: String::new(),
                },
            ]
        );
    }

    #[test]
    fn a_command_without_a_name_is_left_out_and_missing_texts_are_empty() {
        let commands = decode(&reply(
            json!([{"description": "nameless"}, {"name": "bare"}]),
        ));
        assert_eq!(
            commands,
            vec![SlashCommand {
                name: "bare".into(),
                description: String::new(),
                argument_hint: String::new(),
            }]
        );
    }
}
