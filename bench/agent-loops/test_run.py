"""End-to-end test of run.py with a scripted model on this computer. Costs nothing.

  python3 bench/agent-loops/test_run.py

All four real agents run; build `tools/` first. The stand-in model applies the known fix through their own
tools, so this proves that a correct fix is delivered, scored and recorded.
"""

import json
import os
import re
import shlex
import threading
import unittest
from unittest.mock import patch
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import run

TASK = "invoice-split"
MODEL = "qwen2.5:1.5b"
VERIFY = "persistent_verify"  # the one step that is a tool of its own


def fix_command(solved):
    files = {str(p.relative_to(run.TASKS / TASK / "solution")): p.read_text()
             for p in (run.TASKS / TASK / "solution").rglob("*.py")}
    if not solved:
        files = {"notes.txt": "nothing fixed\n"}
    script = f"import pathlib\nfor name, text in {files!r}.items(): pathlib.Path(name).write_text(text)"
    return f"python3 - <<'END'\n{script}\nEND\n"


def steps(instructions, solved):
    """The shell commands to run in order, then a closing sentence."""
    edit = fix_command(solved)
    if "classify_issue" not in instructions:
        return [edit, VERIFY, "The split now adds up.\n[oc:done]"]

    def tool(name, **arguments):  # omp offers roboomp's tools as shell commands
        return f"{name} -j {shlex.quote(json.dumps(arguments))}"

    sections = "\n\n".join(f"## {name}\nSee the diff." for name in ("Repro", "Cause", "Fix", "Verification"))
    return [
        tool("classify_issue", primary="bug", priority="prio:p2", rationale="The parts do not add up.", branch_slug="fix-invoice-split"),
        tool("gh_post_comment", body="I can reproduce this."),
        tool("repro_record", title="split", command="python3", output="9999", exit_code=0, reproduced=True),
        f"{edit}git add -A && git commit -qm 'fix: make split parts add up'",
        tool("gh_open_pr", title="fix: make split parts add up", body=f"{sections}\n\nFixes #1"),
        "Opened a pull request.",
    ]


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/v1/chat/completions" and getattr(self.server, "local", False):
            self.server.models.append(request["model"])
            if len(self.server.models) == 1:
                call = {"name": "bash", "arguments": json.dumps({"command": fix_command(True)})}
                message = {"content": None, "tool_calls": [{"id": "c1", "type": "function", "function": call}]}
            else:
                message = {"content": "Fixed the split."}
            return self.reply(200, "application/json", json.dumps({"choices": [{"message": message}]}).encode())
        if "input" not in request:  # Ollama's own model lookup
            return self.reply(404, "application/json", b"{}")
        if self.server.refuse:
            return self.reply(402, "application/json", b'{"error":{"message":"Insufficient Balance"}}')
        calls = [item for item in request["input"] if item.get("type") == "function_call"]
        offered = [tool.get("name", "") for tool in request.get("tools") or []]
        script = [step for step in steps(json.dumps(request), self.server.solved) if step != VERIFY or VERIFY in offered]
        last = len(calls) >= len(script) - 1
        step = (script[-1] if last else script[len(calls)]) if request.get("tools") else "ok"
        if last or not request.get("tools"):
            item = {"type": "message", "id": "m1", "role": "assistant", "status": "completed",
                    "content": [{"type": "output_text", "text": step, "annotations": []}]}
        else:
            item = {"type": "function_call", "id": f"f{len(calls)}", "call_id": f"c{len(calls)}",
                    "name": VERIFY if step == VERIFY else next((name for name in offered if name.endswith("bash")), "bash"),
                    "arguments": json.dumps({} if step == VERIFY else {"command": step}), "status": "completed"}
        usage = {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15,
                 "input_tokens_details": {"cached_tokens": 0}, "output_tokens_details": {"reasoning_tokens": 0}}
        response = {"id": "r1", "object": "response", "model": MODEL, "status": "completed", "output": [item],
                    "usage": usage}
        events = [{"type": "response.created", "response": {**response, "status": "in_progress", "output": []}},
                  {"type": "response.output_item.added", "output_index": 0, "item": item}]
        if item["type"] == "message":
            events.append({"type": "response.output_text.delta", "output_index": 0, "content_index": 0,
                           "item_id": "m1", "delta": step})
        events += [{"type": "response.output_item.done", "output_index": 0, "item": item},
                   {"type": "response.completed", "response": response}]
        self.reply(200, "text/event-stream",
                   "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events).encode())

    def do_GET(self):
        self.reply(200, "application/json", json.dumps(
            {"object": "list", "data": [{"id": MODEL}], "models": [{"name": MODEL, "model": MODEL}]}).encode())

    def reply(self, status, kind, body):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class RunTest(unittest.TestCase):
    def setUp(self):
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
        self.server.solved, self.server.refuse = True, False
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        old = os.environ.get("OLLAMA_BASE_URL")
        os.environ["OLLAMA_BASE_URL"] = f"http://127.0.0.1:{self.server.server_port}"
        self.addCleanup(lambda: os.environ.pop("OLLAMA_BASE_URL") if old is None
                        else os.environ.update(OLLAMA_BASE_URL=old))

    def outcome(self, agent):
        record = run.run_one(agent, TASK, 1, f"ollama/{MODEL}", keep=False)
        self.assertNotRegex(json.dumps(record), re.escape(str(Path.home())), "a record names the home folder")
        return record

    def test_local_url_with_namespaced_model(self):
        self.server.local = True
        self.server.models = []
        with patch.object(run, "LOCAL_URL", os.environ["OLLAMA_BASE_URL"] + "/v1"):
            record = run.run_one("code-agent", TASK, 1, "org/model", keep=False)
        self.assertEqual(set(self.server.models), {"org/model"})
        self.assertTrue(record["passed"], record["log_tail"] + record["test_output"])
        self.assertIn("split.py", record["diff"])

    def test_a_correct_fix_passes(self):
        for agent in run.AGENTS:
            with self.subTest(agent):
                record = self.outcome(agent)
                self.assertTrue(record["passed"], record["log_tail"] + record["test_output"])
                self.assertTrue(record["claimed_done"], record["log_tail"])
                self.assertIn("split.py", record["diff"])

    def test_a_wrong_fix_is_caught_even_if_the_agent_says_done(self):
        self.server.solved = False
        for agent in run.AGENTS:
            with self.subTest(agent):
                record = self.outcome(agent)
                self.assertFalse(record["passed"])
                self.assertTrue(record["claimed_done"], record["log_tail"])

    def test_an_account_refusal_is_not_scored_as_a_failure(self):
        self.server.refuse = True
        for agent in run.AGENTS:
            with self.subTest(agent):
                self.assertRegex(self.outcome(agent)["refused"] or "", "Insufficient Balance")


if __name__ == "__main__":
    unittest.main()
