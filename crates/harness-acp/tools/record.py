#!/usr/bin/env python3
"""Record a real ACP agent, OpenCode, as test fixtures.

    record.py OPENCODE OUT_DIR [SCENARIO...]

OPENCODE is the `opencode` program to run. Each SCENARIO is written to
OUT_DIR/SCENARIO.jsonl; with none named, all of them are recorded.

OpenCode is real, and so is every line it prints. The model is not: a local
server answers in the shape of the chat completions API with what the
scenario says, so recording needs no account, uses no quota and gives the
same session every time. OpenCode gets an empty home folder, so nothing of
the recorder's own setup is read or written.

The `browser-tool` scenario offers the polar-mcp example `canned_tools`:
`cargo build -p polar-mcp --example canned_tools` first.

The `complete` scenarios run `opencode run` once, with the arguments of
`opencode::complete_args` and the title agent denied every tool, as
`opencode::without_tools` does; change them together. Their "in" line holds
the arguments and their "out" lines what was printed.

Each line of a transcript is {"dir": "in" | "out", "line": {...}}. "out" is
what the agent printed; "in" is what was sent to it. Paths are replaced, and
the agent's list of slash commands is left out.
"""
import json, os, re, subprocess, sys, tempfile, threading
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

WORK = "/work"
ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
EDIT = ["edit", {"filePath": "note.txt", "oldString": "two", "newString": "TWO"}]

SCENARIOS = {
    "text-two-turns": {"turns": ["Say hello.", "And again."],
                       "model": [{"reason": "Greeting them.", "text": "Hello there."}, {"text": "Hello again."}]},
    "command": {"turns": ["Show the note, then fail."],
                "model": [{"text": "Running it.", "call": ["bash", {"command": "cat note.txt", "description": "Show"}]},
                          {"call": ["read", {"filePath": "missing.txt"}]}, {"text": "One worked."}]},
    "command-always": {"turns": ["Run it twice."], "answer": "allow_always",
                       "model": [{"call": ["bash", {"command": "cat note.txt", "description": "Show"}]},
                                 {"call": ["bash", {"command": "cat note.txt", "description": "Show"}]}, {"text": "Twice."}]},
    "edit-allowed": {"turns": ["Edit the note."],
                     "model": [{"call": ["read", {"filePath": "note.txt"}]}, {"call": EDIT}, {"text": "Edited."}]},
    "edit-declined": {"turns": ["Edit the note.", "Never mind."], "answer": "reject_once",
                      "model": [{"call": ["read", {"filePath": "note.txt"}]}, {"call": EDIT}, {"text": "Fine."}]},
    "interrupt": {"turns": ["Count.", "Carry on."], "interrupt_after": 3,
                  "model": [{"text": "one two three four five six", "hang": True}, {"text": "Carried on."}]},
    "failure": {"turns": ["Hello."], "model": [{"status": 400}]},
    "steer-tool": {"turns": ["Wait."], "steer": "Also say done.",
                   "model": [{"call": ["bash", {"command": "sleep 1", "description": "Wait"}]}, {"text": "Waited. Done."}]},
    "steer-text": {"turns": ["Count."], "steer": "Now backwards.",
                   "model": [{"text": "one two three", "slow": True}, {"text": "three two one"}]},
    "steer-interrupt": {"turns": ["Wait.", "Carry on."], "steer": "Also say done.", "interrupt_steer": True,
                        "model": [{"call": ["bash", {"command": "sleep 5", "description": "Wait"}]},
                                  {"text": "Carried on."}]},
    "attachments": {"turns": [[{"type": "image", "mimeType": "image/png", "data": PNG},
                               {"type": "resource_link", "uri": "file:///work/note.txt", "name": "note.txt"},
                               {"type": "text", "text": "What is this?"}]],
                    "model": [{"text": "A pixel and a note."}]},
    "browser-tool": {"turns": ["Look at the page."], "tools": True,
                     "model": [{"call": ["polar_browser_snapshot", {}]}, {"text": "Seen."}]},
    "switch-model": {"turns": ["Hello."], "set": [["model", "scripted/large"], ["effort", "high"]],
                     "model": [{"text": "Hello from the large one."}]},
    "resume": {"turns": ["Say hello."], "resume": ["And again."],
               "model": [{"text": "Hello there."}, {"text": "Hello again."}]},
    "models": {"turns": [], "list": True},
    "complete": {"turns": [], "complete": "scripted/small"},
    "complete-refused": {"turns": [], "complete": "scripted/missing"},
}

