#!/usr/bin/env python3
"""Tests for dev_session_leases.py (phase 1: warn, fail open).

Run: python3 .codex/hooks/test_dev_session_leases.py
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import dev_session_leases as leases  # noqa: E402

COMPANY = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"


class Stub:
    def __init__(self, response=None, error=None):
        self.calls = []
        self.response = response if response is not None else {"results": []}
        self.error = error

    def __call__(self, url, payload, token, timeout):
        self.calls.append({"url": url, "payload": payload, "token": token, "timeout": timeout})
        if self.error:
            raise leases.LeaseUnavailable(self.error)
        return self.response


class DevSessionLeaseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        subprocess.run(["git", "init", "-q"], cwd=self.root, check=True)
        (self.root / "src").mkdir()
        (self.root / "src/lib.rs").write_text("x\n")
        (self.root / leases.BINDING_FILE).write_text(
            f"HSM_COMPANY_ID={COMPANY}\nHSM_PRINCIPAL_TOKEN='hsmp_secret'\n"
        )
        self.key = leases.checkout_key(self.root)
        self.tmpdir_patch = patch.object(leases.tempfile, "gettempdir", return_value=str(self.root / ".tmp"))
        self.tmpdir_patch.start()
        self.env_patch = patch.dict(os.environ, {}, clear=False)
        self.env_patch.start()
        os.environ.pop("HSM_DEV_LEASE_BINDING_FILE", None)

    def tearDown(self):
        self.env_patch.stop()
        self.tmpdir_patch.stop()
        self.tmp.cleanup()

    def edit(self, tool="Edit", session="s-1", rel="src/lib.rs", **extra):
        data = {
            "tool_name": tool,
            "tool_input": {"file_path": str(self.root / rel)},
            "session_id": session,
            "cwd": str(self.root),
        }
        data.update(extra)
        return data

    def test_edit_sends_checkout_scoped_paths_and_binding_token(self):
        stub = Stub()
        self.assertIsNone(leases.after_edit(self.edit(), "claude", stub))
        self.assertEqual(len(stub.calls), 1)
        call = stub.calls[0]
        self.assertTrue(call["url"].endswith(f"/companies/{COMPANY}/workspace/file-leases/ensure"))
        self.assertEqual(call["payload"]["paths"], [f"checkouts/{self.key}/src/lib.rs"])
        self.assertEqual(call["payload"]["harness"], "claude")
        self.assertEqual(call["payload"]["ttl_seconds"], leases.TTL_SECONDS)
        self.assertEqual(call["token"], "hsmp_secret", "quotes stripped from the binding value")
        self.assertLessEqual(call["timeout"], 0.3)

    def test_codex_apply_patch_leases_every_file_in_the_patch(self):
        patch_text = (
            "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-x\n+y\n"
            "*** Add File: docs/new.md\n+hi\n*** Update File: old.rs\n*** Move to: src/moved.rs\n*** End Patch\n"
        )
        stub = Stub()
        data = {"tool_name": "apply_patch", "tool_input": {"command": patch_text},
                "session_id": "s-3", "cwd": str(self.root)}
        leases.after_edit(data, "codex", stub)
        self.assertEqual(
            stub.calls[0]["payload"]["paths"],
            [f"checkouts/{self.key}/{p}" for p in ["src/lib.rs", "docs/new.md", "old.rs", "src/moved.rs"]],
        )

    def test_conflict_returns_a_warning_naming_the_holder(self):
        stub = Stub({"results": [{
            "path": f"checkouts/{self.key}/src/lib.rs",
            "outcome": "conflict",
            "holder_agent_id": "op/dev:codex:other-session",
            "holder_expires_at": "2026-10-06T10:00:00Z",
        }]})
        warning = leases.after_edit(self.edit(), "claude", stub)
        self.assertIsNotNone(warning)
        self.assertIn("src/lib.rs: being edited by codex:other-session", warning)
        self.assertNotIn("checkouts/", warning, "the model sees repo paths, not lease keys")
        output = json.loads(leases.post_tool_output(warning))
        self.assertEqual(output["hookSpecificOutput"]["hookEventName"], "PostToolUse")
        self.assertEqual(output["hookSpecificOutput"]["additionalContext"], warning)

    def test_skips_non_edits_failed_edits_outside_paths_and_unknown_harness(self):
        stub = Stub()
        self.assertIsNone(leases.after_edit(self.edit(tool="Bash"), "claude", stub))
        self.assertIsNone(leases.after_edit(self.edit(is_error=True), "claude", stub), "failed edit")
        outside = self.edit()
        outside["tool_input"] = {"file_path": "/etc/hosts"}
        self.assertIsNone(leases.after_edit(outside, "claude", stub))
        self.assertIsNone(leases.after_edit(self.edit(rel="src"), "claude", stub), "directory")
        self.assertIsNone(leases.after_edit(self.edit(), "cursor", stub), "unknown harness")
        self.assertEqual(stub.calls, [])

    def test_no_binding_means_no_call(self):
        (self.root / leases.BINDING_FILE).unlink()
        stub = Stub()
        self.assertIsNone(leases.after_edit(self.edit(), "codex", stub))
        self.assertEqual(stub.calls, [])

    def test_worktree_falls_back_to_main_checkout_binding(self):
        subprocess.run(["git", "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "i"],
                       cwd=self.root, check=True)
        wt = self.root / "wt"
        subprocess.run(["git", "worktree", "add", "-q", str(wt)], cwd=self.root, check=True)
        (wt / "f.txt").write_text("x\n")
        stub = Stub()
        data = {"tool_name": "Write", "tool_input": {"file_path": str(wt / "f.txt")},
                "session_id": "s-2", "cwd": str(wt)}
        leases.after_edit(data, "codex", stub)
        self.assertEqual(len(stub.calls), 1, "binding found in the main checkout")
        self.assertEqual(stub.calls[0]["payload"]["paths"], [f"checkouts/{leases.checkout_key(wt.resolve())}/f.txt"])

    def test_unavailable_fails_open_warns_once_and_backs_off(self):
        down = Stub(error="connection refused")
        first = leases.after_edit(self.edit(), "claude", down)
        self.assertIn("unavailable", first or "")
        self.assertIsNone(leases.after_edit(self.edit(), "claude", down))
        self.assertEqual(len(down.calls), 1, "inside the backoff window no call is made")

    def test_transport_exceptions_never_escape(self):
        def broken(*_args):
            raise ValueError("unexpected")
        self.assertIsNone(leases.after_edit(self.edit(), "claude", broken))

    def test_session_end_releases_the_session(self):
        stub = Stub({"released": 2})
        leases.session_end({"session_id": "s-1", "cwd": str(self.root)}, "codex", stub)
        self.assertEqual(len(stub.calls), 1)
        self.assertTrue(stub.calls[0]["url"].endswith("/workspace/file-leases/release-session"))
        self.assertEqual(stub.calls[0]["payload"]["session_id"], "s-1")
        leases.session_end({"session_id": "s-1", "cwd": str(self.root)}, "codex", Stub(error="down"))


if __name__ == "__main__":
    unittest.main()
