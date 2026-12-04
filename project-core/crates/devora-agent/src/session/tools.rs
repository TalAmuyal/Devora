//! The tools Devora serves to an agent from its own process (ADR-009's amendment): one tool server, `SERVER`,
//! declared to the CLI at launch and in `initialize`, which the CLI then talks to over `mcp_message`.
//!
//! The session worker answers the handshake and the tool list here, from the tools its launch was given. A call goes
//! up to the session's owner (`SessionEvent::McpRequested`), which answers it (`SessionHandle::answer_mcp`, with
//! `Call::answer`). A message for a server that isn't Devora's reaches the owner whole.
//!
//! The main agent's call is judged by Judgess, which judges a subscription's command as it would a Bash call of it and
//! approves a call that runs nothing (a timer, `list`, `unsubscribe`); what it leaves alone goes to the CLI's
//! permission flow, in auto mode its classifier. The CLI lists
//! the tools to the agent's subagents too, with no way to hide them, but marks a subagent's call (`agent_id` in the
//! hook's input), and the hook refuses those: the tools are the main agent's to use.
//!
//! The CLI defers a server's tools by default, showing the agent only their names until it searches for one, so each
//! tool is marked to load with its description, and the handshake carries `INSTRUCTIONS`, which the CLI gives the
//! agent as the server's own.
//!
//! When the CLI asks the user about one of the tools, the "always allow" rule it suggests is the whole tool, which
//! would let every later subscription through whatever its command, so the question goes to the user without it.
//! The pinned-CLI suite asserts each of these.

use crate::protocol::PermissionRequest;
use serde_json::{json, Value};

/// The server's name, which the CLI prefixes its tools with: `mcp__devora__<tool>`.
pub const SERVER: &str = "devora";

/// What the tools are for, told to the agent by the CLI as this server's instructions.
const INSTRUCTIONS: &str = "These tools subscribe you to notifications: a command Devora runs for you, each line it \
    prints reaching you as a notification, a GitHub pull request, or a timer. Devora keeps a subscription across \
    pauses and restarts and delivers when you are idle. Prefer them to a background process you would have to keep \
    alive, and to a scheduled wake-up, for anything you wait on. To open a pull request, prefer `submit_pr`, which \
    subscribes you to it at once.";

const REFUSED_FOR_SUBAGENTS: &str =
    "Only the main agent may use Devora's tools; a subagent can't. Ask the agent that started you to do it.";

/// One tool: its name, what it is for (which the agent reads), and its input's JSON Schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// The CLI's `--mcp-config` declaring the server as one that lives in its host.
pub(super) fn config() -> String {
    json!({"mcpServers": {SERVER: {"type": "sdk", "name": SERVER}}}).to_string()
}

/// The answer to the CLI's `message` for the server, when it is the worker's to give: the handshake, a
/// notification's acknowledgement, the tool list. None for a call, which the session's owner answers.
pub(super) fn answer(message: &Value, tools: &[Tool]) -> Option<Value> {
    let result = match message["method"].as_str()? {
        "initialize" => json!({
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
            "instructions": INSTRUCTIONS,
        }),
        "tools/list" => json!({"tools": tools.iter().map(|tool| json!({
            "name": tool.name, "description": tool.description, "inputSchema": tool.input_schema,
            "_meta": {"anthropic/alwaysLoad": true},
        })).collect::<Vec<_>>()}),
        "tools/call" => return None,
        // A notification, which has no ID, or a method this server doesn't have.
        _ if message.get("id").is_none() => return Some(json!({"jsonrpc": "2.0", "result": {}})),
        method => {
            return Some(json!({"jsonrpc": "2.0", "id": message["id"],
                "error": {"code": -32601, "message": format!("{SERVER} has no method {method}")}}))
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}))
}

/// The PreToolUse hook's refusal of a subagent's call of one of the server's tools. None for the main agent's call
/// and for any other tool, which Judgess judges.
pub(super) fn refusal(input: &Value) -> Option<Value> {
    input["tool_name"]
        .as_str()?
        .strip_prefix(&format!("mcp__{SERVER}__"))?;
    input
        .get("agent_id")
        .is_some_and(|id| !id.is_null())
        .then(|| {
            json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse", "permissionDecision": "deny",
                "permissionDecisionReason": REFUSED_FOR_SUBAGENTS,
            }})
        })
}

/// `question` without the CLI's suggested "always allow" rule when it is about one of the server's tools.
pub(super) fn without_standing_rule(mut question: PermissionRequest) -> PermissionRequest {
    if question.tool_name.starts_with(&format!("mcp__{SERVER}__")) {
        question.extra.remove("permission_suggestions");
    }
    question
}

