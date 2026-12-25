#!/usr/bin/env python3
"""Record a real Claude Code session as a test fixture.

Drives the `claude` CLI over its streaming JSON protocol, the same way the
adapter does, and writes both directions to a transcript. The transcript is
sanitized before it is written: a recording otherwise contains the paths,
MCP servers, hooks, plugins and account details of whoever made it.

    record.py OUT.jsonl [--resume ID] [--deny] [--interrupt-after N]
              [--model NAME] [--effort LEVEL] [--seed DIR] [--attach NAME]... [--mcp-config JSON]
              [--local-api [--local-tool COMMAND [--background [--stop-background]]] [--local-call NAME JSON]...]
              [--steer TEXT [--stop-steer] [--move-aside]] [--history TEXT] [--refuse-full-access]
              PROMPT [PROMPT...]

Questions Claude asks are answered with their first choice, or the first two
where several are allowed.

`--seed DIR` copies the files in DIR into the session's working folder
first, for prompts that need something to read or edit.

`--attach NAME` attaches a file from the working folder to the first prompt,
the way the adapter does: an image inline, anything else as a mention at the
end of the text. Repeat it for more files.

`--mcp-config JSON` offers the session the MCP servers in JSON and no
others, the way the adapter offers the app's own tools. The polar-mcp
example `canned_tools` answers like them without an app:
`cargo build -p polar-mcp --example canned_tools`.

`--local-api` answers the CLI from this script in place of the real API, with
"Reply 1.", "Reply 2." and so on, for a recording of what the CLI itself does.
It calls no model and leaves nothing in the recorder's Claude Code settings.
With `--local-tool COMMAND` its first reply runs COMMAND in the shell.
`--local-call NAME JSON` makes its next reply call the tool NAME with JSON as
input. Repeat it for more calls, one to a reply, before the text.
`--background` runs COMMAND in the background and records on until the CLI has
answered its end with a turn of its own. `--stop-background` stops COMMAND once
the first turn is over, the way the adapter does. COMMAND has to outlast that
turn.

`--steer TEXT` sends TEXT while the first turn runs, the way the adapter
steers: once a tool has started, or else at the first piece of the reply.
`--stop-steer` then takes TEXT back and interrupts, as the adapter does when
the user stops a turn whose last message was not read yet. `--move-aside` asks
the CLI each second to go on without the tool that runs, as the adapter does so
that TEXT is read sooner. COMMAND has to run for some seconds before the CLI agrees.

`--history TEXT` sends TEXT with the first prompt, in a block of its own before
it, the way the adapter hands over a chat from another harness.

`--refuse-full-access` goes with `--local-api`: the session starts in full
access, and asks for it again after the first turn, with settings that turn
that mode off.

    record.py --sanitize RAW.jsonl OUT.jsonl
    record.py --models OUT.jsonl
    record.py --usage OUT.jsonl [--signed-out]
    record.py --complete OUT.jsonl MODEL EFFORT INSTRUCTIONS PROMPT

`--models` records what the adapter asks when it lists models: which models
there are, and which model and effort apply for each when nothing is chosen.
It calls no model.

`--usage` records the question the adapter asks for how much of the plan's
limits is used, with the flags it asks it with. It calls no model. Only the
limits are kept: the full answer also describes the account and its
sessions. `--signed-out` asks as an account with no plan.

`--complete` records a one-off prompt run the way the adapter's `complete`
runs it, as used to name chats: no tools, no MCP servers, no hooks, no saved
session, and INSTRUCTIONS as the whole system prompt.

Each line of the transcript is {"dir": "in" | "out" | "exit", "line": {...}}.
"out" is what the CLI printed; "in" is what was sent to it.

Except where noted, this calls a real model and uses real quota. Keep
prompts tiny.
"""
import base64, http.server, json, os, re, shutil, subprocess, sys, tempfile, threading, time

ASIDE_ID, ASIDE_ATTEMPTS = "polar-aside-", 15
FAKE_SESSION = "00000000-0000-4000-8000-000000000001"
WORK = "/work"
STEER_ID = "01900000-0000-7000-8000-000000000001"
PLAN_TOOL = "mcp__polar__plan_update"

def with_history(content, history):
    if not history:
        return content
    blocks = [{"type": "text", "text": content}] if isinstance(content, str) else content
    return [*blocks[:-1], {"type": "text", "text": history}, blocks[-1]]

