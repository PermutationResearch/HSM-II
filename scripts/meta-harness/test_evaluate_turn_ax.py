"""Unit tests for meta-harness Ax /run-ax NDJSON mapping and scoring."""
import json
import os
import unittest
from unittest.mock import patch

from evaluate_turn import _ax_completion_to_lines, score_turn, stream_ax_harness_turn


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


class TestEvaluateTurnAxAuth(unittest.IsolatedAsyncioTestCase):
    async def test_ax_harness_attaches_executor_control_bearer(self):
        class FakeResponse:
            def raise_for_status(self):
                return None

            async def aiter_lines(self):
                yield json.dumps({"event_type": "ax_turn_complete", "success": True})

        class FakeStream:
            async def __aenter__(self):
                return FakeResponse()

            async def __aexit__(self, *_args):
                return False

        class FakeClient:
            def __init__(self):
                self.kwargs = None

            def stream(self, *_args, **kwargs):
                self.kwargs = kwargs
                return FakeStream()

        client = FakeClient()
        with patch.dict(os.environ, {"HSM_EXECUTOR_CONTROL_TOKEN": "control-secret"}, clear=False):
            await stream_ax_harness_turn(client, "task-1", "ship it")

        self.assertEqual(
            client.kwargs["headers"],
            {"Authorization": "Bearer control-secret"},
        )


if __name__ == "__main__":
    unittest.main()
