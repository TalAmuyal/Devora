#!/usr/bin/env python3
"""Deterministic subprocess peer using the recorded Claude wire contract."""
import copy
import json
import os
import pathlib
import re
import subprocess
import sys
import time

# A prompt by its short name: what the UI tests type, the prompt it stands for.
SHORTHANDS = {
    "subscribe-nightly": 'devora-tool:subscribe {"subject":"Nightly build","command":"sleep 600","every_seconds":3600}',
    "tell-user-markdown": 'devora-tool:message_user {"kind": "fyi", "subject": "Build 7 failed", "body": "**Build 7 failed** in `tests/inbox`: see [the run](https://example.invalid/runs/7).\\n\\n- one flaky test\\n- one real failure\\n\\nThe logs are in [the logs folder](file:///tmp)."}',
    "ask-user": 'devora-tool:message_user {"kind":"question","subject":"What next?","body":"#349 is merged. What should I pick up?"}',
}

args = sys.argv[1:]
def argument(name):
    return args[args.index(name) + 1]

# A probe (`devora_agent::models::discover`) runs no session, so it has neither.
session_flag = next((flag for flag in ("--resume", "--session-id") if flag in args), None)
session_id = argument(session_flag) if session_flag else None
root = pathlib.Path(os.environ["DEVORA_FAKE_FIXTURES"])
recording = [json.loads(line) for line in (root / "basic.jsonl").read_text().splitlines()]
def recorded(kind):
    return copy.deepcopy(next(row["msg"] for row in recording
        if isinstance(row.get("msg"), dict) and row["msg"].get("type") == kind))

# The version of the recording it answers with, as a real CLI's `--version` agrees with its own initialize reply: the core
# caches the model list per CLI version, and a fake that disagreed would never be served from that cache.
if "--version" in sys.argv:
    recorded_version = recorded("control_response")["response"]["response"]["claude_code_version"]
    print(os.environ.get("DEVORA_FAKE_VERSION", f"{recorded_version} (Claude Code)"))
    sys.exit(0)

def report(value):
    with open(os.environ["DEVORA_FAKE_REPORT"], "a") as stream:
        stream.write(json.dumps(value) + "\n")

# With DEVORA_FAKE_CONTEXT_WINDOW, results report that window (tokens) for every model, instead of the recording's
# 1,000,000, which its turns fill about 2% of: at 100000, about 18%, over the compaction threshold's floor of 10%.
def emit(value):
    if isinstance(value, dict) and "session_id" in value:
        value["session_id"] = session_id
    window = os.environ.get("DEVORA_FAKE_CONTEXT_WINDOW")
    if window and isinstance(value, dict) and value.get("type") == "result":
        for usage in value.get("modelUsage", {}).values():
            usage["contextWindow"] = int(window)
    print(json.dumps(value), flush=True)

def unrequested_interrupted_result():
    value = recorded("result")
    value.update(subtype="error_during_execution", is_error=True, terminal_reason="aborted_streaming",
        num_turns=1, origin={"kind":"task-notification"})
    value.pop("user_message_uuids", None)
    emit(value)

# With DEVORA_FAKE_SESSION_START_HOOKS, it runs the inline settings' SessionStart hooks for `source`, and reports what
# each printed.
def session_start_hooks(source):
    if not os.environ.get("DEVORA_FAKE_SESSION_START_HOOKS") or "--settings" not in args:
        return
    hook_input = json.dumps({"hook_event_name":"SessionStart","source":source})
    for group in json.loads(argument("--settings")).get("hooks", {}).get("SessionStart", []):
        for hook in group.get("hooks", []):
            ran = subprocess.run(["/bin/sh", "-c", hook["command"]], input=hook_input, capture_output=True, text=True, timeout=30)
            report({"kind":"session-start-hook","source":source,"command":hook["command"],"code":ran.returncode,
                "stdout":ran.stdout,"stderr":ran.stderr})

def lifecycle(command, state):
    # Where a prompt is, by the ID it was sent with: queued, started (the agent has it), completed (its turn ended).
    emit({"type":"command_lifecycle","command_uuid":command,"state":state,"session_id":session_id,"uuid":str(time.time())})