def with_attachments(prompt, work_dir, names):
    if not names:
        return prompt
    blocks, originals, mentions = [], [], []
    for name in names:
        path = os.path.join(work_dir, name)
        if name.endswith(".png"):
            data = base64.b64encode(open(path, "rb").read()).decode()
            blocks.append({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}})
            originals.append(f"Attached image {len(blocks)} is {path}")
        else:
            mentions.append(f'@"{path}"')
    text = prompt + "\n\n" + "\n".join(originals + mentions)
    return blocks + [{"type": "text", "text": text}] if blocks else text

class LocalApi(http.server.BaseHTTPRequestHandler):
    replies = 0
    calls = []
    background = False
    slow = False

    def log_message(self, *args):
        pass

    def answer(self, body, kind):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.answer(b"{}", "application/json")

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        if not request.get("stream"):
            self.answer(b'{"input_tokens": 1}', "application/json")
            return
        LocalApi.replies += 1
        message = {"id": f"msg_local{LocalApi.replies}", "type": "message", "role": "assistant",
                   "model": request["model"], "content": [], "stop_reason": None, "stop_sequence": None,
                   "usage": {"input_tokens": 1, "output_tokens": 1}}
        first = LocalApi.replies == 1
        if LocalApi.replies <= len(LocalApi.calls):
            name, call = LocalApi.calls[LocalApi.replies - 1]
            block = {"type": "tool_use", "id": f"toolu_local{LocalApi.replies}", "name": name, "input": {}}
            if LocalApi.background:
                call = dict(call, run_in_background=True)
            deltas, stop = [{"type": "input_json_delta", "partial_json": json.dumps(call)}], "tool_use"
        else:
            block, stop = {"type": "text", "text": ""}, "end_turn"
            deltas = [{"type": "text_delta", "text": text} for text in ("Reply ", f"{LocalApi.replies}.")]
        events = [
            {"type": "message_start", "message": message},
            {"type": "content_block_start", "index": 0, "content_block": block},
            *({"type": "content_block_delta", "index": 0, "delta": delta} for delta in deltas),
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
             "usage": {"output_tokens": 1}},
            {"type": "message_stop"},
        ]
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in events:
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()
            if first and LocalApi.slow and event["type"] == "content_block_delta":
                time.sleep(0.5)

def local_api(config_dir):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), LocalApi)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return {"ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}", "ANTHROPIC_API_KEY": "made-up",
            "CLAUDE_CONFIG_DIR": config_dir, "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1"}

def answered(tool_input):
    if "questions" not in tool_input:
        return tool_input
    answers = {question["question"]: ", ".join(
        option["label"] for option in question["options"][:2 if question.get("multiSelect") else 1])
        for question in tool_input["questions"]}
    return dict(tool_input, answers=answers)

