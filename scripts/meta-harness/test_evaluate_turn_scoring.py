"""Meta-harness eval scoring: safety gates and the execute-backend switch."""
import os
import unittest
from unittest.mock import patch

from evaluate_turn import _meta_harness_execute_backend, apply_task_safety_gates


class TestEvaluateTurnScoring(unittest.TestCase):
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

    def test_removed_ax_backend_fails_instead_of_running_another(self):
        for env in ({"HSM_META_HARNESS_EXECUTE": "ax"}, {"HSM_META_HARNESS_AX": "1"}):
            with patch.dict(os.environ, env, clear=False), self.assertRaises(SystemExit) as raised:
                _meta_harness_execute_backend()
            self.assertIn("removed", str(raised.exception))

    def test_supported_backends_still_select(self):
        with patch.dict(os.environ, {"HSM_META_HARNESS_EXECUTE": "smol_code", "HSM_META_HARNESS_AX": ""}):
            self.assertEqual(_meta_harness_execute_backend(), "smol_code")
        with patch.dict(os.environ, {"HSM_META_HARNESS_EXECUTE": "", "HSM_META_HARNESS_AX": ""}):
            self.assertEqual(_meta_harness_execute_backend(), "agent_chat")


if __name__ == "__main__":
    unittest.main()
