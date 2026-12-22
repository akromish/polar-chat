#!/usr/bin/env python3
"""Record a real Codex app-server session as a test fixture.

    record.py CODEX OUT_DIR [SCENARIO...]

CODEX is the `codex` program to run. Each SCENARIO is written to
OUT_DIR/SCENARIO.jsonl; with none named, all of them are recorded.

Codex itself is real, and so is every line it prints. The model is not: a
local server answers in the shape of the Responses API with what the
scenario says, so recording needs no account, uses no quota and gives the
same session every time. Codex gets an empty CODEX_HOME, so nothing of the
recorder's own setup is read or written.

The `browser-tool` scenario offers the polar-mcp example `canned_tools`:
`cargo build -p polar-mcp --example canned_tools` first.

Each line of a transcript is {"dir": "in" | "out", "line": {...}}. "out" is
what Codex printed; "in" is what was sent to it. Notifications the adapter
has no use for are left out, and paths are replaced.
"""
import json, os, re, subprocess, sys, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WORK = "/work"
MODEL = "gpt-6.3-astra"
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
READ_ONLY = {"approvalPolicy": "on-request", "approvalsReviewer": "user",
             "sandboxPolicy": {"type": "readOnly", "networkAccess": False}}
FULL_ACCESS = {"approvalPolicy": "never", "approvalsReviewer": "user",
               "sandboxPolicy": {"type": "dangerFullAccess"}}
PATCH = ("*** Begin Patch\n*** Update File: note.txt\n@@\n one\n-two\n+TWO\n"
         "*** Add File: new.txt\n+hello\n*** End Patch\n")
QUESTIONS = {"questions": [
    {"id": "colour", "header": "Colour", "question": "Which colour?", "options": [
        {"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cool"}]},
    {"id": "size", "header": "Size", "question": "Which size?", "options": [
        {"label": "Small", "description": "Fits a pocket"}, {"label": "Large", "description": "Does not"}]}]}
PNG = ("data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==")

SCENARIOS = {
    "text-two-turns": {
        "turns": ["Say hello.", "And again."],
        "model": [{"reason": ["Greeting them.", "Keeping it short."], "text": "Hello there."}, {"text": "Hello again."}],
    },
    "command": {
        "turns": ["Show the note, then fail."],
        "model": [{"text": "Running it.", "call": ["exec_command", {"cmd": "cat note.txt"}]},
                  {"call": ["exec_command", {"cmd": "ls missing.txt"}]}, {"text": "One worked."}],
    },
    "command-always": {
        "turns": ["Touch a file outside."], "decision": 1,
        "model": [{"call": ["exec_command", {"cmd": "touch /tmp/polar-code-recording",
                   "sandbox_permissions": "require_escalated", "justification": "It is outside the folder."}]},
                  {"text": "Touched."}],
    },
    "edit-allowed": {"turns": ["Edit the note."], "model": [{"patch": PATCH}, {"text": "Edited."}]},
    "edit-declined": {"turns": ["Edit the note."], "decision": "decline",
                      "model": [{"patch": PATCH}, {"text": "Left alone."}]},
    "questions": {
        "turns": ["Ask me."], "args": ["--enable", "default_mode_request_user_input"],
        "model": [{"call": ["request_user_input", QUESTIONS]}, {"text": "Red and small."}],
    },
    "interrupt": {"turns": ["Count.", "Carry on."], "interrupt_after": 3,
                  "model": [{"text": "one two three four five six", "hang": True}, {"text": "Carried on."}]},
    "failure": {"turns": ["Hello."], "model": [{"status": 400}]},
    "steer-tool": {"turns": ["Wait."], "steer": "Also say done.",
                   "model": [{"call": ["exec_command", {"cmd": "sleep 1"}]}, {"text": "Waited. Done."}]},
    "steer-text": {"turns": ["Count."], "steer": "Now backwards.",
                   "model": [{"text": "one two three", "slow": True}, {"text": "three two one"}]},
    "steer-interrupt": {"turns": ["Wait.", "Carry on."], "steer": "Also say done.", "interrupt_steer": True,
                        "model": [{"call": ["exec_command", {"cmd": "sleep 5"}]}, {"text": "Carried on."}]},
    "steer-late": {"turns": ["Say hello."], "steer": "Too late.", "steer_late": True,
                   "model": [{"text": "Hello there."}]},
    "attachments": {"turns": [[{"type": "image", "url": PNG},
                               {"type": "text", "text": "What is this?\n\nAttached: /work/note.txt", "text_elements": []}]],
                    "model": [{"text": "A pixel and a note."}]},
    "browser-tool": {"turns": ["Look at the page."], "tools": True,
                     "model": [{"tool": ["browser_snapshot", {}]}, {"tool": ["browser_screenshot", {}]}, {"text": "Seen."}]},
    "browser-tool-full-access": {"turns": ["Look at the page."], "tools": True, "permissions": FULL_ACCESS,
                                 "model": [{"tool": ["browser_snapshot", {}]}, {"text": "Seen."}]},
    "browser-tool-session": {"turns": ["Look twice."], "tools": True, "persist": "session",
                             "model": [{"tool": ["browser_snapshot", {}]}, {"tool": ["browser_snapshot", {}]}, {"text": "Seen."}]},
    "title": {"turns": [], "ask": [["model/list", {"cursor": None}], ["config/read", {}]], "title": "Name this chat.",
              "args": ["--disable", "hooks", "--disable", "plugins", "--disable", "apps", "--disable", "connectors"],
              "model": [{"text": "Polar bears"}]},
    "models": {"turns": [], "ask": [["model/list", {"cursor": None}], ["config/read", {}]]},
    "resume": {"turns": ["Say hello."], "resume": ["And again."],
               "model": [{"text": "Hello there."}, {"text": "Hello again."}]},
}

