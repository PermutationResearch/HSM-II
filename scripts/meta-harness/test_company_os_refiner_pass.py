#!/usr/bin/env python3
"""Tests for Company OS agent-chat refiner artifact generation."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SCRIPT = REPO / "scripts" / "meta-harness" / "company_os_refiner_pass.py"


def _write_json(path: Path, value: object) -> None:
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")


class CompanyOsRefinerPassTests(unittest.TestCase):
    def test_normalizes_results_and_writes_delta_for_weak_turn(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            candidate = root / "candidate"
            results_dir = candidate / "results"
            results_dir.mkdir(parents=True)

            _write_json(
                candidate / "results.json",
                [
                    {
                        "label": "eng_repo_intel",
                        "persona": "cto",
                        "score": 0.2,
                        "finalized": False,
                        "error": True,
                        "tool_calls": 0,
                        "loop_iters": 4,
                        "latency_s": 12.4,
                        "phase_sequence": ["dispatch", "dispatch", "error"],
                    }
                ],
            )
            (results_dir / "eng_repo_intel.ndjson").write_text(
                "\n".join(
                    [
                        json.dumps({"type": "phase", "phase": "dispatch"}),
                        json.dumps({"type": "error", "message": "worker llm unavailable"}),
                        json.dumps({"type": "done", "reply": "partial", "finalized": False}),
                    ]
                )
                + "\n",
                encoding="utf-8",
            )

            out = candidate / "refiner"
            proc = subprocess.run(
                [sys.executable, str(SCRIPT), str(candidate), "--out-dir", str(out), "--W", "0", "--F", "1"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)

            turns_path = out / "company_os_turns.jsonl"
            self.assertTrue(turns_path.is_file())
            turns = [json.loads(line) for line in turns_path.read_text().splitlines()]
            self.assertEqual(turns[0]["turn_id"], "eng_repo_intel")
            self.assertEqual(turns[0]["tool_calls"], 0)
            self.assertEqual(turns[0]["score"], 0.2)
            self.assertTrue(turns[0]["error"])

            delta_path = out / "company_os_harness_delta_1.json"
            self.assertTrue(delta_path.is_file())
            delta = json.loads(delta_path.read_text())
            self.assertEqual(delta["schema"], "hsm.company_os_harness_delta.v1")
            self.assertEqual(delta["refiner_tick_turn"], 1)
            self.assertTrue(any(s.startswith("not_finalized") for s in delta["failure_signatures"]))
            self.assertTrue(any(s.startswith("tool_fault") for s in delta["failure_signatures"]))
            self.assertIn("prompt_policy_patch", delta)
            self.assertIn("skill_dispatch_patch", delta)
            self.assertIn("runtime_guard_patch", delta)
            self.assertIn("sub_agent_patch", delta)

    def test_strong_turn_writes_empty_signature_delta(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            candidate = Path(td) / "candidate"
            candidate.mkdir()
            _write_json(
                candidate / "results.json",
                [
                    {
                        "label": "stigmergic_recall",
                        "persona": "staff-engineer",
                        "score": 0.9,
                        "finalized": True,
                        "error": False,
                        "tool_calls": 3,
                        "loop_iters": 1,
                        "latency_s": 4.0,
                        "phase_sequence": ["dispatch", "done"],
                    }
                ],
            )
            out = candidate / "refiner"
            proc = subprocess.run(
                [sys.executable, str(SCRIPT), str(candidate), "--out-dir", str(out), "--W", "0", "--F", "1"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            delta = json.loads((out / "company_os_harness_delta_1.json").read_text())
            self.assertEqual(delta["failure_signatures"], [])
            self.assertEqual(delta["apply_policy"], "review_only")


if __name__ == "__main__":
    unittest.main()