def record(raw_path, work_dir, prompts, resume, deny, interrupt_after, model, mcp_config=None, attach=(), effort=None, extra_env=None,
           steer=None, stop_steer=False, background=False, stop_background=False, history=None, refuse_full_access=False,
           move_aside=False):
    cmd = ["claude", "--print", "--output-format", "stream-json", "--input-format", "stream-json",
           "--verbose", "--include-partial-messages", "--permission-prompt-tool", "stdio",
           "--thinking-display", "summarized", "--model", model]
    if effort:
        cmd += ["--effort", effort]
    if mcp_config:
        cmd += ["--strict-mcp-config", "--mcp-config", mcp_config, "--allowedTools", PLAN_TOOL]
    if resume:
        cmd += ["--resume", resume]
    if refuse_full_access:
        cmd += ["--allow-dangerously-skip-permissions", "--permission-mode", "bypassPermissions"]
        os.makedirs(extra_env["CLAUDE_CONFIG_DIR"], exist_ok=True)
        with open(os.path.join(extra_env["CLAUDE_CONFIG_DIR"], "settings.json"), "w") as settings:
            json.dump({"permissions": {"disableBypassPermissionsMode": "disable"}}, settings)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "MCP_"))}
    env.update(extra_env or {})
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            cwd=work_dir, env=env, text=True, bufsize=1)
    log = open(raw_path, "w")
    lock = threading.Lock()

    def note(direction, obj):
        with lock:
            log.write(json.dumps({"dir": direction, "line": obj}) + "\n")
            log.flush()

    def send(obj):
        note("in", obj)
        proc.stdin.write(json.dumps(obj) + "\n")
        proc.stdin.flush()

    pending = [with_history(with_attachments(prompts[0], work_dir, attach), history), *prompts[1:]]

    def send_next():
        send({"type": "user", "message": {"role": "user", "content": pending.pop(0)},
              "parent_tool_use_id": None, "session_id": ""})

    send({"type": "control_request", "request_id": "init-1", "request": {"subtype": "initialize", "hooks": None}})
    send_next()
    finished = False
    deltas, interrupted, steer_state = 0, False, "unsent" if steer else "completed"
    task, task_over = None, not background
    running, aside = [], {"moved": False}

    def ask_aside(attempt):
        if aside["moved"] or not running or attempt > ASIDE_ATTEMPTS:
            return
        send({"type": "control_request", "request_id": f"{ASIDE_ID}{attempt}",
              "request": {"subtype": "background_tasks", "tool_use_id": running[0]}})
        threading.Timer(1, ask_aside, [attempt + 1]).start()

    def send_steer():
        send({"type": "user", "uuid": STEER_ID, "priority": "next", "message": {"role": "user", "content": steer},
              "parent_tool_use_id": None, "session_id": ""})
        if move_aside:
            ask_aside(1)
        if stop_steer:
            time.sleep(0.5)
            send({"type": "control_request", "request_id": "cancel-1",
                  "request": {"subtype": "cancel_async_message", "message_uuid": STEER_ID}})
            send({"type": "control_request", "request_id": "int-1", "request": {"subtype": "interrupt"}})

    for raw in proc.stdout:
        raw = raw.strip()
        if not raw:
            continue
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        note("out", msg)
        kind = msg.get("type")
        tool_started = kind == "assistant" and any(b.get("type") == "tool_use" for b in msg["message"]["content"])
        if tool_started:
            running.extend(b["id"] for b in msg["message"]["content"] if b.get("type") == "tool_use")
        if kind == "user" and isinstance(msg["message"]["content"], list):
            for block in msg["message"]["content"]:
                if block.get("tool_use_id") in running:
                    running.remove(block["tool_use_id"])
        if kind == "control_response" and str(msg["response"].get("request_id")).startswith(ASIDE_ID):
            aside["moved"] = aside["moved"] or (msg["response"].get("response") or {}).get("backgrounded") is True
        replying = kind == "stream_event" and msg["event"].get("delta", {}).get("type") == "text_delta"
        if steer_state == "unsent" and (tool_started or replying):
            steer_state = "sent"
            threading.Timer(0.3 if tool_started else 0, send_steer).start()
        if kind == "command_lifecycle" and msg["command_uuid"] == STEER_ID:
            steer_state = msg["state"]
        if kind == "control_request" and msg["request"].get("subtype") == "can_use_tool":
            if deny:
                answer = {"behavior": "deny", "message": "The user declined this action."}
            else:
                answer = {"behavior": "allow", "updatedInput": answered(msg["request"]["input"])}
            send({"type": "control_response",
                  "response": {"subtype": "success", "request_id": msg["request_id"], "response": answer}})
        elif kind == "stream_event" and msg["event"].get("type") == "content_block_delta":
            deltas += 1
            if interrupt_after is not None and deltas >= interrupt_after and not interrupted:
                interrupted = True
                send({"type": "control_request", "request_id": "int-1", "request": {"subtype": "interrupt"}})
        elif kind == "system" and msg.get("subtype") == "background_tasks_changed":
            task = msg["tasks"][0]["task_id"] if msg["tasks"] else task
            task_over = task is not None and not msg["tasks"]
        elif kind == "result" and not task_over:
            if stop_background:
                send({"type": "control_request", "request_id": "stop-1",
                      "request": {"subtype": "stop_task", "task_id": task}})
        elif kind == "result" and refuse_full_access:
            send({"type": "control_request", "request_id": "polar-mode-1",
                  "request": {"subtype": "set_permission_mode", "mode": "bypassPermissions"}})
        elif kind == "result" or (kind == "control_response"
                                  and msg["response"].get("request_id") in ("stop-1", "polar-mode-1")):
            finished = True
        if finished and steer_state in ("completed", "cancelled"):
            finished = False
            if pending:
                send_next()
            else:
                proc.stdin.close()
                break
    try:
        proc.wait(timeout=20)
    except subprocess.TimeoutExpired:
        proc.kill()
    note("exit", {"code": proc.returncode})
    log.close()