class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        steps, server = self.server.steps, self.server
        with server.lock:
            number, server.asked = server.asked, server.asked + 1
        step = steps[number] if number < len(steps) else {"text": "Done."}
        if "status" in step:
            body = json.dumps({"error": {"message": "The scripted model refused.", "type": "invalid_request_error"}}).encode()
            self.send_response(step["status"])
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        for event in self.events(number, step):
            self.wfile.write(f"event: {event['type']}\ndata: {json.dumps(event)}\n\n".encode())
            self.wfile.flush()
        if step.get("hang"):
            server.stopped.wait(20)
            return
        usage = {"input_tokens": 1, "input_tokens_details": None, "output_tokens": 1,
                 "output_tokens_details": None, "total_tokens": 2}
        done = {"type": "response.completed", "response": {"id": f"resp_{number}", "usage": usage}}
        self.wfile.write(f"event: response.completed\ndata: {json.dumps(done)}\n\n".encode())

    def events(self, number, step):
        server = self.server
        yield {"type": "response.created", "response": {"id": f"resp_{number}"}}
        if "reason" in step:
            item = {"type": "reasoning", "id": f"rs_{number}", "summary": []}
            yield {"type": "response.output_item.added", "output_index": 0, "item": item}
            for index, text in enumerate(step["reason"]):
                at = {"item_id": item["id"], "output_index": 0, "summary_index": index}
                yield {"type": "response.reasoning_summary_part.added", **at, "part": {"type": "summary_text", "text": ""}}
                yield {"type": "response.reasoning_summary_text.delta", **at, "delta": text}
            parts = [{"type": "summary_text", "text": text} for text in step["reason"]]
            yield {"type": "response.output_item.done", "output_index": 0, "item": dict(item, summary=parts)}
        if "text" in step:
            item = {"type": "message", "role": "assistant", "id": f"msg_{number}", "content": []}
            yield {"type": "response.output_item.added", "output_index": 1, "item": item}
            for word in re.findall(r"\S+\s*", step["text"]):
                yield {"type": "response.output_text.delta", "item_id": item["id"], "output_index": 1,
                       "content_index": 0, "delta": word}
                if step.get("slow"):
                    server.stopped.wait(0.3)
            if not step.get("hang"):
                content = [{"type": "output_text", "text": step["text"]}]
                yield {"type": "response.output_item.done", "output_index": 1, "item": dict(item, content=content)}
        call = {"id": f"fc_{number}", "call_id": f"call_{number}"}
        if "call" in step:
            name, arguments = step["call"]
            yield {"type": "response.output_item.done", "output_index": 2,
                   "item": {"type": "function_call", **call, "name": name, "arguments": json.dumps(arguments)}}
        if "tool" in step:
            name, arguments = step["tool"]
            yield {"type": "response.output_item.done", "output_index": 2,
                   "item": {"type": "function_call", **call, "namespace": "mcp__polar", "name": name,
                            "arguments": json.dumps(arguments)}}
        if "patch" in step:
            yield {"type": "response.output_item.done", "output_index": 2,
                   "item": {"type": "custom_tool_call", **call, "name": "apply_patch", "input": step["patch"]}}

