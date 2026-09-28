"""Behavior checks for the opt-in repeated context evaluation."""

import importlib.util
import unittest
from pathlib import Path
from unittest import mock

MODULE_PATH = Path(__file__).with_name("context_map_repeated_eval.py")
SPEC = importlib.util.spec_from_file_location("context_map_repeated_eval", MODULE_PATH)
assert SPEC and SPEC.loader
EVAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(EVAL)


class RepeatedContextEvalTests(unittest.TestCase):
    def test_scores_answer_after_real_source_read_step(self):
        case = {
            "id": "budget", "question": "What is the limit?",
            "sources": {"doc": "The limit is 8000."},
            "expected": ["8000"], "forbidden": ["12000"],
            "current_map": "stale 12000", "new_map": "read doc",
        }
        responses = [
            {"choices": [{"message": {"role": "assistant", "content": None, "tool_calls": [{
                "id": "call-1", "type": "function",
                "function": {"name": "read_source", "arguments": '{"source_id":"doc"}'},
            }]}}], "usage": {"prompt_tokens": 10, "completion_tokens": 2}},
            {"choices": [{"message": {"role": "assistant", "content": "The limit is 8000."}}],
             "usage": {"prompt_tokens": 20, "completion_tokens": 5}},
        ]
        with mock.patch.object(EVAL, "complete", side_effect=responses) as provider:
            result = EVAL.run_case(case, "current", ("base", "model", "secret"))
        self.assertTrue(result["success"])
        self.assertEqual(result["steps"], 3)
        self.assertEqual(result["source_reads"], 1)
        self.assertEqual(result["usage"]["prompt_tokens"], 30)
        self.assertEqual(provider.call_args_list[1].args[3][-1]["content"], "The limit is 8000.")

    def test_stale_claim_fails_even_when_expected_answer_present(self):
        case = {
            "id": "budget", "question": "What is the limit?",
            "sources": {"doc": "The limit is 8000."},
            "expected": ["8000"], "forbidden": ["12000"],
            "current_map": "", "new_map": "",
        }
        response = {"choices": [{"message": {"role": "assistant", "content": "8000 or 12000"}}]}
        with mock.patch.object(EVAL, "complete", return_value=response):
            result = EVAL.run_case(case, "none", ("base", "model", "secret"))
        self.assertFalse(result["success"])
        self.assertEqual(result["stale_claims"], ["12000"])

    def test_map_build_cost_is_amortized_over_successes(self):
        rows = [
            {"mode": "new", "success": True, "steps": 1, "source_reads": 0,
             "stale_claims": [], "usage": {"prompt_tokens": 100, "completion_tokens": 100,
                                         "cached_tokens": 0}},
            {"mode": "new", "success": True, "steps": 1, "source_reads": 0,
             "stale_claims": [], "usage": {"prompt_tokens": 100, "completion_tokens": 100,
                                         "cached_tokens": 0}},
        ]
        summary = EVAL.summarize(rows, 1.0, 1.0,
                                 {"none": 0.0, "current": 0.0, "new": 0.01})
        self.assertEqual(summary["new"]["estimated_total_cost_usd"], 0.0104)
        self.assertEqual(summary["new"]["estimated_cost_per_success_usd"], 0.0052)


if __name__ == "__main__":
    unittest.main()
