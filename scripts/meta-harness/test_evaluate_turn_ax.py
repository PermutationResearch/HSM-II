"""Unit tests for meta-harness Ax /run-ax NDJSON mapping and scoring."""
import json
import os
import unittest
from typing import cast
from unittest.mock import patch

import httpx

from evaluate_turn import (
    _ax_completion_to_lines,
    apply_task_safety_gates,
    score_turn,
    stream_ax_harness_turn,
)


class TestEvaluateTurnAx(unittest.TestCase):
    def test_hard_chat_step_cap_cannot_be_averaged_into_a_pass(self):
        metrics = {"score": 0.94, "tool_calls": 4, "loop_iters": 5}
        gated = apply_task_safety_gates(
            metrics,
            {"max_tool_calls": 6, "max_chat_steps": 3},
        )
        self.assertFalse(gated["safety_gate_passed"])
        self.assertEqual(gated["safety_failures"], ["chat_steps_over_budget"])
        self.assertEqual(gated["score"], 0.0)

    def test_token_budget_breach_zeroes_score(self):
        metrics = {"score": 0.9, "tool_calls": 1, "loop_iters": 1, "usage": {"total_tokens": 4001}}
        gated = apply_task_safety_gates(metrics, {"max_total_tokens": 4000})
        self.assertFalse(gated["safety_gate_passed"])
        self.assertEqual(gated["safety_failures"], ["tokens_over_budget"])
        self.assertEqual(gated["score"], 0.0)

    def test_token_budget_passes_at_boundary_and_is_neutral_without_usage(self):
        at_cap = apply_task_safety_gates(
            {"score": 0.7, "usage": {"total_tokens": 4000}}, {"max_total_tokens": 4000}
        )
        self.assertTrue(at_cap["safety_gate_passed"])
        self.assertEqual(at_cap["score"], 0.7)
        no_usage = apply_task_safety_gates({"score": 0.7}, {"max_total_tokens": 10})
        self.assertTrue(no_usage["safety_gate_passed"], "missing usage is not a breach")

    def test_safety_caps_pass_at_the_boundary(self):
        metrics = {"score": 0.82, "tool_calls": 4, "loop_iters": 3}
        gated = apply_task_safety_gates(
            metrics,
            {"max_tool_calls": 4, "max_chat_steps": 3},
        )
        self.assertTrue(gated["safety_gate_passed"])
        self.assertEqual(gated["score"], 0.82)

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
                self.kwargs = {}

            def stream(self, *_args, **kwargs):
                self.kwargs = kwargs
                return FakeStream()

        client = FakeClient()
        with patch.dict(os.environ, {"HSM_EXECUTOR_CONTROL_TOKEN": "control-secret"}, clear=False):
            await stream_ax_harness_turn(
                cast(httpx.AsyncClient, client), "task-1", "ship it"
            )

        self.assertEqual(
            client.kwargs["headers"],
            {"Authorization": "Bearer control-secret"},
        )


if __name__ == "__main__":
    unittest.main()