# With DEVORA_FAKE_TOO_LONG (prompt prefixes, "|"-separated), the API refuses those prompts as longer than the
# context window: the pinned CLI's synthetic reply and its error result (session_cli.rs asserts terminal_reason).
def prompt_too_long():
    assistant = recorded("assistant")
    assistant["message"].update(model="<synthetic>", content=[{"type":"text","text":"Prompt is too long"}])
    emit(assistant)
    value = recorded("result")
    value.update(subtype="success", is_error=True, result="Prompt is too long", terminal_reason="prompt_too_long",
        api_error_status=400, api_error_type="invalid_request_error")
    value["user_message_uuids"] = [sent_turn]
    emit(value)
    lifecycle(sent_turn, "completed")

# With DEVORA_FAKE_PLAN, the CLI reports a plan's limits as the pinned CLI does on that setup: its initialize names a
# subscription login and lists get_usage, a rate_limit_event comes before each result, and get_usage is answered.
# - "max": the 5-hour and 7-day windows (DEVORA_FAKE_PLAN_FIVE_HOUR, in percent, else 24) and a per-model one.
# - "max-silent": the same, but get_usage is never answered.
# - "max-old": the same windows, from a CLI that doesn't list get_usage: the rate_limit_event is all it reports.
# - "enterprise": no windows, only extra usage, in use.
# - "no-limits": a provider with no limits of its own, under the same login: a bare status, and get_usage has none.
plan = os.environ.get("DEVORA_FAKE_PLAN")
five_hour = float(os.environ.get("DEVORA_FAKE_PLAN_FIVE_HOUR", "24"))
FIVE_HOUR_RESET, WEEK_RESET, MONTH_RESET = 1893477600, 1893888000, 1896134400

def iso(seconds):
    return time.strftime("%Y-%m-%dT%H:%M:%S+00:00", time.gmtime(seconds))

def rate_limit_event():
    if plan in ("max", "max-silent", "max-old"):
        info = {"status":"allowed","resetsAt":FIVE_HOUR_RESET,"rateLimitType":"five_hour","overageStatus":"rejected",
            "overageDisabledReason":"org_level_disabled","isUsingOverage":False,"unifiedWindows":{
                "five_hour":{"utilization":five_hour / 100,"resetsAt":FIVE_HOUR_RESET,"status":"allowed"},
                "seven_day":{"utilization":0.45,"resetsAt":WEEK_RESET,"status":"allowed"},
                "seven_day_overage_included":{"utilization":0.12,"resetsAt":WEEK_RESET,"status":"allowed"}}}
    elif plan == "enterprise":
        info = {"status":"allowed","resetsAt":MONTH_RESET,"rateLimitType":"overage","overageStatus":"allowed",
            "overageResetsAt":MONTH_RESET,"isUsingOverage":False,"overageInUse":True}
    else:
        info = {"status":"allowed","isUsingOverage":False}
    emit({"type":"rate_limit_event","rate_limit_info":info,"uuid":"rate-limit","session_id":session_id})

def usage_reply():
    limits = None
    if plan == "max":
        limits = {"five_hour":{"utilization":five_hour,"resets_at":iso(FIVE_HOUR_RESET)},
            "seven_day":{"utilization":45,"resets_at":iso(WEEK_RESET)},
            "model_scoped":[{"display_name":"Fable","utilization":12,"resets_at":iso(WEEK_RESET)}]}
    return {"session":{"total_cost_usd":0.25,"model_usage":{}},
        "subscription_type":"enterprise" if plan == "enterprise" else "max",
        "rate_limits_available":True,"rate_limits":limits,"behaviors":None}

# With DEVORA_FAKE_COST, each turn costs that many dollars, and a result reports the session's total so far as the CLI does: kept per session beside the report, so a process resuming the session reports what it cost before too.
# Its models' costBasis is DEVORA_FAKE_COST_BASIS, else "list".
def session_cost(value):
    cost = os.environ.get("DEVORA_FAKE_COST")
    if not cost:
        return
    kept = pathlib.Path(os.environ["DEVORA_FAKE_REPORT"]).with_name(f"cost-{session_id}")
    total = (float(kept.read_text()) if kept.exists() else 0) + float(cost)
    kept.write_text(str(total))
    value["total_cost_usd"] = total
    for usage in value.get("modelUsage", {}).values():
        usage["costUSD"] = float(cost)
        usage["costBasis"] = os.environ.get("DEVORA_FAKE_COST_BASIS", "list")

