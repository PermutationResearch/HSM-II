#!/usr/bin/env python3
"""Tests for company_os_llm_refiner and harness_delta_filled validation."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
sys.path.insert(0, str(MH))

from harness_delta_filled import validate_filled_delta  # noqa: E402

REFINER_SCRIPT = MH / "company_os_llm_refiner.py"


class HarnessDeltaFilledValidationTests(unittest.TestCase):
    def test_rejects_bad_target(self) -> None:
        obj = {
            "schema": "hsm.company_os_harness_delta_filled.v1",
            "apply_policy": "review_only",
            "prompt_policy_patch": {"op": "suggest", "target": "/etc/passwd", "summary": "x", "text": "y"},
            "skill_dispatch_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/agent-chat-detectors.ts",
                "summary": "s",
                "text": "t",
            },
            "runtime_guard_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
                "summary": "s",
                "text": "t",
            },
            "memory_policy_patch": {
                "op": "suggest",
                "target": "GET /api/company/tasks/:task_id/llm-context",
                "summary": "s",
                "text": "t",
            },
            "sub_agent_patch": {
                "op": "suggest",
                "target": "postgres:company_agents",
                "summary": "s",
                "text": "t",
            },
            "risk_notes": [],
            "verification_plan": ["step"],
        }
        errs = validate_filled_delta(obj)
        self.assertTrue(any("not allowlisted" in e for e in errs))

    def test_accepts_valid_minimal(self) -> None:
        obj = {
            "schema": "hsm.company_os_harness_delta_filled.v1",
            "apply_policy": "review_only",
            "prompt_policy_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
                "surface": "prompt_policy",
                "summary": "s",
                "text": "t",
            },
            "skill_dispatch_patch": {
                "op": "defer",
                "target": None,
                "summary": "s",
                "text": None,
            },
            "runtime_guard_patch": {
                "op": "defer",
                "target": None,
                "summary": "s",
                "text": None,
            },
            "memory_policy_patch": {
                "op": "defer",
                "target": None,
                "summary": "s",
                "text": None,
            },
            "sub_agent_patch": {
                "op": "defer",
                "target": None,
                "summary": "s",
                "text": None,
            },
            "proposed_change": {
                "op": "suggest",
                "surface": "prompt_policy",
                "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
            },
            "risk_notes": ["r"],
            "verification_plan": ["bash scripts/company-os-agent-chat-meta-harness-smoke.sh"],
        }
        self.assertEqual(validate_filled_delta(obj), [])


class CompanyOsLlmRefinerCliTests(unittest.TestCase):
    def test_mock_produces_valid_filled(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            delta = {
                "schema": "hsm.company_os_harness_delta.v1",
                "apply_policy": "review_only",
                "candidate_dir": str(root),
                "source_file": str(root / "t.jsonl"),
                "refiner_tick_turn": 1,
                "warmup_w": 0,
                "period_f": 1,
                "failure_signatures": ["not_finalized:rows=1"],
                "weak_turns": [],
                "prompt_policy_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
                    "summary": "Review prompts.",
                    "text": None,
                },
                "skill_dispatch_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/agent-chat-detectors.ts",
                    "summary": "Review detectors.",
                    "text": None,
                },
                "runtime_guard_patch": {
                    "op": "suggest",
                    "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
                    "summary": "Review timeouts.",
                    "text": None,
                },
                "memory_policy_patch": {
                    "op": "suggest",
                    "target": "GET /api/company/tasks/:task_id/llm-context",
                    "summary": "Review memory.",
                    "text": None,
                },
                "sub_agent_patch": {
                    "op": "suggest",
                    "target": "postgres:company_agents",
                    "summary": "Review agents.",
                    "text": None,
                },
                "notes": "n",
            }
            delta_path = root / "company_os_harness_delta_1.json"
            delta_path.write_text(json.dumps(delta) + "\n", encoding="utf-8")

            proc = subprocess.run(
                [sys.executable, str(REFINER_SCRIPT), str(delta_path), "--mock-llm"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            out_line = proc.stdout.strip().splitlines()[-1]
            filled_path = Path(out_line)
            self.assertTrue(filled_path.is_file())
            filled = json.loads(filled_path.read_text(encoding="utf-8"))
            self.assertEqual(validate_filled_delta(filled), [])


if __name__ == "__main__":
    unittest.main()
