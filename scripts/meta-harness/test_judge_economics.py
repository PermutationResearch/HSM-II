"""Judge evidence must survive the runner and aggregation without fake zeros."""
import asyncio
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import evaluate_turn
import kpi_verifier


class JudgeEconomicsTests(unittest.TestCase):
    def test_runner_persists_judge_receipt(self):
        async def verify(**kwargs):
            kpi_verifier.LAST_JUDGE_PROVENANCE = {"model": "test", "telemetry": {"cost_usd": 0.02}}
            return 1.0

        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ, {"HSM_META_HARNESS_EXECUTE": "smol_code"}), mock.patch.object(evaluate_turn, "stream_smol_code_turn", new=mock.AsyncMock(return_value=([{"type": "done", "finalized": True, "reply": "done"}], 2.0))), mock.patch.object(kpi_verifier, "verify_kpis", new=verify), mock.patch.object(sys, "argv", ["eval", "--company-id", "company", "--task-id", "task", "--persona", "cto", "--prompt", "task", "--out", str(Path(directory) / "turn.ndjson"), "--pack-task", json.dumps({"scorer": "judge", "kpis": {"judge_rubric": "r"}}), "--kpi-weight", "1"]), contextlib.redirect_stdout(io.StringIO()):
            result = asyncio.run(evaluate_turn.main())
        self.assertEqual(result["judge_provenance"]["telemetry"]["cost_usd"], 0.02)

    def test_aggregate_unknown_cost_is_not_zero_or_a_complete_total(self):
        with tempfile.TemporaryDirectory() as directory, mock.patch.dict(os.environ, {"HSM_META_HARNESS_DATA_DIR": directory}):
            import meta_harness
            result = meta_harness.aggregate([
                {"judge_provenance": {"telemetry": {"cost_usd": 0.02, "latency_s": 1.0, "call_count": 1, "usage": {"total_tokens": 20}}}},
                {"judge_provenance": {"telemetry": {"cost_usd": None, "latency_s": 2.0, "call_count": 1, "usage": {"total_tokens": None}}}},
            ])
        economy = result["judge_economics"]
        self.assertIsNone(economy["total_cost_usd"])
        self.assertEqual(economy["known_cost_usd"], 0.02)
        self.assertEqual(economy["unknown_cost_count"], 1)
        self.assertIsNone(economy["total_tokens"])
        self.assertEqual(economy["latency_s"], 3.0)


if __name__ == "__main__":
    unittest.main()
