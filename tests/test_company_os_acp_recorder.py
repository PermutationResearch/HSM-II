"""The broker's ACP recorder keeps desktop provider chats in Company OS.

Each test runs the real recorder process between a scripted ACP client (the
test) and a fake provider adapter, against a fake Company OS conversation
endpoint, so what is checked is the observable wire behaviour.
"""

import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RECORDER = ROOT / "scripts" / "company-os-acp-recorder.py"
COMPANY_ID = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
RUN_ID = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
GRANT = "grant-payload"
SIGNATURE = "grant-signature"

# A provider adapter that knows only the sessions it created in this process,
# like a provider whose on-disk transcript is gone.
FAKE_ADAPTER = r'''
import json, sys
sessions = set()
prompts_log = open(sys.argv[1], "a", encoding="utf-8")
def send(message):
    sys.stdout.write(json.dumps(message) + "\n"); sys.stdout.flush()
print("adapter banner (not ACP)", flush=True)
for line in sys.stdin:
    message = json.loads(line)
    method, params = message.get("method"), message.get("params") or {}
    if method == "session/new":
        sid = "prov-%d" % (len(sessions) + 1)
        sessions.add(sid)
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"sessionId": sid, "modes": None}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32002, "message": "Session not found"}})
    elif method == "session/prompt":
        sid = params["sessionId"]
        if sid not in sessions:
            send({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32002, "message": "unknown session"}})
            continue
        texts = [block["text"] for block in params["prompt"] if block.get("type") == "text"]
        prompts_log.write(json.dumps({"sessionId": sid, "texts": texts}) + "\n"); prompts_log.flush()
        for chunk in ("Reply to: ", texts[-1]):
            send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid,
                  "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": chunk}}}})
        send({"jsonrpc": "2.0", "id": message["id"], "result": {"stopReason": "end_turn"}})
'''


class FakeCompanyOs:
    """In-memory stand-in for the provider-conversation endpoint."""

    def __init__(self) -> None:
        self.messages = {}  # session_id -> list of (turn_id, role, text)
        self.requests = []
        owner = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                owner.requests.append((self.path, dict(self.headers), body))
                expected = (
                    f"/api/company/companies/{COMPANY_ID}/agent-runs/{RUN_ID}"
                    "/capability-actions/conversation"
                )
                if (
                    self.path != expected
                    or self.headers.get("X-HSM-Run-Capability-Grant") != GRANT
                    or self.headers.get("X-HSM-Run-Capability-Signature") != SIGNATURE
                ):
                    self.send_response(401)
                    self.end_headers()
                    return
                session = body["session_id"]
                if body["operation"] == "append":
                    owner.messages.setdefault(session, []).append(
                        (body["turn_id"], body["role"], body["text"])
                    )
                    reply = {"ok": True}
                else:
                    stored = owner.messages.get(session)
                    reply = (
                        {"ok": True, "found": True, "summary_context": "",
                         "messages": [{"role": r, "text": t} for _, r, t in stored]}
                        if stored else {"ok": True, "found": False}
                    )
                data = json.dumps(reply).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


