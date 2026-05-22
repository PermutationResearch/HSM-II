#!/usr/bin/env python3
"""Tests for promotion ledger write and M5 export/score/dry-run."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
PROMOTE = MH / "company_os_promote_delta.py"
EXPORT = MH / "company_os_training_export.py"
PRM = MH / "company_os_prm_score.py"
DRY = MH / "company_os_training_dry_run.py"


class PromoteDeltaLedgerTests(unittest.TestCase):
    def test_writes_promotion_json(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            cand = Path(td) / "cand"
            cand.mkdir()
            filled = {
                "candidate_dir": str(cand),
                "schema": "hsm.company_os_harness_delta_filled.v1",
            }
            fp = cand / "delta.filled.json"
            fp.write_text(json.dumps(filled), encoding="utf-8")
            pol = cand / "policy.json"
            pol.write_text("{}", encoding="utf-8")
            (cand / "before.json").write_text(json.dumps({"finalize_rate": 0.5}), encoding="utf-8")
            (cand / "after.json").write_text(json.dumps({"finalize_rate": 0.8}), encoding="utf-8")

            proc = subprocess.run(
                [
                    sys.executable,
                    str(PROMOTE),
                    "--filled-delta",
                    str(fp),
                    "--policy-path",
                    str(pol),
                    "--before-metrics",
                    str(cand / "before.json"),
                    "--after-metrics",
                    str(cand / "after.json"),
                    "--approved-by",
                    "test-operator",
                    "--candidate-id",
                    "smoke-cand",
                ],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(proc.returncode, 0, proc.stderr)
            out_line = proc.stdout.strip().splitlines()[-1]
            promo = Path(out_line)
            self.assertTrue(promo.is_file())
            body = json.loads(promo.read_text(encoding="utf-8"))
            self.assertEqual(body.get("kind"), "company_os_harness_promotion")
            self.assertEqual(body.get("approved_by"), "test-operator")


class M5TrainingLaneTests(unittest.TestCase):
    def test_export_prm_dry_run(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            jl = root / "turns.jsonl"
            jl.write_text(
                "\n".join(
                    [
                        json.dumps({"turn_id": "a", "score": 0.2, "finalized": False, "response": "x"}),
                        json.dumps({"turn_id": "b", "score": 0.9, "finalized": True, "response": "y"}),
                    ]
                )
                + "\n",
                encoding="utf-8",
            )
            outd = root / "shards"
            r1 = subprocess.run(
                [sys.executable, str(EXPORT), str(jl), "--out-dir", str(outd), "--window-size", "2"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r1.returncode, 0, r1.stderr)
            shard = Path(r1.stdout.strip().splitlines()[-1])
            r2 = subprocess.run(
                [sys.executable, str(PRM), str(shard), "--in-place"],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r2.returncode, 0, r2.stderr)
            r3 = subprocess.run(
                [sys.executable, str(DRY), str(shard)],
                cwd=str(REPO),
                capture_output=True,
                text=True,
            )
            self.assertEqual(r3.returncode, 0, r3.stderr)
            rep = json.loads(r3.stdout)
            self.assertGreaterEqual(rep.get("window_rows", 0), 1)


if __name__ == "__main__":
    unittest.main()