sent_turn = None
def result(interrupted=False):
    if plan:
        rate_limit_event()
    value = recorded("result")
    session_cost(value)
    if interrupted:
        value.update(subtype="error_during_execution", is_error=True, terminal_reason="aborted_streaming")
    value["user_message_uuids"] = [sent_turn]
    emit(value)
    if sent_turn:
        lifecycle(sent_turn, "completed")

# With DEVORA_FAKE_FOLDED_WAITS, a prompt sent into a turn of the CLI's own waits, queued, until the agent's next step
# (the test's `step` cue), as the CLI's does until the tool call in progress ends.
held = None

def unrequested_result():
    # What the CLI emits for a turn it starts itself (background work finishing),
    # or for a resume after a kill: a result naming no user message.
    value = recorded("result")
    value.update(num_turns=0, origin={"kind":"task-notification"})
    value.pop("user_message_uuids", None)
    emit(value)

def save(message):
    # Claude's saved session, where an accepted user turn keeps its uuid. Only
    # with CLAUDE_CONFIG_DIR, so a run never writes into a real ~/.claude.
    config = os.environ.get("CLAUDE_CONFIG_DIR")
    if config:
        project = pathlib.Path(config) / "projects" / "fake-project"
        project.mkdir(parents=True, exist_ok=True)
        with open(project / f"{session_id}.jsonl", "a") as stream:
            stream.write(json.dumps({"type":"user","uuid":message.get("uuid"),"message":message["message"]}) + "\n")

import threading
output = threading.Lock()
background = []
# A stopped subagent's notification turn, running until it's interrupted.
notification_turn = False
# Set once a prompt read with the `race` cue has opened a turn of the CLI's own, which `own_turns` then runs.
raced = threading.Event()

def background_changed():
    emit({"type":"system","subtype":"background_tasks_changed","session_id":session_id,"tasks":list(background)})

def start_notification_turn():
    global notification_turn
    with output:
        notification_turn = True
        report({"kind":"notification_turn"})
        emit(recorded("system"))
        emit(recorded("stream_event"))

def own_turns(directory):
    """Turns the CLI starts itself, as when a background task reports, on the test's cues in `directory`: `start` opens
    one, then `end` ends it with a result naming no user message, `crash` kills the CLI during it, or `step` gives the
    agent the prompt held in it (`held`), which then ends the turn as that prompt's. `race`, read with the next prompt,
    opens one just before that prompt is read; `hold`, read with the next prompt joining one, holds that prompt as
    DEVORA_FAKE_FOLDED_WAITS holds every such prompt."""
    global notification_turn, held, sent_turn
    def cue(*names):
        while True:
            if "start" in names and raced.is_set():
                raced.clear()
                return "raced"
            for name in names:
                if (directory / name).exists():
                    (directory / name).unlink()
                    return name
            time.sleep(0.01)
    while True:
        if cue("start") == "start":
            start_notification_turn()
        name = cue("end", "crash", "step")
        if name == "crash":
            os._exit(70)
        if name == "step":
            # The prompt to give may still be on its way in: the agent gets it, never nothing. None held within 5 s
            # (well inside a test's own wait) means the test cued `step` without one, which the report names.
            deadline = time.monotonic() + 5
            while held is None:
                if time.monotonic() > deadline:
                    report({"kind":"step_without_held"})
                    os._exit(71)
                time.sleep(0.01)
            with output:
                notification_turn = False
                sent_turn, held = held, None
                lifecycle(sent_turn, "started")
                emit(recorded("assistant"))
                result()
            continue
        with output:
            # A prompt sent during the turn was folded into it and already answered it.
            if notification_turn:
                notification_turn = False
                report({"kind":"own_turn_ended"})
                unrequested_result()

if os.environ.get("DEVORA_FAKE_OWN_TURNS"):
    threading.Thread(target=own_turns, args=(pathlib.Path(os.environ["DEVORA_FAKE_OWN_TURNS"]),), daemon=True).start()

def question():
    emit({"type":"control_request","request_id":"question","request":{
        "subtype":"can_use_tool","tool_name":"Bash","input":{"command":"custom-tool"},
        "tool_use_id":"tool-1","decision_reason":"Ask rule",
        "permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"custom-tool"}],
            "behavior":"allow","destination":"localSettings"}]}})

