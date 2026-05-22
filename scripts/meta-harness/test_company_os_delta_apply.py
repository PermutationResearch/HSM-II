#!/usr/bin/env python3
"""Tests for company_os_delta_apply."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
LLM_REFINER = MH / "company_os_llm_refiner.py"
DELTA_APPLY = MH / "company_os_delta_apply.py"


class CompanyOsDeltaApplyTests(unittest.TestCase):
    def test_dry_run_on_mock_filled(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            delta = {
                "schema": "hsm.company_os_harness_delta.v1",
                "apply_policy": "review_only",
                "candidate_dir": str(root),
                "source_file": str(root / "t.jsonl"),
                "refiner_tick_turn": 2,
                "warmup_w": 0,
                "period_f": 1,
                "failure_signatures": [],
                "weak_turns": [],
                "prompt_policy_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
                    "summary": "s",
                    "text": None,
                },
                "skill_dispatch_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/agent-chat-detectors.ts",
                    "summary": "s",
                    "text": None,
                },
                "runtime_guard_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
                    "summary": "s",
                    "text": None,
                },
                "memory_policy_patch": {
                    "op": "suggest",
                    "target": "GET /api/company/tasks/:task_id/llm-context",
                    "summary": "s",
                    "text": None,
                },
                "sub_agent_patch": {
                    "op": "suggest",
                    "target": "postgres:company_agents",
                    "summary": "s",
                    "text": None,
                },
            }
            delta_path = root / "company_os_harness_delta_2.json"
            delta_path.write_text(json.dumps(delta) + "\n", encoding="utf-8")

            r1 = subprocess.run(
                [sys.executable, str(LLM_REFINER), str(delta_path), "--mock-llm"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r1.returncode, 0, r1.stderr)
            filled = Path(r1.stdout.strip().splitlines()[-1])

            r2 = subprocess.run(
                [sys.executable, str(DELTA_APPLY), str(filled), "--dry-run"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r2.returncode, 0, r2.stderr)
            policy = json.loads(r2.stdout)
            self.assertEqual(policy.get("schema"), "hsm.company_os_harness_policy.v1")
            self.assertIn("prompt_addendum", policy)
            self.assertIsInstance(policy["prompt_addendum"], str)


if __name__ == "__main__":
    unittest.main()