COMPLETE_FLAGS = ["--tools", "", "--strict-mcp-config", "--no-session-persistence",
                  "--disable-slash-commands", "--settings", '{"disableAllHooks":true}']

def record_complete(raw_path, work_dir, model, effort, instructions, prompt):
    cmd = ["claude", "--print", "--output-format", "stream-json", "--input-format", "stream-json",
           "--verbose", "--model", model, "--effort", effort, "--system-prompt", instructions,
           *COMPLETE_FLAGS]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "MCP_"))}
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            cwd=work_dir, env=env, text=True, bufsize=1)
    log = open(raw_path, "w")
    message = {"type": "user", "message": {"role": "user", "content": prompt},
               "parent_tool_use_id": None, "session_id": ""}
    log.write(json.dumps({"dir": "in", "line": message}) + "\n")
    proc.stdin.write(json.dumps(message) + "\n")
    proc.stdin.flush()
    for raw in proc.stdout:
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        log.write(json.dumps({"dir": "out", "line": msg}) + "\n")
        if msg.get("type") == "result":
            break
    proc.stdin.close()
    try:
        proc.wait(timeout=20)
    except subprocess.TimeoutExpired:
        proc.kill()
    log.write(json.dumps({"dir": "exit", "line": {"code": proc.returncode}}) + "\n")
    log.close()

def record_models(raw_path, work_dir):
    cmd = ["claude", "--print", "--output-format", "stream-json", "--input-format", "stream-json",
           "--verbose", "--permission-prompt-tool", "stdio"]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "MCP_"))}
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            cwd=work_dir, env=env, text=True, bufsize=1)
    log = open(raw_path, "w")
    asked = 0

    def ask(request, request_id=None):
        nonlocal asked
        asked += 1
        request_id = request_id or f"models-{asked}"
        message = {"type": "control_request", "request_id": request_id, "request": request}
        log.write(json.dumps({"dir": "in", "line": message}) + "\n")
        proc.stdin.write(json.dumps(message) + "\n")
        proc.stdin.flush()
        for raw in proc.stdout:
            try:
                msg = json.loads(raw)
            except ValueError:
                continue
            if msg.get("type") == "control_response" and msg["response"].get("request_id") == request_id:
                log.write(json.dumps({"dir": "out", "line": msg}) + "\n")
                return msg["response"].get("response", {})
        sys.exit("the CLI stopped before answering")

    listed = ask({"subtype": "initialize", "hooks": None}, "init-1")
    ask({"subtype": "get_settings"})
    for model in listed.get("models", []):
        if model.get("value") != "default":
            ask({"subtype": "set_model", "model": model["value"]})
            ask({"subtype": "get_settings"})
    proc.stdin.close()
    try:
        proc.wait(timeout=20)
    except subprocess.TimeoutExpired:
        proc.kill()
    log.close()


USAGE_FLAGS = ["--strict-mcp-config", "--no-session-persistence", "--settings", '{"disableAllHooks":true}']

def record_usage(raw_path, work_dir, config_dir=None):
    cmd = ["claude", "--print", "--output-format", "stream-json", "--input-format", "stream-json",
           "--verbose", *USAGE_FLAGS]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "MCP_"))}
    if config_dir:
        env["CLAUDE_CONFIG_DIR"] = config_dir
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                            cwd=work_dir, env=env, text=True, bufsize=1)
    question = {"type": "control_request", "request_id": "usage-1",
                "request": {"subtype": "get_usage", "skip_behaviors": True}}
    proc.stdin.write(json.dumps(question) + "\n")
    proc.stdin.flush()
    answer = None
    for raw in proc.stdout:
        try:
            msg = json.loads(raw)
        except ValueError:
            continue
        if msg.get("type") == "control_response" and msg["response"].get("request_id") == "usage-1":
            answer = msg
            break
    proc.kill()
    proc.wait()
    if answer is None:
        sys.exit("the CLI stopped before answering")
    with open(raw_path, "w") as log:
        log.write(json.dumps({"dir": "in", "line": question}) + "\n")
        log.write(json.dumps({"dir": "out", "line": answer}) + "\n")


def keep(obj, *keys):
    return {key: obj[key] for key in keys if key in obj}