class RecorderSession:
    def __init__(self, company_os: FakeCompanyOs, workdir: Path) -> None:
        adapter = workdir / "fake_adapter.py"
        adapter.write_text(FAKE_ADAPTER, encoding="utf-8")
        self.prompts_log = workdir / "prompts.jsonl"
        env = {
            "PATH": os.environ.get("PATH", ""),
            "HSM_CONSOLE_URL": company_os.url,
            "HSM_COMPANY_OS_RUN_GRANT": GRANT,
            "HSM_COMPANY_OS_RUN_GRANT_SIGNATURE": SIGNATURE,
            "HSM_COMPANY_ID": COMPANY_ID,
            "HSM_COMPANY_OS_RUN_ID": RUN_ID,
        }
        self.process = subprocess.Popen(
            [sys.executable, str(RECORDER), "--", sys.executable, str(adapter), str(self.prompts_log)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        self.lines: "queue.Queue[bytes]" = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        for raw in iter(self.process.stdout.readline, b""):
            self.lines.put(raw)

    def send(self, message: dict) -> None:
        self.process.stdin.write(json.dumps(message).encode() + b"\n")
        self.process.stdin.flush()

    def until(self, predicate, timeout: float = 10.0) -> list:
        seen = []
        while True:
            raw = self.lines.get(timeout=timeout)
            try:
                message = json.loads(raw)
            except ValueError:
                message = raw
            seen.append(message)
            if isinstance(message, dict) and predicate(message):
                return seen

    def finish(self) -> str:
        self.process.stdin.close()
        self.process.wait(timeout=20)
        return self.process.stderr.read().decode()

    def prompts(self) -> list:
        return [json.loads(line) for line in self.prompts_log.read_text().splitlines()]


def prompt(request_id, session_id, text):
    return {"jsonrpc": "2.0", "id": request_id, "method": "session/prompt",
            "params": {"sessionId": session_id, "prompt": [{"type": "text", "text": text}]}}


class AcpRecorderTest(unittest.TestCase):
    def setUp(self) -> None:
        self.company_os = FakeCompanyOs()
        self.tmp = tempfile.TemporaryDirectory()
        self.session = RecorderSession(self.company_os, Path(self.tmp.name))

    def tearDown(self) -> None:
        process = self.session.process
        if process.poll() is None:
            process.kill()
            process.wait()
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream and not stream.closed:
                stream.close()
        self.company_os.close()
        self.tmp.cleanup()

    def test_each_turn_lands_in_company_os_and_frames_pass_through(self) -> None:
        s = self.session
        banner = s.lines.get(timeout=10)
        self.assertEqual(banner, b"adapter banner (not ACP)\n", "non-ACP output passes through")
        s.send({"jsonrpc": "2.0", "id": 1, "method": "session/new", "params": {"cwd": "/w", "mcpServers": []}})
        created = s.until(lambda m: m.get("id") == 1)[-1]
        self.assertEqual(created["result"]["sessionId"], "prov-1")
        s.send(prompt(2, "prov-1", "What does Dupont still owe?"))
        frames = s.until(lambda m: m.get("id") == 2)
        chunks = [f["params"]["update"]["content"]["text"] for f in frames if isinstance(f, dict) and f.get("method")]
        self.assertEqual(chunks, ["Reply to: ", "What does Dupont still owe?"])
        stderr = s.finish()
        self.assertEqual(s.process.returncode, 0, stderr)
        recorded = self.company_os.messages["prov-1"]
        self.assertEqual(
            [(role, text) for _, role, text in recorded],
            [("user", "What does Dupont still owe?"), ("assistant", "Reply to: What does Dupont still owe?")],
        )
        self.assertEqual(recorded[0][0], recorded[1][0], "user prompt and reply share one turn")

    def test_lost_provider_session_is_rebuilt_from_company_os(self) -> None:
        self.company_os.messages["lost-1"] = [
            ("t1", "user", "Draft the Dupont reminder."),
            ("t1", "assistant", "Drafted; it cites invoice 42."),
        ]
        s = self.session
        s.send({"jsonrpc": "2.0", "id": 7, "method": "session/load",
                "params": {"sessionId": "lost-1", "cwd": "/w", "mcpServers": []}})
        frames = s.until(lambda m: m.get("id") == 7)
        replayed = [
            (f["params"]["update"]["sessionUpdate"], f["params"]["update"]["content"]["text"])
            for f in frames if isinstance(f, dict) and f.get("method") == "session/update"
        ]
        self.assertEqual(replayed, [
            ("user_message_chunk", "Draft the Dupont reminder."),
            ("agent_message_chunk", "Drafted; it cites invoice 42."),
        ])
        self.assertNotIn("error", frames[-1], "the desktop's load succeeds")
        self.assertTrue(all(f["params"]["sessionId"] == "lost-1" for f in frames
                            if isinstance(f, dict) and f.get("method")), "the desktop keeps its session id")

        s.send(prompt(8, "lost-1", "Now send it."))
        frames = s.until(lambda m: m.get("id") == 8)
        self.assertEqual(frames[-1]["result"]["stopReason"], "end_turn")
        self.assertTrue(all(f["params"]["sessionId"] == "lost-1" for f in frames if f.get("method")))
        s.finish()

        [sent] = s.prompts()
        self.assertEqual(sent["sessionId"], "prov-1", "the prompt went to the fresh provider session")
        self.assertIn("restored from Company OS", sent["texts"][0])
        self.assertIn("Drafted; it cites invoice 42.", sent["texts"][0])
        self.assertEqual(sent["texts"][-1], "Now send it.")
        self.assertEqual(
            [(role, text) for _, role, text in self.company_os.messages["lost-1"][2:]],
            [("user", "Now send it."), ("assistant", "Reply to: Now send it.")],
            "the new turn joins the same Company OS conversation, without the restore preamble",
        )

    def test_unknown_session_keeps_the_providers_error(self) -> None:
        s = self.session
        s.send({"jsonrpc": "2.0", "id": 3, "method": "session/load",
                "params": {"sessionId": "never-recorded", "cwd": "/w", "mcpServers": []}})
        response = s.until(lambda m: m.get("id") == 3)[-1]
        self.assertEqual(response["error"]["message"], "Session not found")
        s.finish()


if __name__ == "__main__":
    unittest.main()
