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
if "CARGO_MANIFEST_DIR" in os.environ:
    sys.exit("the parent's environment leaked in")
results = {}
results = {}
if os.environ.get("FAKE_CLI_RESULTS"):
    with open(os.environ["FAKE_CLI_RESULTS"]) as file:
        results = json.load(file)
# A setting in the results file overrides the environment's, for a test whose CLI's environment is fixed.
def setting(name):
    return results.get(name, os.environ.get(name))
connected = setting("FAKE_CLI_CONNECTED") == "1"
names = ["mcp__claude-artifacts__" + tool for tool in ["read_all_comments", "read_artifact", "list_artifacts", "get_artifact",
                                                            "reply_comment", "reply_shared_comment"]] if connected else []
emit({"type": "system", "subtype": "init", "tools": ["Bash"] + names,
      "mcp_servers": [{"name": "claude-artifacts", "status": "connected" if connected else "needs-auth"}]})
sys.stdin.readline()
if setting("FAKE_CLI_DIES") == "before answering":
    sys.exit("killed before answering")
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
    if tool.startswith("reply_") and setting("FAKE_CLI_DIES") == "before posting":
        sys.exit("killed before posting")
    if tool.startswith("reply_") and setting("FAKE_CLI_DIES") == "after posting":
        posted = answer["response"]["updatedInput"]
        key = "read_all_comments " + json.dumps({"slug": posted["slug"], "thread": posted["thread"]}, sort_keys=True)
        thread = json.loads(results[key])
        # As the connector shows a reply the user's Claude posted: the user's author id, no by_user.
        users = [c.get("author_id") for c in thread["thread"]["comments"] if c.get("by_user")]
        thread["thread"]["comments"].append({"id": "posted", "author_id": (users or ["u"])[0], "author_name": "Tal",
                                             "author_access": "owner", "text": posted["text"],
                                             "created_at": "2026-12-20T10:00:00Z", "author_role": "assistant"})
        results[key] = json.dumps(thread)
        with open(os.environ["FAKE_CLI_RESULTS"], "w") as file:
            json.dump(results, file)
        sys.exit("killed after posting")
    text = results.get(tool + " " + given, tool + " of " + given)
    answers.append({"type": "tool_result", "tool_use_id": block["id"], "content": [{"type": "text", "text": text}],
                    "is_error": block["input"].get("slug", "").startswith("missing")})
if answers:
    emit({"type": "user", "message": {"role": "user", "content": answers}})
    final = ask_model(messages + [{"role": "assistant", "content": turn["content"]}, {"role": "user", "content": answers}], tools)
    assert final["stop_reason"] == "end_turn", final
emit({"type": "result", "subtype": "success"})
for _ in sys.stdin:
    pass
