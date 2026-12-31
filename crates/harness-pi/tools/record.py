#!/usr/bin/env python3
"""Record a real Pi session as a test fixture.

    record.py PI OUT_DIR [SCENARIO...]

PI is the `pi` program to run. Each SCENARIO is written to
OUT_DIR/SCENARIO.jsonl; with none named, all of them are recorded.

Pi itself is real, and so is every line it prints. The model is not: a local
server answers in the shape of the Chat Completions API with what the scenario
says, so recording needs no account and uses no quota. Pi gets a folder of its
own for its settings, so nothing of the recorder's own setup is read or written.

Each line of a transcript is {"dir": "in" | "out", "line": {...}}. "out" is what
Pi printed; "in" is what was sent to it. Events the adapter has no use for are
left out, and so are system prompts, usage and paths.
"""
import json, os, queue, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PIXEL = os.path.join(os.path.dirname(__file__), "..", "..", "harness-testkit", "src", "pixel.png")
UNUSED = {"turn_start", "turn_end", "agent_end", "queue_update", "tool_execution_update"}
EXTENSION = """export default function (pi) {
  pi.on("tool_call", async (event, ctx) => {
    if (event.toolName !== "bash") return;
    const choice = await ctx.ui.select("Allow this command?", ["Allow", "Block"]);
    if (choice !== "Allow") return { block: true, reason: "Blocked by the user" };
    const sure = await ctx.ui.confirm("Sure?", "It runs a command.");
    if (!sure) return { block: true, reason: "Not sure" };
  });
}
"""


def say(*words):
    return [{"content": word} for word in words]


def think(*words):
    return [{"reasoning_content": word} for word in words]


def tool(name, **arguments):
    return [{"tool": name, "arguments": arguments}]


def prompt(message, **more):
    return {"type": "prompt", "message": message, **more}


SCENARIOS = {
    "text-two-turns": {
        "model": [think("Think", "ing.") + say("Hel", "lo."), say("Hello ", "again.")],
        "sends": [prompt("hello"), "settled", prompt("once more"), "settled"],
    },
    "tools": {
        "model": [
            tool("bash", command="echo hi"), tool("read", path="note.txt"),
            tool("edit", path="note.txt", edits=[{"oldText": "two", "newText": "TWO"}]),
            tool("write", path="new.txt", content="hello\nthere\n"),
            tool("read", path="missing.txt"), say("Done."),
        ],
        "sends": [prompt("Use the tools."), "settled"],
    },
    "settings": {
        "sends": [
            {"type": "set_model", "provider": "local", "modelId": "deep/thinker:free"}, "answer",
            {"type": "set_thinking_level", "level": "xhigh"}, "answer",
            prompt("hello"), "settled",
        ],
        "model": [say("Hello.")],
    },
    "unknown-model": {
        "sends": [{"type": "set_model", "provider": "local", "modelId": "gone"}, "answer"],
        "model": [],
    },
    "steer-tool": {
        "sends": [prompt("Wait."), "tool_execution_start",
                  {"type": "steer", "message": "Also say done."}, "settled"],
        "model": [tool("bash", command="sleep 1"), say("Waited. Done.")],
    },
    "steer-interrupt": {
        "sends": [prompt("Count."), "delta", {"type": "steer", "message": "Never read."}, "answer",
                  {"type": "clear_queue"}, {"type": "abort"}, "settled", "answer",
                  prompt("Go on."), "settled"],
        "model": [say(*[f"{n} " for n in range(200)]), say("Carried on.")],
    },
    "failure": {
        "sends": [prompt("hello"), "settled"],
        "model": [{"status": 400, "error": "The model is on holiday."}],
    },
    "attachments": {
        "sends": [prompt("Look.\n\nAttached: /work/note.txt", images="pixel"), "settled"],
        "model": [say("A pixel.")],
    },
    "questions": {
        "extension": True,
        "sends": [prompt("Run it."), "select", {"value": "Allow"}, "confirm", {"confirmed": True},
                  "settled"],
        "model": [tool("bash", command="echo hi"), say("Ran.")],
    },
    "models": {"sends": [{"type": "get_available_models"}, "answer"], "model": []},
    "complete": {
        "args": ["--no-tools", "--no-extensions", "--no-skills", "--no-prompt-templates",
                 "--no-context-files", "--no-mcp", "--system-prompt", "Name this chat."],
        "sends": [
            {"type": "set_model", "provider": "local", "modelId": "small"}, "answer",
            {"type": "set_thinking_level", "level": "off"}, "answer",
            prompt("Polar bears?"), "settled",
        ],
        "model": [say("Polar bears")],
    },
}
MODELS = {"providers": {"local": {
    "name": "Local", "api": "openai-completions", "apiKey": "none", "models": [
        {"id": "small", "name": "Small", "reasoning": True, "input": ["text", "image"]},
        {"id": "deep/thinker:free", "name": "Thinker", "reasoning": True,
         "thinkingLevelMap": {"low": None, "xhigh": "xhigh"}},
        {"id": "plain", "name": "Plain"},
    ]}}}