class Session:
    def __init__(self, codex, scenario, home, work, log):
        self.scenario, self.log, self.calls, self.steered = scenario, log, 0, False
        env = {k: v for k, v in os.environ.items() if not k.startswith(("OPENAI", "CODEX"))}
        env["CODEX_HOME"] = home
        self.work = work
        self.proc = subprocess.Popen([codex, "app-server", *scenario.get("args", [])], cwd=work, env=env, text=True,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.timer = threading.Timer(30, self.proc.kill)
        self.timer.start()

    def send(self, message):
        message = {"jsonrpc": "2.0", **message}
        self.log.append(("in", message))
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def read(self):
        for line in self.proc.stdout:
            message = json.loads(line)
            self.log.append(("out", message))
            yield message
        sys.exit("Codex stopped before the scenario ended")

    def call(self, method, params):
        self.calls += 1
        call = self.calls
        self.send({"id": call, "method": method, "params": params})
        for message in self.read():
            if message.get("id") == call and "method" not in message:
                return message.get("result")

    def open(self, resume=None):
        self.call("initialize", {"clientInfo": {"name": "polar_code", "title": "Polar Code", "version": "0.1.0"},
                                 "capabilities": {"experimentalApi": False, "requestAttestation": False}})
        self.send({"method": "initialized", "params": {}})
        params = {"cwd": self.work, "model": MODEL}
        if self.scenario.get("tools"):
            tools = os.path.join(ROOT, "target", "debug", "examples", "canned_tools")
            params["config"] = {"mcp_servers.polar": {"command": tools, "args": []}}
        if resume:
            return self.call("thread/resume", dict(params, threadId=resume))["thread"]["id"]
        return self.call("thread/start", params)["thread"]["id"]

    def answer(self, message):
        params, decision = message["params"], self.scenario.get("decision", "accept")
        if message["method"] == "item/tool/requestUserInput":
            answers = {q["id"]: {"answers": [q["options"][0]["label"]]} for q in params["questions"]}
            return {"answers": answers}
        if message["method"] == "mcpServer/elicitation/request":
            persist = self.scenario.get("persist")
            return {"action": "accept", "content": None, "_meta": {"persist": persist} if persist else None}
        if isinstance(decision, int):
            decision = params["availableDecisions"][decision]
        return {"decision": decision}

    def steer(self, thread, turn_id):
        text = self.scenario.get("steer")
        if text is None or self.steered:
            return
        self.steered = True
        self.calls += 1
        self.send({"id": self.calls, "method": "turn/steer", "params": {
            "threadId": thread, "expectedTurnId": turn_id, "clientUserMessageId": "steer-1",
            "input": [{"type": "text", "text": text, "text_elements": []}]}})
        if self.scenario.get("interrupt_steer"):
            self.calls += 1
            interrupt = {"id": self.calls, "method": "turn/interrupt",
                         "params": {"threadId": thread, "turnId": turn_id}}
            threading.Timer(0.5, self.send, [interrupt]).start()

    def turn(self, thread, prompt):
        text = [{"type": "text", "text": prompt, "text_elements": []}] if isinstance(prompt, str) else prompt
        self.calls += 1
        self.send({"id": self.calls, "method": "turn/start", "params": {
            "threadId": thread, "input": text, "model": MODEL, "summary": "auto",
            **self.scenario.get("permissions", READ_ONLY)}})
        deltas, turn_id = 0, None
        for message in self.read():
            method = message.get("method")
            if method and "id" in message:
                self.send({"id": message["id"], "result": self.answer(message)})
            if method == "turn/started":
                turn_id = message["params"]["turn"]["id"]
            tool_started = method == "item/started" and message["params"]["item"]["type"] == "commandExecution"
            late = self.scenario.get("steer_late")
            if not late and (tool_started or method == "item/agentMessage/delta"):
                self.steer(thread, turn_id)
            if method == "item/agentMessage/delta":
                deltas += 1
                if deltas == self.scenario.get("interrupt_after"):
                    self.calls += 1
                    self.send({"id": self.calls, "method": "turn/interrupt",
                               "params": {"threadId": thread, "turnId": turn_id}})
            if method == "turn/completed":
                if late:
                    self.steer(thread, turn_id)
                    next(message for message in self.read() if message.get("id") == self.calls)
                return

    def close(self):
        self.timer.cancel()
        self.proc.kill()
        self.proc.wait()

KEPT = re.compile(r"^(item/(?!commandExecution/outputDelta)|turn/(started|completed)|error$|serverRequest/|mcpServer/elicitation)")

def keep(obj, *keys):
    return {key: obj[key] for key in keys if key in obj}

def sanitize(direction, message, asked):
    if direction == "in":
        if "method" in message and "id" in message:
            asked[message["id"]] = message["method"]
        return message
    if "method" in message:
        return {k: v for k, v in message.items() if k != "emittedAtMs"} if KEPT.match(message["method"]) else None
    method, result = asked.get(message.get("id")), message.get("result")
    if method == "initialize":
        result = {}
    if method in ("thread/start", "thread/resume") and result:
        result = {**keep(result, "model", "reasoningEffort"), "thread": keep(result["thread"], "id")}
    if method == "config/read":
        result = {"config": keep(result["config"], "model", "model_reasoning_effort")}
    return dict(message, result=result) if "result" in message else message

def record(codex, name, out_dir):
    scenario, log = SCENARIOS[name], []
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.steps, server.asked = scenario.get("model", []), 0
    server.lock, server.stopped = threading.Lock(), threading.Event()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as scratch:
        scratch = os.path.realpath(scratch)
        home, work = os.path.join(scratch, "home"), os.path.join(scratch, "work")
        os.mkdir(home)
        os.mkdir(work)
        with open(os.path.join(work, "note.txt"), "w") as note:
            note.write("one\ntwo\n")
        with open(os.path.join(home, "config.toml"), "w") as config:
            config.write(f'model = "{MODEL}"\nmodel_reasoning_effort = "high"\nmodel_provider = "scripted"\n'
                         f'[model_providers.scripted]\nname = "scripted"\nwire_api = "responses"\n'
                         f'base_url = "http://127.0.0.1:{server.server_port}/v1"\n'
                         f'request_max_retries = 0\nstream_max_retries = 0\nsupports_websockets = false\n'
                         f'[analytics]\nenabled = false\n')
        session = Session(codex, scenario, home, work, log)
        thread = session.open() if "ask" not in scenario else None
        if "ask" in scenario:
            session.call("initialize", {"clientInfo": {"name": "polar_code", "title": "Polar Code", "version": "0.1.0"},
                                        "capabilities": {"experimentalApi": False, "requestAttestation": False}})
            session.send({"method": "initialized", "params": {}})
            for method, params in scenario["ask"]:
                session.call(method, params)
        if "title" in scenario:
            thread = session.call("thread/start", {
                "model": "gpt-6-luna", "ephemeral": True, "approvalPolicy": "never", "sandbox": "read-only",
                "baseInstructions": scenario["title"], "config": {"mcp_servers": {}}})["thread"]["id"]
            session.call("turn/start", {"threadId": thread, "effort": "low", "input": [
                {"type": "text", "text": "Polar bears?", "text_elements": []}]})
            for message in session.read():
                if message.get("method") == "turn/completed":
                    break
        for prompt in scenario["turns"]:
            session.turn(thread, prompt)
        session.close()
        if "resume" in scenario:
            log.clear()
            session = Session(codex, scenario, home, work, log)
            thread = session.open(resume=thread)
            for prompt in scenario["resume"]:
                session.turn(thread, prompt)
            session.close()
        server.stopped.set()
        server.shutdown()
        asked, lines = {}, []
        for direction, message in log:
            cleaned = sanitize(direction, message, asked)
            if cleaned is not None:
                lines.append(json.dumps({"dir": direction, "line": cleaned}))
        text = "\n".join(lines) + "\n"
    text = text.replace(work, WORK).replace(ROOT, "/polar-code")
    text = text.replace(os.path.expanduser("~"), "/home/user")
    user = os.path.basename(os.path.expanduser("~"))
    if user in text:
        sys.exit(f"refusing to write {name}: it still contains the user name {user!r}")
    with open(os.path.join(out_dir, name + ".jsonl"), "w") as out:
        out.write(text)
    return f"{name}: {len(lines)} lines"

def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    codex, out_dir, *names = sys.argv[1:]
    with ThreadPoolExecutor(4) as pool:
        for line in pool.map(lambda name: record(codex, name, out_dir), names or SCENARIOS):
            print(line)

if __name__ == "__main__":
    main()
