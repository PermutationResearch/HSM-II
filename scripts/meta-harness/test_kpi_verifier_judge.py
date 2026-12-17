"""LLM-as-judge scorer: fail-closed, pinned, cached, gated. Uses a fake judge."""
import asyncio
import json
import os
import unittest
from unittest import mock

import kpi_verifier as kv


def run(coro):
    return asyncio.run(coro)


def _lines(answer: str) -> list[dict]:
    return [{"type": "final_answer", "payload": {"message": answer}}]


class JudgeScorerTests(unittest.TestCase):
    def setUp(self):
        kv._JUDGE_CACHE.clear()
        kv.LAST_JUDGE_PROVENANCE = {}
        self.calls: list[dict] = []

        def fake_judge(*, model, system, user, provider=""):
            self.calls.append({"model": model, "user": user, "provider": provider})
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
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."}))
        self.assertEqual(score, 0.0)
        self.assertIn("judge_unavailable", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(self.calls, [], "no call without a pinned model")

    def test_free_backend_is_refused(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/some-model:free"}):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "anything"}))
        self.assertEqual(score, 0.0)
        self.assertIn("judge_model_refused", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(self.calls, [])

    def test_pinned_model_scores_and_caches(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/openai/gpt-4o-mini"}):
            first = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."}))
            second = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "Names the blocker and an owner."}))
        self.assertEqual(first, 0.9)
        self.assertEqual(second, 0.9)
        self.assertEqual(len(self.calls), 1, "identical (model, rubric, answer) is served from cache")
        self.assertTrue(kv.LAST_JUDGE_PROVENANCE["cache_hit"])
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["model"], "openrouter/openai/gpt-4o-mini")
        self.assertIn("RUBRIC:", self.calls[0]["user"])

    def test_below_min_score_zeroes_and_tags(self):
        kv.JUDGE_CALL = lambda **_: json.dumps({"score": 0.4, "reasons": ["missing owner"]})
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r", "judge_min_score": 0.7}))
        self.assertEqual(score, 0.0)
        self.assertIn("judge_below_min_score", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["judge_score"], 0.4)

    def test_malformed_and_failed_calls_score_zero(self):
        kv.JUDGE_CALL = lambda **_: "I think it is fine"
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            self.assertEqual(run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"})), 0.0)
        self.assertIn("judge_malformed", kv.LAST_JUDGE_PROVENANCE["tags"])

        def boom(**_):
            raise RuntimeError("backend down")

        kv.JUDGE_CALL = boom
        kv._JUDGE_CACHE.clear()
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}):
            self.assertEqual(run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"})), 0.0)
        self.assertIn("judge_call_failed", kv.LAST_JUDGE_PROVENANCE["tags"])

    def test_json_parser_rejects_out_of_range_and_accepts_fenced(self):
        self.assertIsNone(kv._parse_judge_json('{"score": 1.5}'))
        self.assertIsNone(kv._parse_judge_json('{"score": true}'))
        parsed = kv._parse_judge_json('```json\n{"score": 0.25, "reasons": ["x"]}\n```')
        self.assertEqual(parsed, {"score": 0.25, "reasons": ["x"]})

    def test_json_parser_rejects_non_finite_scores(self):
        # json.loads accepts NaN and Infinity; NaN slips past `< 0 or > 1`.
        for raw in ('{"score": NaN}', '{"score": Infinity}', '{"score": -Infinity}'):
            self.assertIsNone(kv._parse_judge_json(raw), raw)

    def _fake_api(self, active_model=None, desktop_model=None, desktop_provider="omp"):
        async def fake_get_json(client, url):
            if url.endswith("/models/active"):
                return {"active_model": active_model}
            if url.endswith("/agent-runs?limit=20"):
                return {"runs": [{"id": "run-1"}]}
            if "/execution-events" in url:
                rows = []
                if desktop_model:
                    rows.append({"event_type": "runtime_turn_completed", "provider": desktop_provider, "effective_model": desktop_model})
                return {"events": rows}
            raise AssertionError(url)
        return fake_get_json

    def test_governed_active_model_is_used_when_no_pin(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": ""}), mock.patch.object(kv, "_get_json", self._fake_api(active_model="openrouter/stealth/ox-alpha")):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}, client=object(), api_base="http://api", company_id="c1"))
        self.assertEqual(score, 0.9)
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["model_source"], "active_model")
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["model"], "openrouter/stealth/ox-alpha")
        self.assertEqual(self.calls[0]["provider"], "openrouter")

    def test_free_active_model_falls_back_to_desktop_turn_model(self):
        api = self._fake_api(active_model="openrouter/minimax/minimax-m3:free", desktop_model="claude-fable-5", desktop_provider="claude-code")
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": ""}), mock.patch.object(kv, "_get_json", api):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}, client=object(), api_base="http://api", company_id="c1"))
        self.assertEqual(score, 0.9)
        prov = kv.LAST_JUDGE_PROVENANCE
        self.assertEqual(prov["model_source"], "desktop_turn_receipt")
        self.assertEqual(prov["model"], "claude-fable-5")
        self.assertEqual(prov["provider"], "claude-code")
        self.assertIn("active_model_refused:openrouter/minimax/minimax-m3:free", prov["skipped_models"])
        self.assertEqual(self.calls[0]["provider"], "claude-code", "claude-code turns are judged through the claude CLI path")

    def test_operator_pin_wins_over_governed_model(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/qwen3:8b"}), mock.patch.object(kv, "_get_json", self._fake_api(active_model="openrouter/stealth/ox-alpha")):
            run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}, client=object(), api_base="http://api", company_id="c1"))
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["model_source"], "operator_pin")
        self.assertEqual(self.calls[0]["provider"], "ollama")

    def test_no_governed_model_anywhere_fails_closed(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": ""}), mock.patch.object(kv, "_get_json", self._fake_api(active_model=None, desktop_model=None)):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}, client=object(), api_base="http://api", company_id="c1"))
        self.assertEqual(score, 0.0)
        self.assertIn("judge_unavailable", kv.LAST_JUDGE_PROVENANCE["tags"])
        self.assertEqual(self.calls, [])

    def test_provider_dispatch_table(self):
        self.assertEqual(kv._provider_for("openrouter/x/y"), "openrouter")
        self.assertEqual(kv._provider_for("ollama/qwen3:8b"), "ollama")
        self.assertEqual(kv._provider_for("claude-fable-5"), "claude-code")
        self.assertEqual(kv._provider_for("anthropic/claude-fable-5"), "claude-code")
        self.assertEqual(kv._provider_for("openrouter/x", explicit="ollama"), "ollama")

    def test_provider_usage_is_recorded_and_cache_has_no_new_spend(self):
        response = mock.Mock()
        response.json.return_value = {
            "choices": [{"message": {"content": '{"score": 0.9, "reasons": []}'}}],
            "usage": {"prompt_tokens": 31, "completion_tokens": 7, "total_tokens": 38, "cost": 0.004},
        }
        kv.JUDGE_CALL = kv._judge_call
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/test", "OPENROUTER_API_KEY": "test"}), mock.patch.object(kv.httpx, "post", return_value=response):
            self.assertEqual(run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"})), 0.9)
            telemetry = kv.LAST_JUDGE_PROVENANCE["telemetry"]
            self.assertEqual(telemetry["usage"]["total_tokens"], 38)
            self.assertEqual(telemetry["cost_usd"], 0.004)
            self.assertGreaterEqual(telemetry["latency_s"], 0)
            run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"}))
        cached = kv.LAST_JUDGE_PROVENANCE
        self.assertEqual(cached["telemetry"]["cost_usd"], 0)
        self.assertEqual(cached["telemetry"]["call_count"], 0)
        self.assertEqual(cached["source_telemetry"]["cost_usd"], 0.004)

    def test_unknown_judge_cost_cannot_pass_a_cost_kpi(self):
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "ollama/test"}):
            score = run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r", "judge_max_cost_usd": 1}))
        self.assertEqual(score, 0)
        self.assertIsNone(kv.LAST_JUDGE_PROVENANCE["telemetry"]["cost_usd"])
        self.assertIn("judge_cost_unknown", kv.LAST_JUDGE_PROVENANCE["tags"])

    def test_malformed_reply_still_records_paid_call(self):
        response = mock.Mock()
        response.json.return_value = {
            "choices": [{"message": {"content": "not a grade"}}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 3, "cost": 0.002},
        }
        kv.JUDGE_CALL = kv._judge_call
        with mock.patch.dict(os.environ, {"HSM_EVAL_JUDGE_MODEL": "openrouter/test", "OPENROUTER_API_KEY": "test"}), mock.patch.object(kv.httpx, "post", return_value=response):
            self.assertEqual(run(kv.score_judge(self._answer_lines(), {"judge_rubric": "r"})), 0)
        self.assertEqual(kv.LAST_JUDGE_PROVENANCE["telemetry"]["cost_usd"], 0.002)


if __name__ == "__main__":
    unittest.main()
