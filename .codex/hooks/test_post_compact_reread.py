#!/usr/bin/env python3
"""Tests for post_compact_reread.py, run as the harness runs it: a subprocess
fed SessionStart JSON on stdin.

Run: python3 .codex/hooks/test_post_compact_reread.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HOOK = Path(__file__).resolve().parent / "post_compact_reread.py"


def sh(args, cwd):
    subprocess.run(args, cwd=cwd, check=True, capture_output=True)


def ungoverned_env():
    """The caller's environment minus any Company OS task context."""
    return {key: value for key, value in os.environ.items() if not key.startswith("HSM_")}


class StubCompanyOs:
    """Local Company OS stand-in for the two continuity endpoints."""

    def __init__(self, readback_status=200):
        self.requests = []
        stub = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                stub.requests.append({"path": self.path, "body": body,
                                      "principal": self.headers.get("X-HSM-Principal-Token")})
                if self.path == "/context-reset":
                    status, reply = 200, {"recorded": True, "receipt_id": "reset-1"}
                elif readback_status != 200:
                    status, reply = readback_status, {"error": "unavailable"}
                else:
                    status, reply = 200, {"recorded": True, "state": {
                        "task_id": body["task_id"], "title": "Ship the invoice export",
                        "state": "in_progress", "boundary": {"latest_run_status": "running",
                                                             "checked_out_by": "worker-a"},
                        "facts": [{"text": "Export endpoint merged"}],
                        "next_pending_decision": "checkout_held"}}
                raw = json.dumps(reply).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def log_message(self, *args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def url(self, path):
        return f"http://127.0.0.1:{self.server.server_address[1]}{path}"

    def close(self):
        self.server.shutdown()
        self.server.server_close()


class PostCompactReread(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        sh(["git", "init", "-q"], self.root)
        for rel in ["AGENTS.md", "src/AGENTS.md", "src/api/AGENTS.md", "web/AGENTS.md"]:
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.root / rel).write_text("# rules\n")
        (self.root / "CLAUDE.md").write_text("# Claude\n\n@AGENTS.md\n")
        (self.root / "src/api/handler.rs").write_text("fn main() {}\n")
        (self.root / "docs").mkdir()
        (self.root / "docs/readme.md").write_text("x\n")
        sh(["git", "add", "-A"], self.root)
        sh(["git", "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "init"], self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def run_hook(self, harness, payload, cwd=None, env=None):
        result = subprocess.run(
            [sys.executable, str(HOOK), "--harness", harness],
            input=json.dumps(payload),
            capture_output=True,
            text=True,
            cwd=cwd or self.root,
            env=env if env is not None else ungoverned_env(),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def compact(self, cwd=None):
        return {"hook_event_name": "SessionStart", "source": "compact", "cwd": str(cwd or self.root)}

    def test_lists_closer_agents_for_changed_paths(self):
        (self.root / "src/api/handler.rs").write_text("fn main() { changed(); }\n")
        out = self.run_hook("claude", self.compact())
        self.assertIn("- src/AGENTS.md", out)
        self.assertIn("- src/api/AGENTS.md", out)
        self.assertNotIn("web/AGENTS.md", out, "unchanged areas are not in play")

    def test_claude_skips_root_when_claude_md_imports_it(self):
        (self.root / "src/api/handler.rs").write_text("changed\n")
        out = self.run_hook("claude", self.compact())
        self.assertNotIn("- AGENTS.md\n", out + "\n", "root is reloaded with CLAUDE.md after compaction")

    def test_claude_lists_root_without_the_import(self):
        (self.root / "CLAUDE.md").write_text("# Claude, no import\n")
        out = self.run_hook("claude", self.compact())
        self.assertIn("- AGENTS.md", out)

    def test_codex_always_lists_root(self):
        out = self.run_hook("codex", self.compact())
        self.assertIn("- AGENTS.md", out)

    def test_cwd_counts_as_in_play(self):
        out = self.run_hook("claude", self.compact(cwd=self.root / "web"), cwd=self.root / "web")
        self.assertIn("- web/AGENTS.md", out)

    def test_untracked_and_renamed_paths_count(self):
        (self.root / "web/new.ts").write_text("x\n")
        sh(["git", "mv", "docs/readme.md", "src/readme.md"], self.root)
        out = self.run_hook("claude", self.compact())
        self.assertIn("- web/AGENTS.md", out)
        self.assertIn("- src/AGENTS.md", out)

    def test_other_sources_print_nothing(self):
        (self.root / "src/api/handler.rs").write_text("changed\n")
        for source in ["startup", "resume", "clear", "fork"]:
            payload = dict(self.compact(), source=source)
            self.assertEqual(self.run_hook("codex", payload), "", source)

    def governed_env(self, stub):
        return dict(
            ungoverned_env(),
            HSM_COMPANY_ID="aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            HSM_TASK_ID="bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
            HSM_PRINCIPAL_TOKEN="hsmp_test_principal",
            HSM_COMPANY_OS_HOOK_CONTEXT_RESET_URL=stub.url("/context-reset"),
            HSM_COMPANY_OS_HOOK_STATE_READBACK_URL=stub.url("/state-readback"),
        )

    def test_governed_wipe_reports_the_reset_then_prints_the_read_back_state(self):
        stub = StubCompanyOs()
        self.addCleanup(stub.close)
        for source in ["resume", "clear", "compact"]:
            payload = dict(self.compact(), source=source, session_id="session-9")
            out = self.run_hook("claude", payload, env=self.governed_env(stub))
            self.assertIn("Ship the invoice export", out, source)
            self.assertIn("- Export endpoint merged", out, source)
        paths = [request["path"] for request in stub.requests]
        self.assertEqual(paths, ["/context-reset", "/state-readback"] * 3,
                         "each wipe is reported before the state is read back")
        self.assertEqual([r["body"]["source"] for r in stub.requests[::2]], ["resume", "clear", "compact"])
        self.assertEqual(stub.requests[0]["principal"], "hsmp_test_principal")
        self.assertEqual(stub.requests[1]["body"]["schema"], "hsm.company_os.agent_hook.state_readback.v1")

    def test_governed_startup_and_ungoverned_wipes_call_nothing(self):
        stub = StubCompanyOs()
        self.addCleanup(stub.close)
        self.run_hook("claude", dict(self.compact(), source="startup"), env=self.governed_env(stub))
        self.run_hook("claude", dict(self.compact(), source="resume"))
        self.assertEqual(stub.requests, [], "a fresh session has lost nothing; no task means no ledger")

    def test_failed_readback_says_governed_calls_stay_refused(self):
        stub = StubCompanyOs(readback_status=503)
        self.addCleanup(stub.close)
        out = self.run_hook("codex", dict(self.compact(), source="resume"), env=self.governed_env(stub))
        self.assertIn("state readback failed", out)
        self.assertIn("refused until the task state is read back", out)

    def test_clean_tree_at_root_prints_nothing_for_claude(self):
        self.assertEqual(self.run_hook("claude", self.compact()), "")

    def test_outside_git_and_bad_input_fail_safe(self):
        with tempfile.TemporaryDirectory() as plain:
            self.assertEqual(self.run_hook("codex", self.compact(cwd=Path(plain)), cwd=plain), "")
        result = subprocess.run(
            [sys.executable, str(HOOK), "--harness", "claude"],
            input="{not json", capture_output=True, text=True, cwd=self.root,
        )
        self.assertEqual((result.returncode, result.stdout), (0, ""))
        result = subprocess.run(
            [sys.executable, str(HOOK)], input="{}", capture_output=True, text=True, cwd=self.root,
        )
        self.assertEqual(result.returncode, 0, "a missing --harness must not block session start")


if __name__ == "__main__":
    unittest.main()