def model_server(replies):
    waiting = iter(replies)

    class Model(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_POST(self):
            self.rfile.read(int(self.headers["content-length"]))
            reply = next(waiting)
            if isinstance(reply, dict):
                body = json.dumps({"error": {"message": reply["error"]}}).encode()
                self.send_response(reply["status"])
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
                return
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.end_headers()
            reason = "stop"
            try:
                for number, part in enumerate(reply):
                    if "tool" in part:
                        reason = "tool_calls"
                        part = {"tool_calls": [{
                            "index": 0, "id": f"call_{id(part)}", "type": "function",
                            "function": {"name": part["tool"],
                                         "arguments": json.dumps(part["arguments"])}}]}
                    self.chunk(part)
                    time.sleep(0.05 if number else 0)
                self.chunk({}, reason)
                self.wfile.write(b"data: [DONE]\n\n")
            except OSError:
                pass

        def chunk(self, delta, reason=None):
            choice = {"index": 0, "delta": delta, "finish_reason": reason}
            line = {"id": "x", "object": "chat.completion.chunk", "model": "small",
                    "choices": [choice]}
            self.wfile.write(f"data: {json.dumps(line)}\n\n".encode())
            self.wfile.flush()

    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def clean(line, folder):
    message = line.get("message")
    if line["type"] in UNUSED or isinstance(message, dict) and message["role"] in ("system", "toolResult"):
        return None
    line = json.loads(json.dumps(line).replace(os.path.realpath(folder), "/work").replace(folder, "/work"))
    line.pop("usage", None)
    if isinstance(line.get("message"), dict):
        line["message"].pop("usage", None)
    data = line.get("data")
    if isinstance(data, dict):
        data.pop("sessionFile", None)
        for model in data.get("models", []) + [data.get("model") or {}, data]:
            model.pop("baseUrl", None)
    return line


def reached(wanted, line):
    if wanted == "answer":
        return line["type"] == "response"
    if wanted == "settled":
        return line["type"] == "agent_settled"
    if wanted == "delta":
        return line.get("assistantMessageEvent", {}).get("type") == "text_delta"
    return wanted in (line["type"], line.get("method"))


def record(pi, name, out_dir):
    scenario = SCENARIOS[name]
    server = model_server(scenario["model"])
    with tempfile.TemporaryDirectory() as folder:
        work, agent = os.path.join(folder, "work"), os.path.join(folder, "agent")
        os.makedirs(work)
        os.makedirs(agent)
        with open(os.path.join(work, "note.txt"), "w") as note:
            note.write("one\ntwo\nthree\n")
        models = json.loads(json.dumps(MODELS))
        models["providers"]["local"]["baseUrl"] = f"http://127.0.0.1:{server.server_port}/v1"
        with open(os.path.join(agent, "models.json"), "w") as file:
            json.dump(models, file)
        args = [pi, "--mode", "rpc", *scenario.get("args", [])]
        if scenario.get("extension"):
            path = os.path.join(folder, "ask.js")
            with open(path, "w") as file:
                file.write(EXTENSION)
            args += ["--extension", path]
        env = {**os.environ, "PI_CODING_AGENT_DIR": agent, "PI_OFFLINE": "1"}
        process = subprocess.Popen(args, cwd=work, env=env, stdin=subprocess.PIPE,
                                   stdout=subprocess.PIPE)
        printed, transcript, last_asked, calls = queue.Queue(), [], None, 0

        def read():
            for raw in process.stdout:
                printed.put(json.loads(raw))
            printed.put(None)

        threading.Thread(target=read, daemon=True).start()

        def wait_for(wanted):
            nonlocal last_asked
            while True:
                line = printed.get(timeout=30)
                if line is None:
                    sys.exit(f"{name}: Pi stopped while waiting for {wanted}")
                if line["type"] == "extension_ui_request":
                    last_asked = line["id"]
                kept = clean(line, work)
                if kept:
                    transcript.append({"dir": "out", "line": kept})
                if reached(wanted, line):
                    return

        for step in [{"type": "get_state"}, "answer", *scenario["sends"]]:
            if isinstance(step, str):
                wait_for(step)
                continue
            line = dict(step)
            if "type" in line:
                calls += 1
                line["id"] = calls
            else:
                line.update(id=last_asked, type="extension_ui_response")
            if line.get("images") == "pixel":
                import base64
                with open(PIXEL, "rb") as image:
                    data = base64.b64encode(image.read()).decode()
                line["images"] = [{"type": "image", "data": data, "mimeType": "image/png"}]
            transcript.append({"dir": "in", "line": line})
            process.stdin.write((json.dumps(line) + "\n").encode())
            process.stdin.flush()
        process.stdin.close()
        process.wait(10)
    server.shutdown()
    with open(os.path.join(out_dir, f"{name}.jsonl"), "w") as file:
        for entry in transcript:
            file.write(json.dumps(entry) + "\n")
    print(f"{name}: {len(transcript)} lines")


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    for wanted in sys.argv[3:] or SCENARIOS:
        record(sys.argv[1], wanted, sys.argv[2])
