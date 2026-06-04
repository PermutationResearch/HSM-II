"""Unit tests for meta-harness Ax /run-ax NDJSON mapping and scoring."""
import unittest

from evaluate_turn import _ax_completion_to_lines, score_turn


class TestEvaluateTurnAx(unittest.TestCase):
    def test_ax_completion_approve_maps_to_done(self):
        event = {
            "event_type": "ax_turn_complete",
            "success": True,
            "message": "ship=approve confidence=0.91",
            "interaction": {
                "answer": "Delivery checks passed.",
                "confidence": 0.91,
                "ship": "approve",
            },
        }
        lines = _ax_completion_to_lines(event)
        done = [ln for ln in lines if ln.get("type") == "done"][0]
        self.assertTrue(done.get("finalized"))
        self.assertEqual(done.get("execution_mode"), "ax_harness")

    def test_score_turn_ax_finalize_and_tool_evidence(self):
        lines = [
            {"type": "runtime", "payload": {"event_type": "ax_turn_start", "success": True, "message": "start"}},
            {
                "type": "runtime",
                "payload": {
                    "event_type": "ax_turn_complete",
                    "success": True,
                    "interaction": {"answer": "ok", "ship": "approve", "confidence": 0.8},
                },
            },
            {
                "type": "done",
                "ok": True,
                "finalized": True,
                "reply": "ok",
                "execution_mode": "ax_harness",
                "worker_evidence": True,
                "execution_verified": True,
            },
        ]
        m = score_turn(lines, 12.0)
        self.assertTrue(m["finalized"])
        self.assertGreaterEqual(m["tool_calls"], 1)
        self.assertGreater(m["score"], 0.5)


if __name__ == "__main__":
    unittest.main()
