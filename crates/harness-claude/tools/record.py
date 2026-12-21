#!/usr/bin/env python3
"""Record a real Claude Code session as a test fixture.

Drives the `claude` CLI over its streaming JSON protocol, the same way the
adapter does, and writes both directions to a transcript. The transcript is
sanitized before it is written: a recording otherwise contains the paths,
MCP servers, hooks, plugins and account details of whoever made it.

    record.py OUT.jsonl [--resume ID] [--deny] [--interrupt-after N]
              [--model NAME] [--effort LEVEL] [--seed DIR] [--attach NAME]... [--mcp-config JSON]
              PROMPT [PROMPT...]

Questions Claude asks are answered with their first choice, or the first two
where several are allowed.

`--seed DIR` copies the files in DIR into the session's working folder
first, for prompts that need something to read or edit.

`--attach NAME` attaches a file from the working folder to the first prompt,
the way the adapter does: an image inline, anything else as a mention at the
end of the text. Repeat it for more files.

`--mcp-config JSON` offers the session the MCP servers in JSON and no
others, the way the adapter offers the app's browser tools. The polar-mcp
example `canned_tools` answers like them without an app:
`cargo build -p polar-mcp --example canned_tools`.
    record.py --sanitize RAW.jsonl OUT.jsonl
    record.py --models OUT.jsonl
    record.py --complete OUT.jsonl MODEL EFFORT INSTRUCTIONS PROMPT

`--models` records what the adapter asks when it lists models: which models
there are, and which model and effort apply for each when nothing is chosen.
It calls no model.

`--complete` records a one-off prompt run the way the adapter's `complete`
runs it, as used to name chats: no tools, no MCP servers, no hooks, no saved
session, and INSTRUCTIONS as the whole system prompt.

Each line of the transcript is {"dir": "in" | "out" | "exit", "line": {...}}.
"out" is what the CLI printed; "in" is what was sent to it.

This calls a real model and uses real quota. Keep prompts tiny.
"""
import base64, json, os, shutil, subprocess, sys, tempfile, threading

FAKE_SESSION = "00000000-0000-4000-8000-000000000001"
WORK = "/work"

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

def answered(tool_input):
    if "questions" not in tool_input:
        return tool_input
    answers = {question["question"]: ", ".join(
        option["label"] for option in question["options"][:2 if question.get("multiSelect") else 1])
        for question in tool_input["questions"]}
    return dict(tool_input, answers=answers)

def record(raw_path, work_dir, prompts, resume, deny, interrupt_after, model, mcp_config=None, attach=(), effort=None):
    cmd = ["claude", "--print", "--output-format", "stream-json", "--input-format", "stream-json",
           "--verbose", "--include-partial-messages", "--permission-prompt-tool", "stdio",
           "--thinking-display", "summarized", "--model", model]
    if effort:
        cmd += ["--effort", effort]
    if mcp_config:
        cmd += ["--strict-mcp-config", "--mcp-config", mcp_config]
    if resume:
        cmd += ["--resume", resume]
    env = {k: v for k, v in os.environ.items() if not k.startswith(("CLAUDE", "ANTHROPIC", "MCP_"))}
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

    pending = [with_attachments(prompts[0], work_dir, attach), *prompts[1:]]

    def send_next():
        send({"type": "user", "message": {"role": "user", "content": pending.pop(0)},
              "parent_tool_use_id": None, "session_id": ""})

    send({"type": "control_request", "request_id": "init-1", "request": {"subtype": "initialize", "hooks": None}})
    send_next()
    deltas, interrupted = 0, False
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
        elif kind == "result":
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
                "session_id": msg.get("session_id")}
    if kind == "user":
        out = {"type": kind, "message": keep(msg["message"], "role", "content"),
               "parent_tool_use_id": msg.get("parent_tool_use_id"), "session_id": msg.get("session_id")}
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
        return {"type": kind, "response": response}
    if kind == "control_cancel_request":
        return msg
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
    attach, effort = [], None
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
        record(raw_path, work_dir, args, resume, deny, interrupt_after, model, mcp_config, attach, effort)
        sanitize(raw_path, out_path, work_dir)

if __name__ == "__main__":
    main()
