#!/usr/bin/env python3

from __future__ import annotations

import json
import io
import os
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import company_os_governance_hook as hook
import trauma_guard


class StubTransport:
    def __init__(self):
        self.requests = []
        self.responses = {
            "/admission": {
                "allowed": True,
                "admission_id": "admission-1",
                "budget": {"allowed": True},
                "execution_lane": "vcs_broker",
                "verifier": {"separate": True, "receipt_id": "verify-1"},
            },
            "/receipt": {
                "recorded": True,
                "receipt_id": "receipt-1",
                "repair": True,
                "consecutive_failures": 2,
                "escalation_reason": "two consecutive tool failures",
                "context_recovery_path": "/api/company/companies/a/ops/overview",
            },
        }

    def __call__(self, url, payload, principal_token):
        path = "/admission" if url.endswith("/admission") else "/receipt"
        self.requests.append(
            {"url": url, "body": payload, "principal_token": principal_token}
        )
        return self.responses[path]


class GovernanceHookTests(unittest.TestCase):
    def governed_env(self):
        return {
            "HSM_COMPANY_OS_HOOK_MODE": "enforce",
            "HSM_COMPANY_ID": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
            "HSM_TASK_ID": "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
            "HSM_TASK_LEASE_ID": "lease-7",
            "HSM_PRINCIPAL_TOKEN": "hsmp_test_secret_material",
            "HSM_COMPANY_API_BEARER_TOKEN": "transport-secret-material",
            "HSM_COMPANY_OS_HOOK_ADMISSION_URL": "https://company.invalid/admission",
            "HSM_COMPANY_OS_HOOK_RECEIPT_URL": "https://company.invalid/receipt",
        }

    def test_classifies_vcs_cost_and_high_stakes_without_granting(self):
        effect = hook.classify(
            "Bash", {"command": "git push origin main && cargo test --lib"}
        )
        self.assertTrue(effect.mutating)
        self.assertTrue(effect.vcs)
        self.assertTrue(effect.cost_incurring)
        self.assertTrue(effect.high_stakes)

    def test_redacts_secret_keys_and_bearers_from_summary(self):
        summary = hook.bounded_summary(
            {
                "command": "curl -H 'Authorization: Bearer abcdefghijklmnop' /x",
                "api_key": "sk-test_abcdefghijklmno",
            }
        )
        self.assertNotIn("abcdefghijklmnop", summary)
        self.assertNotIn("sk-test", summary)
        self.assertIn("[REDACTED]", summary)

    def test_enforce_mode_requires_governed_context(self):
        with patch.dict(os.environ, {"HSM_COMPANY_OS_HOOK_MODE": "enforce"}, clear=True):
            with self.assertRaisesRegex(hook.HookRefusal, "HSM_COMPANY_ID"):
                hook.pre_tool(
                    {"tool_name": "Write", "tool_input": {"file_path": "/tmp/x"}},
                    "enforce",
                )

    def test_partial_governed_context_defaults_to_enforce(self):
        with patch.dict(os.environ, {"HSM_TASK_ID": "task-1"}, clear=True):
            self.assertEqual(hook.hook_mode(), "enforce")
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(hook.hook_mode(), "audit")

    def test_pre_admission_sends_digest_and_never_sends_raw_tokens(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            data = {
                "session_id": "session-1",
                "tool_use_id": "call-1",
                "tool_name": "Bash",
                "tool_input": {
                    "command": "cargo test --lib",
                    "token": "sk-test_abcdefghijklmno",
                },
            }
            self.assertEqual(hook.pre_tool(data, "enforce"), 0)
            recorded = transport.requests[-1]
            self.assertEqual(recorded["body"]["call_id"], "call-1")
            self.assertEqual(recorded["body"]["effect"]["cost_incurring"], True)
            self.assertNotIn("sk-test_", json.dumps(recorded["body"]))
            self.assertEqual(
                recorded["principal_token"],
                "hsmp_test_secret_material",
            )

    def test_direct_vcs_is_refused_even_when_authority_selects_broker_lane(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "route this operation"):
                hook.pre_tool(
                    {
                        "tool_name": "Bash",
                        "tool_input": {"command": "git status"},
                    },
                    "enforce",
                )

    def test_high_stakes_admission_requires_separate_verifier_receipt(self):
        transport = StubTransport()
        transport.responses["/admission"]["verifier"] = {"separate": False}
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ):
            with self.assertRaisesRegex(hook.HookRefusal, "separate verifier"):
                hook.pre_tool(
                    {
                        "tool_name": "Write",
                        "tool_input": {"file_path": "/workspace/skill-upsert.json"},
                    },
                    "enforce",
                )

    def test_failure_receipt_requires_repair_and_second_failure_escalation(self):
        transport = StubTransport()
        with patch.dict(os.environ, self.governed_env(), clear=True), patch.object(
            hook, "post_json", side_effect=transport
        ), patch.object(
            hook, "get_json", return_value={"task": {"state": "repair"}}
        ) as recovery:
            data = {
                "session_id": "session-1",
                "tool_use_id": "call-2",
                "tool_name": "Write",
                "tool_input": {"file_path": "/workspace/a"},
                "tool_error": "permission denied",
            }
            output = io.StringIO()
            with redirect_stdout(output):
                self.assertEqual(hook.post_tool(data, "enforce"), 0)
            body = transport.requests[-1]["body"]
            self.assertEqual(body["outcome"], "failure")
            self.assertNotIn("permission denied", json.dumps(body))
            self.assertIn("Company OS repair context", output.getvalue())
            recovery.assert_called_once()

    def test_trauma_reader_rejects_symlinks_and_oversized_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "target.jsonl"
            target.write_text('{"status":"active"}\n', encoding="utf-8")
            link = root / "link.jsonl"
            link.symlink_to(target)
            self.assertEqual(trauma_guard.load_file_traumas(link), [])

            too_large = root / "large.jsonl"
            too_large.write_bytes(b"x" * (trauma_guard.MAX_TRAUMA_FILE_BYTES + 1))
            self.assertEqual(trauma_guard.load_file_traumas(too_large), [])


if __name__ == "__main__":
    unittest.main()