def scrub_blocks(content):
    if not isinstance(content, list):
        return content
    blocks = []
    for block in content:
        block = dict(block)
        if "signature" in block:
            block["signature"] = "REDACTED"
        blocks.append(block)
    return blocks

def sanitize_line(direction, msg):
    kind = msg.get("type")
    if direction == "exit":
        return msg
    if direction == "in":
        return msg
    if kind == "system":
        if msg.get("subtype") == "background_tasks_changed":
            tasks = [keep(task, "task_id", "task_type", "description") for task in msg["tasks"]]
            return dict(keep(msg, "type", "subtype", "session_id"), tasks=tasks)
        if msg.get("subtype") == "task_notification":
            return keep(msg, "type", "subtype", "session_id", "task_id", "tool_use_id", "status", "output_file", "summary")
        if msg.get("subtype") != "init":
            return None
        out = keep(msg, "type", "subtype", "session_id", "model", "permissionMode", "claude_code_version")
        out["cwd"] = WORK
        return out
    if kind == "stream_event":
        event = dict(msg["event"])
        if event.get("type") == "message_start":
            event["message"] = keep(event["message"], "id", "type", "role", "model")
        if event.get("type") == "message_delta":
            event = keep(event, "type", "delta")
        if isinstance(event.get("delta"), dict) and "signature" in event["delta"]:
            event["delta"] = dict(event["delta"], signature="REDACTED")
        if isinstance(event.get("content_block"), dict) and "signature" in event["content_block"]:
            event["content_block"] = dict(event["content_block"], signature="REDACTED")
        return {"type": kind, "event": event, "parent_tool_use_id": msg.get("parent_tool_use_id"),
                "session_id": msg.get("session_id")}
    if kind == "assistant":
        message = keep(msg["message"], "id", "type", "role", "model", "content")
        message["content"] = scrub_blocks(message.get("content"))
        return {"type": kind, "message": message, "parent_tool_use_id": msg.get("parent_tool_use_id"),
                "session_id": msg.get("session_id"), **keep(msg, "uuid")}
    if kind == "user":
        out = {"type": kind, "message": keep(msg["message"], "role", "content"),
               "parent_tool_use_id": msg.get("parent_tool_use_id"), "session_id": msg.get("session_id"),
               **keep(msg, "uuid")}
        if "tool_use_result" in msg:
            out["tool_use_result"] = msg["tool_use_result"]
        return out
    if kind == "result":
        out = keep(msg, "type", "subtype", "is_error", "result", "stop_reason", "num_turns", "errors", "session_id")
        out["permission_denials"] = []
        return out
    if kind == "control_request":
        return msg
    if kind == "control_response":
        response = msg["response"]
        if response.get("request_id") == "init-1":
            kept = keep(response.get("response", {}), "models")
            response = {"subtype": response.get("subtype"), "request_id": "init-1", "response": kept}
        elif isinstance(response.get("response"), dict) and "applied" in response["response"]:
            applied = keep(response["response"]["applied"], "model", "effort", "ultracode",
                           "ultracodeRequested", "ultracodeAvailable")
            response = dict(response, response={"applied": applied})
        elif isinstance(response.get("response"), dict) and "rate_limits" in response["response"]:
            usage = response["response"]
            limits = usage["rate_limits"] and {"limits": [
                keep(limit, "kind", "group", "percent", "resets_at", "scope")
                for limit in usage["rate_limits"].get("limits", [])]}
            response = dict(response, response={
                "rate_limits_available": usage.get("rate_limits_available"), "rate_limits": limits})
        return {"type": kind, "response": response}
    if kind == "control_cancel_request":
        return msg
    if kind == "command_lifecycle":
        return keep(msg, "type", "command_uuid", "state")
    return None

def sanitize(raw_path, out_path, work_dir):
    home = os.path.expanduser("~")
    session_ids = set()
    lines = []
    for raw in open(raw_path):
        entry = json.loads(raw)
        msg = entry["line"]
        if isinstance(msg.get("session_id"), str) and msg["session_id"]:
            session_ids.add(msg["session_id"])
        cleaned = sanitize_line(entry["dir"], msg)
        if cleaned is not None:
            lines.append(json.dumps({"dir": entry["dir"], "line": cleaned}))
    text = "\n".join(lines) + "\n"
    for path in sorted({work_dir, os.path.realpath(work_dir)}, key=len, reverse=True):
        text = text.replace(path, WORK)
    text = text.replace(home, "/home/user")
    text = re.sub(r"/private/tmp/claude-\d+/[^/\"]+/", "/tmp/claude/", text)
    for session_id in session_ids:
        text = text.replace(session_id, FAKE_SESSION)
    user = os.path.basename(home)
    if user and user in text:
        sys.exit(f"refusing to write {out_path}: it still contains the user name {user!r}")
    with open(out_path, "w") as out:
        out.write(text)