/// A call of one of the server's tools, as the CLI sends it.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    id: Value,
    pub tool: String,
    pub arguments: Value,
}

impl Call {
    /// None when `message`, sent to `server_name`, isn't a call of one of this server's tools.
    pub fn read(server_name: &str, message: &Value) -> Option<Self> {
        (server_name == SERVER && message["method"] == "tools/call").then(|| Self {
            id: message["id"].clone(),
            tool: message["params"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            arguments: message["params"]["arguments"].clone(),
        })
    }

    /// The call's answer for `SessionHandle::answer_mcp`: what the tool says to the agent, or why it refused.
    pub fn answer(&self, outcome: Result<String, String>) -> Value {
        let (text, is_error) = match outcome {
            Ok(text) => (text, false),
            Err(refusal) => (refusal, true),
        };
        json!({"jsonrpc": "2.0", "id": self.id, "result": {
            "content": [{"type": "text", "text": text}], "isError": is_error,
        }})
    }
}

#[cfg(test)]
mod tests {
    use super::{answer, refusal, without_standing_rule, Call, Tool, SERVER};
    use crate::protocol::PermissionRequest;
    use serde_json::json;

    fn tools() -> Vec<Tool> {
        vec![Tool {
            name: "subscribe".into(),
            description: "Subscribe to events.".into(),
            input_schema: json!({"type": "object"}),
        }]
    }

    #[test]
    fn the_worker_answers_the_handshake_and_the_tool_list_and_leaves_a_call_to_the_owner() {
        let hello = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}});
        let greeted = answer(&hello, &tools()).unwrap();
        assert_eq!(greeted["id"], 0);
        assert_eq!(greeted["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(greeted["result"]["serverInfo"]["name"], SERVER);
        assert!(greeted["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Prefer them to a background process"));

        let noted = answer(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            &tools(),
        )
        .unwrap();
        assert!(noted.get("id").is_none());

        let listed = answer(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            &tools(),
        )
        .unwrap();
        assert_eq!(listed["result"]["tools"][0]["name"], "subscribe");
        assert_eq!(
            listed["result"]["tools"][0]["_meta"]["anthropic/alwaysLoad"],
            true
        );
        assert_eq!(
            listed["result"]["tools"][0]["inputSchema"]["type"],
            "object"
        );

        let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"subscribe","arguments":{"at":"x"}}});
        assert_eq!(answer(&call, &tools()), None);
        let read = Call::read(SERVER, &call).unwrap();
        assert_eq!(
            (read.tool.as_str(), &read.arguments),
            ("subscribe", &json!({"at":"x"}))
        );
        assert_eq!(Call::read("another", &call), None);
        let refused = read.answer(Err("no".into()));
        assert_eq!(refused["id"], 2);
        assert_eq!(refused["result"]["isError"], true);
        assert_eq!(
            read.answer(Ok("done".into()))["result"]["content"][0]["text"],
            "done"
        );

        let unknown = answer(
            &json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
            &tools(),
        )
        .unwrap();
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn the_hook_refuses_a_subagents_call_and_leaves_the_main_agents_and_other_tools_to_judgess() {
        let refused = refusal(&json!({"tool_name":"mcp__devora__subscribe","agent_id":"a1","agent_type":"general-purpose"}))
            .unwrap();
        assert_eq!(refused["hookSpecificOutput"]["permissionDecision"], "deny");
        assert!(refused["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .contains("Only the main agent"));
        assert_eq!(
            refusal(&json!({"tool_name":"mcp__devora__subscribe","tool_input":{}})),
            None
        );
        assert_eq!(refusal(&json!({"tool_name":"Bash","agent_id":"a1"})), None);
        assert_eq!(
            refusal(&json!({"tool_name":"mcp__other__subscribe","agent_id":"a1"})),
            None
        );
    }

    #[test]
    fn a_question_about_a_devora_tool_offers_no_rule_to_always_allow_it() {
        let question = |tool: &str| -> PermissionRequest {
            serde_json::from_value(
                json!({"tool_name": tool, "input": {"command": "./watch"}, "tool_use_id": "t1",
                "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": tool}],
                    "behavior": "allow", "destination": "localSettings"}]}),
            )
            .unwrap()
        };
        assert_eq!(
            without_standing_rule(question("mcp__devora__subscribe")).permission_suggestions(),
            None
        );
        assert!(without_standing_rule(question("Bash"))
            .permission_suggestions()
            .is_some_and(|rules| !rules.is_empty()));
    }
}