# A call of one of Devora's own tools under way (the `devora-tool:` prompts): what is called, and whether the hook
# has been asked ("hook") or the server has ("call").
tool_call = None
ignore_interrupt = False
visual_tool = False
reply_after_answer = False
report({"kind":"start","args":args,"environment":dict(os.environ),"cwd":os.getcwd(),"pid":os.getpid()})
for line in sys.stdin:
    message = json.loads(line)
    kind = message["type"]
    if kind == "control_request":
        request = message["request"]
        subtype = request["subtype"]
        report({"kind":subtype, **({"model":request["model"]} if subtype == "set_model" else {}),
            **({"settings":request["settings"]} if subtype == "apply_flag_settings" else {})})
        if subtype == "interrupt" and ignore_interrupt:
            continue
        if subtype == "stop_task":
            task_id = request["task_id"]
            report({"kind":"stop_task","task_id":task_id})
            if os.environ.get("DEVORA_FAKE_STOP_FAILS") == task_id:
                emit({"type":"control_response","response":{"subtype":"error","request_id":message["request_id"],"error":"the task won't stop"}})
                continue
            task = next(task for task in background if task["task_id"] == task_id)
            background.remove(task)
            emit({"type":"control_response","response":{"subtype":"success","request_id":message["request_id"],"response":{}}})
            emit({"type":"system","subtype":"task_notification","session_id":session_id,"task_id":task_id,"status":"stopped"})
            background_changed()
            if task["task_type"] == "local_agent":
                # As the CLI does: a turn of its own about the stopped subagent, here
                # optionally starting only after a delay.
                delay = float(os.environ.get("DEVORA_FAKE_AGENT_TURN_DELAY", "0"))
                threading.Timer(delay, start_notification_turn).start()
            continue
        if subtype == "set_model" and request.get("model") == "hang":
            emit({"type":"fake_control_waiting"})
            continue
        if subtype == "apply_flag_settings":
            # As the CLI answers it: a success with no `response`, and an error only when it can't take the request at all.
            refused = os.environ.get("DEVORA_FAKE_EFFORT_REFUSED")
            if refused and request.get("settings", {}).get("effortLevel") == refused:
                emit({"type":"control_response","response":{"subtype":"error","request_id":message["request_id"],"error":"effort refused"}})
            else:
                emit({"type":"control_response","response":{"subtype":"success","request_id":message["request_id"]}})
            continue
        if subtype == "get_usage":
            report({"kind":"get_usage_asked","skip_behaviors":request.get("skip_behaviors")})
            if plan != "max-silent":
                emit({"type":"control_response","response":{"subtype":"success","request_id":message["request_id"],
                    "response":usage_reply()}})
            continue
        if subtype == "set_model" and request.get("model") == "refused":
            emit({"type":"control_response","response":{"subtype":"error","request_id":message["request_id"],"error":"model refused"}})
            continue
        if subtype == "initialize":
            if session_id is None and os.environ.get("DEVORA_FAKE_PROBE_STALL"):
                # A model lookup that never gets its answer, for ending it from outside.
                report({"kind":"probe-stalled","pid":os.getpid()})
                continue
            if os.environ.get("DEVORA_FAKE_INIT_ERROR"):
                emit({"type":"control_response","response":{"subtype":"error","request_id":message["request_id"],"error":"initialize refused"}})
                continue
            # As the CLI holds back its initialize reply until the SessionStart hooks have finished.
            session_start_hooks("resume" if session_flag == "--resume" else "startup")
            response = recorded("control_response")
            response["response"]["request_id"] = message["request_id"]
            # A directory with project commands lists them, as the pinned CLI does (with its own `clear`, marked
            # `builtin`), and reports the lookup, for counting them.
            commands_dir = pathlib.Path.cwd() / ".claude" / "commands"
            if commands_dir.is_dir():
                response["response"]["response"]["commands"] = [
                    {"name": path.stem, "description": f"{path.stem} (project)", "argumentHint": ""}
                    for path in sorted(commands_dir.glob("*.md"))] + [
                    {"name": "clear", "description": "Start a new session", "argumentHint": "[name]", "builtin": True}]
                report({"kind": "commands-listed", "cwd": str(pathlib.Path.cwd())})
            # Models the recording doesn't list (another provider's, under its own IDs), from a JSON file of entries.
            extra_models = pathlib.Path(os.environ.get("DEVORA_FAKE_MODELS", "/nonexistent"))
            if extra_models.exists():
                response["response"]["response"]["models"] += json.loads(extra_models.read_text())
            # Run under the name DEVORA_FAKE_GATEWAY names (a link to this script), it lists what a gateway would: no Opus
            # (neither `opus` nor `default`, which resolves to it), and four models of its own.
            if os.path.basename(sys.argv[0]) == os.environ.get("DEVORA_FAKE_GATEWAY"):
                models = response["response"]["response"]["models"]
                models[:] = [model for model in models if model["value"] not in ("opus", "default")] + [
                    {"value": id, "resolvedModel": id, "displayName": id}
                    for id in ("gateway/sonnet-fast", "gateway/sonnet-long", "gateway/haiku-cheap", "gateway/local")]
            if plan:
                response["response"]["response"]["account"] = {"email":"user@example.invalid",
                    "organization":"Example Organization","apiProvider":"firstParty",
                    "subscriptionType":"Claude Enterprise" if plan == "enterprise" else "Claude Max"}
                if plan != "max-old":
                    response["response"]["response"]["capabilities"] = ["get_usage_detached_v1"]
            emit(response)
            # As the CLI does with a server its host declares (`sdkMcpServers`): it greets it and asks for its tools.
            for server in request.get("sdkMcpServers", []):
                emit({"type":"control_request","request_id":"devora-hello","request":{"subtype":"mcp_message","server_name":server,
                    "message":{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{}}}}})
                emit({"type":"control_request","request_id":"devora-tools","request":{"subtype":"mcp_message","server_name":server,
                    "message":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}})
            if os.environ.get("DEVORA_FAKE_CRASH_UNUSED"):
                marker = pathlib.Path(os.environ["DEVORA_FAKE_CRASH_UNUSED"])
                if not marker.exists():
                    marker.touch()
                    os._exit(70)
        else:
            emit({"type":"control_response","response":{"subtype":"success","request_id":message["request_id"],
                "response":{"subtype":subtype,"mode":request.get("mode"),"model":request.get("model")}}})
            if subtype == "interrupt" and notification_turn:
                notification_turn = False
                unrequested_interrupted_result()
            elif subtype == "interrupt":
                result(True)
    elif kind == "control_response" and message["response"].get("request_id") == "devora-tools":
        # The tools Devora's server lists at the session's start, as the CLI asks for them.
        listed = message["response"].get("response", {}).get("mcp_response", {}).get("result", {}).get("tools", [])
        report({"kind":"tools_listed","tools":[tool["name"] for tool in listed]})
    elif kind == "control_response" and message["response"].get("request_id") == "devora-hello":
        pass
    elif kind == "control_response" and tool_call and tool_call["stage"] == "hook":
        # As the CLI does: the hook allows the call, which then goes to the server, or refuses it, which the agent is
        # told. A call the hook leaves to the permission flow goes through here, standing in for the user's allow.
        decided = message["response"].get("response", {}).get("hookSpecificOutput", {})
        if decided.get("permissionDecision") in (None, "allow"):
            tool_call["stage"] = "call"
            emit({"type":"control_request","request_id":"devora-call","request":{"subtype":"mcp_message","server_name":"devora",
                "message":{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":tool_call["name"],
                    "arguments":tool_call["arguments"],"_meta":{"claudecode/toolUseId":"tool-devora"}}}}})
        else:
            report({"kind":"tool_refused","decision":decided.get("permissionDecision"),"reason":decided.get("permissionDecisionReason")})
            tool_call = None
            result()
    elif kind == "control_response" and tool_call and tool_call["stage"] == "call":
        answered = message["response"].get("response", {}).get("mcp_response", {}).get("result", {})
        report({"kind":"tool_answered","tool":tool_call["name"],"is_error":answered.get("isError"),
            "text":"".join(part.get("text", "") for part in answered.get("content", []))})
        tool_call = None
        result()
    elif kind == "control_response":
        if visual_tool:
            emit({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"visual-tool","content":"Visual tool result"}]}})
            visual_tool = False
        emit({"type":"fake_answer","answer":message["response"].get("response", {"error":message["response"].get("error")})})
        if reply_after_answer:
            reply_after_answer = False
            emit(recorded("assistant"))
        result()
    elif kind == "user":
        report({"kind":"user","message":message["message"],"uuid":message.get("uuid")})
        # The `race` cue: the CLI starts a turn of its own just before it reads the prompt, which then joins it.
        cues = os.environ.get("DEVORA_FAKE_OWN_TURNS")
        if cues and (pathlib.Path(cues) / "race").exists():
            (pathlib.Path(cues) / "race").unlink()
            start_notification_turn()
            raced.set()
        # As the CLI does, a prompt sent during a turn it started itself joins that turn, whose one result answers the
        # prompt, and opens no turn of its own (probed on the pinned CLI).
        with output:
            folded = notification_turn
            hold = cues and (pathlib.Path(cues) / "hold").exists()
            if folded and hold:
                (pathlib.Path(cues) / "hold").unlink()
            waits = folded and bool(os.environ.get("DEVORA_FAKE_FOLDED_WAITS") or hold)
            notification_turn = notification_turn and waits
            lifecycle(message.get("uuid"), "queued")
            if waits:
                held = message.get("uuid")
                report({"kind":"held","uuid":held})
            else:
                lifecycle(message.get("uuid"), "started")
        if waits:
            continue
        sent_turn = message.get("uuid")
        text = message["message"]["content"]
        # Short names for long prompts, since XCUITest's typing of a long line can time out on a busy machine.
        text = SHORTHANDS.get(text, text) if isinstance(text, str) else text
        # A batch of notifications Devora delivers.
        batch = isinstance(text, str) and re.match(r"\d+ notifications? for you\.", text) is not None
        # Dies once on Devora's restart notice or on a batch of notifications, before or after saving it, as a crash
        # mid-delivery would.
        marker = os.environ.get("DEVORA_FAKE_NOTICE_CRASH")
        crash = ((batch or isinstance(text, str) and text.startswith("Devora restarted your session"))
            and marker and not pathlib.Path(marker).exists())
        # DEVORA_FAKE_BATCH_HANGS: a batch's turn never ends, not even on an interrupt, so only a forced stop ends
        # it; "unsaved" leaves it out of the saved session too, as a CLI stopped before it wrote the turn would.
        hangs = batch and os.environ.get("DEVORA_FAKE_BATCH_HANGS")
        if (not crash or os.environ.get("DEVORA_FAKE_NOTICE_SAVED")) and hangs != "unsaved":
            save(message)
        if crash:
            pathlib.Path(marker).touch()
            os._exit(70)
        # As the CLI does, `init` opens each turn, and nothing else sends one (the recordings).
        if not folded:
            emit(recorded("system"))
        # DEVORA_FAKE_GATE ("<prompt prefix>|<path>"): a prompt with that prefix is answered only once the file exists,
        # so a test can keep a turn of Devora's running while it acts.
        gate = os.environ.get("DEVORA_FAKE_GATE")
        if gate and text.startswith(gate.split("|", 1)[0]):
            opened = pathlib.Path(gate.split("|", 1)[1])
            deadline = time.time() + 60
            while not opened.exists() and time.time() < deadline:
                time.sleep(0.01)
        too_long = os.environ.get("DEVORA_FAKE_TOO_LONG")
        if too_long and any(text.startswith(prefix) for prefix in too_long.split("|")):
            prompt_too_long()
        elif hangs:
            ignore_interrupt = True
            emit(recorded("stream_event"))
            emit({"type":"fake_stream_ready"})
        elif text == "permission":
            question()
        elif text == "permission-then-reply":
            question()
            reply_after_answer = True
        elif text == "cancel-permission":
            question()
            emit({"type":"control_cancel_request","request_id":"question"})
            result()
        elif text == "chat-fixture":
            assistant = recorded("assistant")
            assistant["message"]["content"] = [
                {"type":"thinking","thinking":"A collapsed thought","signature":"test-signature"},
                {"type":"text","text":"A visible answer"},
                {"type":"tool_use","id":"visual-tool","name":"Bash","input":{"command":"pwd"}}]
            emit(assistant)
            visual_tool = True
            emit({"type":"control_request","request_id":"visual-hook","request":{
                "subtype":"hook_callback","callback_id":"devora-judgess","tool_use_id":"visual-tool",
                "input":{"tool_name":"Bash","tool_input":{"command":"pwd"},"cwd":os.getcwd()}}})
        elif text.startswith("history:"):
            # A long transcript in one turn: one assistant message per "History turn <n>".
            for turn in range(int(text[8:])):
                assistant = recorded("assistant")
                assistant["message"]["id"] = f"history-{turn}"
                assistant["message"]["content"] = [{"type":"text","text":f"History turn {turn}"}]
                emit(assistant)
            result()
        elif text.startswith("tools:"):
            # A turn of tool calls, each with its result, then a reply: a transcript that is nearly all system messages.
            for call in range(int(text[6:])):
                assistant = recorded("assistant")
                assistant["message"]["id"] = f"tools-{call}"
                assistant["message"]["content"] = [{"type":"tool_use","id":f"tools-{call}","name":"Read","input":{"file_path":f"file-{call}"}}]
                emit(assistant)
                emit({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":f"tools-{call}","content":"read"}]}})
            assistant = recorded("assistant")
            assistant["message"]["id"] = "tools-done"
            assistant["message"]["content"] = [{"type":"text","text":"Done with the tools"}]
            emit(assistant)
            result()
        elif text == "paragraphs":
            # A reply of three paragraphs, for a selection across them.
            assistant = recorded("assistant")
            assistant["message"]["id"] = "paragraphs"
            assistant["message"]["content"] = [{"type":"text","text":"First paragraph of the reply.\n\nSecond paragraph, in the middle.\n\nThird paragraph at the end."}]
            emit(assistant)
            result()
        elif text == "small-code":
            # A reply with a short code block, for its copy button.
            assistant = recorded("assistant")
            assistant["message"]["id"] = "small-code"
            assistant["message"]["content"] = [{"type":"text","text":"Small code:\n\n```sh\necho 'copied  as written'\n```"}]
            emit(assistant)
            result()
        elif text == "wide-table":
            # A table much wider than any transcript, which scrolls sideways, for scrolling over it.
            header = "| " + " | ".join(f"column {n}" for n in range(40)) + " |"
            rule = "|" + "---|" * 40
            rows = "\n".join("| " + " | ".join(f"row {r} wide cell" for _ in range(40)) + " |" for r in range(15))
            assistant = recorded("assistant")
            assistant["message"]["id"] = "wide-table"
            assistant["message"]["content"] = [{"type":"text","text":f"Wide table:\n\n{header}\n{rule}\n{rows}"}]
            emit(assistant)
            result()
        elif text in ("mermaid", "bad-mermaid"):
            # A reply with a Mermaid diagram, which renders, or one whose source doesn't parse.
            diagram = "flowchart LR\n  A[Client] --> B[Server]" if text == "mermaid" else "flowchart LR\n  A[Client --> ((("
            assistant = recorded("assistant")
            assistant["message"]["id"] = text
            assistant["message"]["content"] = [{"type":"text","text":f"A diagram:\n\n```mermaid\n{diagram}\n```"}]
            emit(assistant)
            result()
        elif text.startswith("hook:"):
            emit({"type":"control_request","request_id":"hook","request":{
                "subtype":"hook_callback","callback_id":"devora-judgess","tool_use_id":"tool-1",
                "input":{"tool_name":"Bash","tool_input":{"command":text[5:]},"cwd":os.getcwd()}}})
        elif text.startswith(("devora-tool:", "devora-subagent-tool:")):
            # The agent calls one of Devora's own tools ("devora-tool:subscribe {…}"), or one of its subagents does:
            # the hook is asked first, a subagent's call naming the subagent, as the pinned CLI does.
            prefix, _, call = text.partition(":")
            name, _, arguments = call.partition(" ")
            tool_call = {"name":name,"arguments":json.loads(arguments or "{}"),"stage":"hook"}
            subagent = {"agent_id":"a99573dc5d3ab50f8","agent_type":"general-purpose"} if prefix == "devora-subagent-tool" else {}
            emit({"type":"control_request","request_id":"devora-hook","request":{
                "subtype":"hook_callback","callback_id":"devora-judgess","tool_use_id":"tool-devora",
                "input":{"hook_event_name":"PreToolUse","tool_name":"mcp__devora__" + name,"tool_input":tool_call["arguments"],
                    "tool_use_id":"tool-devora","cwd":os.getcwd(),"mcp_server":{"name":"devora","source":"sdk"},**subagent}}})
        elif text == "unknown-request":
            emit({"type":"control_request","request_id":"future","request":{"subtype":"future_request"}})
        elif text == "mcp":
            # A server that isn't Devora's own, whose requests go to the session's owner.
            emit({"type":"control_request","request_id":"mcp","request":{
                "subtype":"mcp_message","server_name":"another","message":{"jsonrpc":"2.0","id":1,"method":"tools/list"}}})
        elif text.startswith("Devora restarted your session") and os.environ.get("DEVORA_FAKE_NOTICE_UNREQUESTED"):
            # A resume's zero-turn result arriving after the notice was sent, then the notice's turn running on.
            unrequested_result()
            emit(recorded("stream_event"))
            emit({"type":"fake_stream_ready"})
        elif text.startswith("background-work"):
            # Background work as the CLI lists it: "background-work" starts a shell
            # and a subagent, "background-work:shell" only the shell.
            background.append({"task_id":"shell-1","task_type":"local_bash","description":"a watcher"})
            if text != "background-work:shell":
                background.append({"task_id":"agent-1","task_type":"local_agent","description":"a CI wait"})
            background_changed()
            result()
        elif text == "unrequested-result":
            unrequested_result()
            emit(recorded("stream_event"))
            emit({"type":"fake_stream_ready"})
        elif text == "background-shell":
            # A background shell that leads its own session, as Claude Code's do,
            # in a turn that ignores the interrupt, so only a forced stop ends it.
            import subprocess
            shell = subprocess.Popen(["sleep", "60"], start_new_session=True)
            report({"kind":"background","pid":shell.pid})
            ignore_interrupt = True
            emit(recorded("stream_event"))
            emit({"type":"fake_stream_ready"})
        elif text in ("stream", "ignore-interrupt"):
            ignore_interrupt = text == "ignore-interrupt"
            emit(recorded("stream_event"))
            emit({"type":"fake_stream_ready"})
        elif text == "assistant-then-crash":
            emit(recorded("assistant"))
            os._exit(70)
        elif text == "crash":
            os._exit(70)
        elif text == "drift":
            emit({"type":"assistant","message":7})
            emit({"type":"assistant","message":8})
            emit({"type":"assistant"})
            emit({"type":"future_message","data":9})
            emit({"type":"system","subtype":"future_subtype","data":10,"note":"private words"})
            emit({"type":"system","subtype":"future_subtype","data":11})
            emit({"type":"system","subtype":"other_future_subtype"})
            emit({"type":"system","subtype":"init","model":"m","tools":[]})
            result()
        elif text.startswith("model:"):
            # A whole reply (no stream) from the model named after the colon, as the API names the model that answered.
            reply = recorded("assistant")
            reply["message"]["model"] = text[len("model:"):]
            emit(reply)
            result()
        elif text in ("subagent:mid", "subagent:last"):
            # A subagent's whole message within the turn (the CLI streams none for it): it names the tool call
            # that started the subagent, and reports the subagent's own, small context.
            subagent = recorded("assistant")
            subagent["parent_tool_use_id"] = "toolu_fake_subagent"
            subagent["message"]["usage"] = {"input_tokens": 3, "output_tokens": 1}
            emit(recorded("assistant"))
            emit(subagent)
            if text == "subagent:mid":
                emit(recorded("assistant"))
            result()
        elif text == "malformed":
            print("{not JSON}",flush=True)
        elif text == "compact" or text == "/compact" or text.startswith("/compact "):
            # As the CLI runs them during `/compact`, before its boundary.
            session_start_hooks("compact")
            emit({"type":"system","subtype":"compact_boundary","session_id":session_id,
                "compact_metadata":{"trigger":"manual","pre_tokens":20000,"post_tokens":2000}})
            # Then, as the CLI does (the fixtures' `claude-2.1.312/runtime.jsonl`), the summary and the command's output,
            # as the user's messages.
            emit({"type":"user","message":{"role":"user","content":"This session is being continued from a previous conversation that ran out of context. The summary below covers the earlier portion of the conversation."},
                "session_id":session_id,"parent_tool_use_id":None,"isReplay":False,"isSynthetic":True})
            emit({"type":"user","message":{"role":"user","content":"<local-command-stdout>Compacted </local-command-stdout>"},
                "session_id":session_id,"parent_tool_use_id":None,"isReplay":True})
            result()
        else:
            emit(recorded("stream_event"))
            emit(recorded("assistant"))
            result()
report({"kind":"eof"})
# A CLI that won't exit, for a stop that has to be forced.
if os.environ.get("DEVORA_FAKE_HANG_AT_EOF"):
    time.sleep(3600)
# As the CLI does after an interrupted turn: it exits by itself, with code 1.
sys.exit(int(os.environ.get("DEVORA_FAKE_EOF_EXIT", "0")))