ASKED = "Name this chat.\n\n<message>\nFix the login bug\n</message>"

def complete_args(model):
    return ["run", "--standalone", "--agent", "title", "--model", model, "--archived",
            "--title", "Polar Code names a chat", "--format", "json", ASKED]

class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.send_error(404)

    def do_POST(self):
        asked = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        server, step, number = self.server, {"text": "A title"}, 0
        if asked.get("tools"):
            with server.lock:
                number, server.asked = server.asked, server.asked + 1
            step = server.steps[number] if number < len(server.steps) else {"text": "Done."}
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
        self.chunk({"role": "assistant", "content": ""})
        if "reason" in step:
            self.chunk({"reasoning_content": step["reason"]})
        for word in re.findall(r"\S+\s*", step.get("text", "")):
            self.chunk({"content": word})
            if step.get("slow"):
                server.stopped.wait(0.3)
        if step.get("hang"):
            server.stopped.wait(20)
            return
        if "call" in step:
            name, arguments = step["call"]
            self.chunk({"tool_calls": [{"index": 0, "id": f"call_{number}", "type": "function",
                                        "function": {"name": name, "arguments": json.dumps(arguments)}}]})
        self.chunk({}, "tool_calls" if "call" in step else "stop")
        self.wfile.write(b"data: [DONE]\n\n")

    def chunk(self, delta, finish=None):
        chunk = {"id": "c1", "object": "chat.completion.chunk", "created": 1, "model": "small",
                 "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
        self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.flush()

class Session:
    def __init__(self, opencode, scenario, env, work, log):
        self.scenario, self.log, self.work, self.calls, self.steer_call = scenario, log, work, 0, None
        self.proc = subprocess.Popen([opencode, "acp"], cwd=work, env=env, text=True,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.timer = threading.Timer(40, self.proc.kill)
        self.timer.start()

    def send(self, message):
        message = {"jsonrpc": "2.0", **message}
        self.log.append(("in", message))
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def call(self, method, params, on_message=lambda message: None):
        self.calls += 1
        call = self.calls
        self.send({"id": call, "method": method, "params": params})
        for line in self.proc.stdout:
            message = json.loads(line)
            self.log.append(("out", message))
            if message.get("id") == call and "method" not in message:
                return message.get("result")
            on_message(message)
        sys.exit("the agent stopped before the scenario ended")

    def initialize(self):
        return self.call("initialize", {
            "protocolVersion": 1,
            "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
            "clientInfo": {"name": "polar-code", "title": "Polar Code", "version": "0.1.0"}})

    def open(self, resume=None):
        self.initialize()
        params = {"cwd": self.work, "mcpServers": []}
        if self.scenario.get("tools"):
            tools = os.path.join(ROOT, "target", "debug", "examples", "canned_tools")
            params["mcpServers"] = [{"name": "polar", "command": tools, "args": [], "env": []}]
        if resume:
            self.call("session/resume", dict(params, sessionId=resume))
            return resume
        session = self.call("session/new", params)["sessionId"]
        for config, value in self.scenario.get("set", []):
            self.call("session/set_config_option", {"sessionId": session, "configId": config, "value": value})
        return session

    def steer(self, session):
        text = self.scenario.get("steer")
        if text is None or self.steer_call:
            return
        self.calls += 1
        self.steer_call = self.calls
        self.send({"id": self.calls, "method": "session/prompt",
                   "params": {"sessionId": session, "prompt": [{"type": "text", "text": text}]}})
        if self.scenario.get("interrupt_steer"):
            cancel = {"method": "session/cancel", "params": {"sessionId": session}}
            threading.Timer(0.5, self.send, [cancel]).start()

    def turn(self, session, prompt):
        chunks = 0

        def on_message(message):
            nonlocal chunks
            if message.get("method") == "session/request_permission":
                wanted = self.scenario.get("answer", "allow_once")
                option = next(o["optionId"] for o in message["params"]["options"] if o["kind"] == wanted)
                self.send({"id": message["id"], "result": {"outcome": {"outcome": "selected", "optionId": option}}})
            elif "id" in message and "method" in message:
                self.send({"id": message["id"], "error": {"code": -32601, "message": "Polar Code does not support this request."}})
            update = message.get("params", {}).get("update", {})
            if update.get("sessionUpdate") == "agent_message_chunk" or update.get("status") == "in_progress":
                self.steer(session)
            if update.get("sessionUpdate") == "agent_message_chunk":
                chunks += 1
                if chunks == self.scenario.get("interrupt_after"):
                    self.send({"method": "session/cancel", "params": {"sessionId": session}})

        blocks = [{"type": "text", "text": prompt}] if isinstance(prompt, str) else json.loads(
            json.dumps(prompt).replace("/work/", self.work + "/"))
        self.call("session/prompt", {"sessionId": session, "prompt": blocks}, on_message)
        while self.steer_call and not self.answered(self.steer_call):
            message = json.loads(self.proc.stdout.readline())
            self.log.append(("out", message))
            on_message(message)

    def answered(self, call):
        return any(direction == "out" and message.get("id") == call and "method" not in message
                   for direction, message in list(self.log))

    def close(self):
        self.timer.cancel()
        self.proc.kill()
        self.proc.wait()

def record(opencode, name, out_dir):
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
        config = {
            "model": "scripted/small", "small_model": "scripted/small", "autoupdate": False, "share": "disabled",
            "permission": {"edit": "ask", "bash": "ask", "polar_*": "ask"}, "enabled_providers": ["scripted"],
            "provider": {"scripted": {
                "npm": "@ai-sdk/openai-compatible", "name": "Scripted",
                "options": {"baseURL": f"http://127.0.0.1:{server.server_port}/v1", "apiKey": "made-up"},
                "models": {"small": {"name": "Small", "tool_call": True},
                           "large": {"name": "Large", "tool_call": True, "reasoning": True}}}}}
        env = {k: v for k, v in os.environ.items() if not k.startswith(("OPENCODE", "OPENAI", "ANTHROPIC", "XDG"))}
        env.update(HOME=home, XDG_CONFIG_HOME=home + "/config", XDG_DATA_HOME=home + "/data",
                   XDG_CACHE_HOME=home + "/cache", XDG_STATE_HOME=home + "/state",
                   OPENCODE_CONFIG_CONTENT=json.dumps(config), OPENCODE_DISABLE_MODELS_FETCH="1",
                   OPENCODE_DISABLE_AUTOUPDATE="1")
        if "complete" in scenario:
            args = complete_args(scenario["complete"])
            config["agent"] = {"title": {"permission": {"*": "deny"}}}
            env["OPENCODE_CONFIG_CONTENT"] = json.dumps(config)
            ran = subprocess.run([opencode, *args], cwd=work, env=env, text=True, timeout=40,
                                 stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            log.append(("in", {"args": args}))
            log.extend(("out", json.loads(line)) for line in ran.stdout.splitlines() if line.startswith("{"))
            scenario = {"turns": []}
        session = Session(opencode, scenario, env, work, log) if not log else None
        if session is None:
            pass
        elif "list" in scenario:
            session.initialize()
            session.call("session/list", {"cwd": work})
            opened = session.call("session/new", {"cwd": work, "mcpServers": []})
            model = next(option for option in opened["configOptions"] if option["category"] == "model")
            others = [entry["value"] for entry in model["options"] if entry["value"] != model["currentValue"]]
            for value in others + [model["currentValue"]]:
                session.call("session/set_config_option",
                             {"sessionId": opened["sessionId"], "configId": model["id"], "value": value})
        else:
            opened = session.open()
            for prompt in scenario["turns"]:
                session.turn(opened, prompt)
        if session:
            session.close()
        if "resume" in scenario:
            log.clear()
            session = Session(opencode, scenario, env, work, log)
            session.open(resume=opened)
            for prompt in scenario["resume"]:
                session.turn(opened, prompt)
            session.close()
        with open(os.path.join(work, "note.txt")) as note:
            if ("TWO" in note.read()) != (name == "edit-allowed"):
                sys.exit(f"{name}: the note does not hold what it should")
        server.stopped.set()
        server.shutdown()
        lines = [json.dumps({"dir": direction, "line": message}) for direction, message in log
                 if message.get("params", {}).get("update", {}).get("sessionUpdate") != "available_commands_update"]
    text = "\n".join(lines) + "\n"
    text = text.replace(work, WORK).replace(work.lstrip("/"), WORK.lstrip("/")).replace(ROOT, "/polar-code")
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
    opencode, out_dir, *names = sys.argv[1:]
    with ThreadPoolExecutor(4) as pool:
        for line in pool.map(lambda name: record(opencode, name, out_dir), names or SCENARIOS):
            print(line)

if __name__ == "__main__":
    main()