def main():
    args = sys.argv[1:]
    if args and args[0] == "--sanitize":
        raw_path, out_path = args[1], args[2]
        work_dir = args[3] if len(args) > 3 else os.getcwd()
        sanitize(raw_path, out_path, work_dir)
        return
    if args and args[0] == "--models":
        with tempfile.TemporaryDirectory() as scratch:
            work_dir = os.path.join(scratch, "work")
            os.mkdir(work_dir)
            raw_path = os.path.join(scratch, "raw.jsonl")
            record_models(raw_path, work_dir)
            sanitize(raw_path, args[1], work_dir)
        return
    if args and args[0] == "--usage":
        with tempfile.TemporaryDirectory() as scratch:
            work_dir = os.path.join(scratch, "work")
            os.mkdir(work_dir)
            config_dir = os.path.join(scratch, "config") if "--signed-out" in args else None
            raw_path = os.path.join(scratch, "raw.jsonl")
            record_usage(raw_path, work_dir, config_dir)
            sanitize(raw_path, args[1], work_dir)
        return
    if args and args[0] == "--complete":
        out_path, model, effort, instructions, prompt = args[1:6]
        with tempfile.TemporaryDirectory() as scratch:
            work_dir = os.path.join(scratch, "work")
            os.mkdir(work_dir)
            raw_path = os.path.join(scratch, "raw.jsonl")
            record_complete(raw_path, work_dir, model, effort, instructions, prompt)
            sanitize(raw_path, out_path, work_dir)
        return
    out_path = args.pop(0)
    resume, deny, interrupt_after, model, seed, mcp_config = None, False, None, "haiku", None, None
    attach, effort, local, steer, stop_steer = [], None, False, None, False
    stop_background, history, refuse_full_access, move_aside = False, None, False, False
    while args and args[0].startswith("--"):
        flag = args.pop(0)
        if flag == "--resume":
            resume = args.pop(0)
        elif flag == "--deny":
            deny = True
        elif flag == "--interrupt-after":
            interrupt_after = int(args.pop(0))
        elif flag == "--model":
            model = args.pop(0)
        elif flag == "--effort":
            effort = args.pop(0)
        elif flag == "--seed":
            seed = args.pop(0)
        elif flag == "--attach":
            attach.append(args.pop(0))
        elif flag == "--local-api":
            local = True
        elif flag == "--local-tool":
            LocalApi.calls.append(("Bash", {"command": args.pop(0), "description": "Run it"}))
        elif flag == "--local-call":
            LocalApi.calls.append((args.pop(0), json.loads(args.pop(0))))
        elif flag == "--background":
            LocalApi.background = True
        elif flag == "--stop-background":
            stop_background = True
        elif flag == "--steer":
            steer, LocalApi.slow = args.pop(0), True
        elif flag == "--history":
            history = args.pop(0)
        elif flag == "--refuse-full-access":
            refuse_full_access = True
        elif flag == "--stop-steer":
            stop_steer = True
        elif flag == "--move-aside":
            move_aside = True
        elif flag == "--mcp-config":
            mcp_config = args.pop(0)
        else:
            sys.exit(f"unknown option {flag}")
    if not args:
        sys.exit(__doc__)
    with tempfile.TemporaryDirectory() as scratch:
        work_dir = os.path.join(scratch, "work")
        if seed:
            shutil.copytree(seed, work_dir)
        else:
            os.mkdir(work_dir)
        raw_path = os.path.join(scratch, "raw.jsonl")
        extra_env = local_api(os.path.join(scratch, "config")) if local else None
        record(raw_path, work_dir, args, resume, deny, interrupt_after, model, mcp_config, attach, effort, extra_env,
               steer, stop_steer, LocalApi.background, stop_background, history, refuse_full_access, move_aside)
        sanitize(raw_path, out_path, work_dir)

if __name__ == "__main__":
    main()
