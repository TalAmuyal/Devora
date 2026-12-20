//! A stand-in for Claude Code that does what the real one does with the fake model: it asks the model, asks
//! permission for each tool call on stdin, and prints the connector's results as stream-json.

use std::collections::BTreeMap;
use std::path::Path;

use devora_artifacts::Cli;

/// The stand-in's behavior comes from its environment:
/// - `FAKE_CLI_CONNECTED`: "1" for a connected connector.
/// - `FAKE_CLI_DENY_SLUG`: a slug it asks about once more first, with another input, to see that ask refused.
/// - `FAKE_CLI_RESULTS`: a JSON file, read at each run, of each call's result text by "<tool> <input as sorted JSON>";
///   a call it doesn't list gets "<tool> of <input>". A call on the slug "missing" is refused.
const STAND_IN: &str = r#"
import json, os, sys, urllib.request

def emit(event):
    print(json.dumps(event), flush=True)

def ask_model(messages, tools):
    body = json.dumps({"model": "m", "stream": False, "tools": tools, "messages": messages}).encode()
    request = urllib.request.Request(os.environ["ANTHROPIC_BASE_URL"] + "/v1/messages", body,
                                     {"content-type": "application/json", "authorization": "Bearer secret"})
    return json.load(urllib.request.urlopen(request))

if os.environ.get("_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL") != "1" or os.environ.get("ENABLE_TOOL_SEARCH") != "false":
    sys.exit("the connector switches aren't set")
if "INHERITED" in os.environ:
    sys.exit("the parent's environment leaked in")
results = {}
if os.environ.get("FAKE_CLI_RESULTS"):
    with open(os.environ["FAKE_CLI_RESULTS"]) as file:
        results = json.load(file)
connected = os.environ["FAKE_CLI_CONNECTED"] == "1"
names = ["mcp__claude-artifacts__" + tool for tool in ["read_all_comments", "read_artifact", "list_artifacts", "get_artifact",
                                                            "reply_comment", "reply_shared_comment"]] if connected else []
emit({"type": "system", "subtype": "init", "tools": ["Bash"] + names,
      "mcp_servers": [{"name": "claude-artifacts", "status": "connected" if connected else "needs-auth"}]})
sys.stdin.readline()
tools = [{"name": name} for name in ["Bash"] + names]
messages = [{"role": "user", "content": "go"}]
turn = ask_model(messages, tools)
answers = []
for n, block in enumerate(b for b in turn["content"] if b["type"] == "tool_use"):
    inputs = [block["input"]]
    if block["input"].get("slug") == os.environ.get("FAKE_CLI_DENY_SLUG"):
        inputs.insert(0, {**block["input"], "slug": "someone-else"})
    for input in inputs:
        emit({"type": "control_request", "request_id": f"ask-{n}-{input.get('slug')}",
              "request": {"subtype": "can_use_tool", "tool_name": block["name"], "input": input}})
        answer = json.loads(sys.stdin.readline())["response"]
        allowed = answer["response"]["behavior"] == "allow"
        if input.get("slug") == "someone-else" and allowed:
            sys.exit("a call that wasn't planned was allowed")
    tool = block["name"].rsplit("__", 1)[1]
    given = json.dumps(answer["response"]["updatedInput"], sort_keys=True)
    text = results.get(tool + " " + given, tool + " of " + given)
    answers.append({"type": "tool_result", "tool_use_id": block["id"], "content": [{"type": "text", "text": text}],
                    "is_error": block["input"].get("slug") == "missing"})
if answers:
    emit({"type": "user", "message": {"role": "user", "content": answers}})
    final = ask_model(messages + [{"role": "assistant", "content": turn["content"]}, {"role": "user", "content": answers}], tools)
    assert final["stop_reason"] == "end_turn", final
emit({"type": "result", "subtype": "success"})
for _ in sys.stdin:
    pass
"#;

/// The stand-in, written to `directory`, as a run's CLI.
pub fn stand_in(directory: &Path, connected: bool, deny_slug: &str, results: Option<&Path>) -> Cli {
    let program = directory.join("claude");
    devora_test_programs::write_python_program(&program, STAND_IN);
    std::env::set_var("INHERITED", "1");
    let mut environment = BTreeMap::from([
        (
            "FAKE_CLI_CONNECTED".to_owned(),
            if connected { "1" } else { "0" }.to_owned(),
        ),
        ("FAKE_CLI_DENY_SLUG".to_owned(), deny_slug.to_owned()),
    ]);
    if let Some(results) = results {
        environment.insert("FAKE_CLI_RESULTS".to_owned(), results.display().to_string());
    }
    Cli {
        program,
        environment,
    }
}
