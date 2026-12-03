use serde_json::Value;

use crate::bash;
use crate::model::{Request, RuleId, Verdict};
use crate::rules;

/// Pure: the verdict depends only on the request.
pub fn decide(request: &Request) -> Verdict {
    let input = &request.tool_input;
    match request.tool_name.as_str() {
        "Bash" => match string_field(input, "command") {
            Some(command) => bash::decide(command),
            None => Verdict::unknown("Bash request without a command"),
        },
        "WebFetch" => web_fetch(input),
        "WebSearch" => Verdict::Approve,
        "Read" => read_only_file_tool(input, "file_path"),
        "Grep" | "Glob" => read_only_file_tool(input, "path"),
        "Edit" => Verdict::known(RuleId::ToolEdit),
        "Write" => Verdict::known(RuleId::ToolWrite),
        "AskUserQuestion" => Verdict::known(RuleId::ToolAskUserQuestion),
        "mcp__devora__subscribe" => devora_subscribe(input),
        "mcp__devora__list" | "mcp__devora__unsubscribe" => Verdict::Approve,
        other => Verdict::unknown(format!("unhandled tool {other}")),
    }
}

fn string_field<'a>(input: &'a Value, name: &str) -> Option<&'a str> {
    input.get(name)?.as_str()
}

/// A subscription to a command runs it, again and again, so the command is judged as a Bash call of it would be; so is
/// a pull request's, by the `gh api` call Devora makes for it; a timer runs nothing.
fn devora_subscribe(input: &Value) -> Verdict {
    match (input.get("command"), input.get("pull_request")) {
        (Some(Value::String(command)), _) => bash::decide(command),
        (None | Some(Value::Null), Some(Value::String(pull))) => match input.get("gh") {
            None | Some(Value::Null) => bash::decide(&format!("gh api {}", quoted(pull))),
            Some(Value::String(gh)) => {
                bash::decide(&format!("{} api {}", quoted(gh), quoted(pull)))
            }
            Some(_) => Verdict::unknown("Devora subscription with a gh that isn't text"),
        },
        (None | Some(Value::Null), None | Some(Value::Null)) => Verdict::Approve,
        _ => Verdict::unknown("Devora subscription with a command or pull request that isn't text"),
    }
}

/// `text` as one shell word.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Claude Code asks only for paths outside the workspace; of those, the temp directories are approved.
fn read_only_file_tool(input: &Value, field: &str) -> Verdict {
    let Some(path) = string_field(input, field) else {
        return Verdict::unknown(format!("read-only file tool without a {field}"));
    };
    let in_temp_dir = rules::TEMP_DIRS.iter().any(|dir| path.starts_with(dir));
    if in_temp_dir && !path.split('/').any(|segment| segment == "..") {
        Verdict::Approve
    } else {
        Verdict::unknown("read outside the temp directories")
    }
}

fn web_fetch(input: &Value) -> Verdict {
    let Some(url) = string_field(input, "url") else {
        return Verdict::unknown("WebFetch without a url");
    };
    let scheme = url
        .split_once(':')
        .map_or("", |(scheme, _)| scheme)
        .to_ascii_lowercase();
    match scheme.as_str() {
        "file" => Verdict::Deny {
            rule: RuleId::WebfetchFileUseRead,
        },
        "http" | "https" => Verdict::known(RuleId::WebfetchHttp),
        _ => Verdict::unknown(format!("WebFetch with scheme '{scheme}'")),
    }
}
