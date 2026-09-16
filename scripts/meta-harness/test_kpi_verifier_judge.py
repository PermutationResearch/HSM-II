"""LLM-as-judge scorer: fail-closed, pinned, cached, gated. Uses a fake judge."""
import json
import os
import unittest
from unittest import mock

import kpi_verifier as kv


def _lines(answer: str) -> list[dict]:
    return [{"type": "final_answer", "payload": {"message": answer}}]


class JudgeScorerTests(unittest.TestCase):
    def setUp(self):
        kv._JUDGE_CACHE.clear()
        kv.LAST_JUDGE_PROVENANCE = {}
        self.calls: list[dict] = []

        def fake_judge(*, model, system, user):
            self.calls.append({"model": model, "user": user})
            return json.dumps({"score": 0.9, "reasons": ["matches rubric"]})

        self._orig = kv.JUDGE_CALL
        kv.JUDGE_CALL = fake_judge

    def tearDown(self):
        kv.JUDGE_CALL = self._orig

    def _answer_lines(self):
        lines = _lines("The release blocker is the failing migration; owner is QA lead.")
        self.assertTrue(kv._extract_final_answer(lines).strip(), "fixture must yield a final answer")
        return lines

    def test_no_model_configured_fails_closed(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": ""}):
            score = kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."})
        self.assertEqual(score, 0.0)
        self.assertIn("judge_unavailable", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(self.calls, [], "no call without a pinned model")

    def test_free_backend_is_refused(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/some-model:free"}):
            score = kv.score_judge(self._answer_lines(), {"judge_rubric": "anything"})
        self.assertEqual(score, 0.0)
        self.assertIn("judge_model_refused", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(self.calls, [])

    def test_pinned_model_scores_and_caches(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/openai/gpt-4o-mini"}):
            first = kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."})
            second = kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."})
        self.assertEqual(first, 0.9)
        self.assertEqual(second, 0.9)
        self.assertEqual(len(self.calls), 1, "identical (model, rubric, answer) is served from cache")
        self.assertTrue(kv.LAST_JUDGE_PROVENANCE["cache_hit"])
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["model"], "openrouter/openai/gpt-4o-mini")
        self.assertIn("RUBRIC:", self.calls[0]["user"])

    def test_below_min_score_zeroes_and_tags(self):
        kv.JUDGE_CALL = lambda **_: json.dumps({"score": 0.4, "reasons": ["missing owner"]})
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            score = kv.score_judge(self._answer_lines(), {"judge_rubric": "r", "judge_min_score": 0.7})
        self.assertEqual(score, 0.0)
        self.assertIn("judge_below_min_score", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["judge_score"], 0.4)

    def test_malformed_and_failed_calls_score_zero(self):
        kv.JUDGE_CALL = lambda **_: "I think it is fine"
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            self.assertEqual(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}), 0.0)
        self.assertIn("judge_malformed", kv.LAST_JUDGE_PROVENANCE["tags"])

        def boom(**_):
            raise RuntimeError("backend down")

        kv.JUDGE_CALL = boom
        kv._JUDGE_CACHE.clear()
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            self.assertEqual(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}), 0.0)
        self.assertIn("judge_call_failed", kv.LAST_JUDGE_PROVENANCE["tags"])

    def test_json_parser_rejects_out_of_range_and_accepts_fenced(self):
        self.assertIsNone(kv._parse_judge_json('{"score": 1.5}'))
        self.assertIsNone(kv._parse_judge_json('{"score": true}'))
        parsed = kv._parse_judge_json('```json\n{"score": 0.25, "reasons": ["x"]}\n```')
        self.assertEqual(parsed, {"score": 0.25, "reasons": ["x"]})


if __name__ == "__main__":
    unittest.main()
