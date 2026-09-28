"""Local contract checks for the opt-in compaction answer pass."""

from importlib.util import module_from_spec, spec_from_file_location
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch


SPEC = spec_from_file_location("compaction_answer_eval", Path(__file__).with_name("compaction_answer_eval.py"))
assert SPEC and SPEC.loader
EVAL = module_from_spec(SPEC)
SPEC.loader.exec_module(EVAL)


class AnswerEvalTests(unittest.TestCase):
    def test_native_openrouter_model_is_not_stripped(self):
        provider = EVAL.provider_config({"OPENROUTER_API_KEY": "secret", "HSM_AGENT_CHAT_MODEL": "openrouter/free"}, None)
        self.assertEqual(provider[2], "openrouter/free")
        wrapped = EVAL.provider_config({"OPENROUTER_API_KEY": "secret", "HSM_AGENT_CHAT_MODEL": "openrouter/openai/gpt-4o"}, None)
        self.assertEqual(wrapped[2], "openai/gpt-4o")

    def test_configured_default_model_and_base_are_used(self):
        provider = EVAL.provider_config({
            "OPENROUTER_API_KEY": "secret",
            "OPENROUTER_API_BASE": "https://configured.example/v1",
            "DEFAULT_LLM_MODEL": "openrouter/free",
        }, None)
        self.assertEqual(provider[:3], ("openrouter", "https://configured.example/v1", "openrouter/free"))

    def test_read_cases_requires_matched_strategy_arms(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "cases.jsonl"
            base = {"gate": "lcm", "window": 2, "question_id": "q1", "question": "What?", "reference": "42", "context": "history"}
            path.write_text(json.dumps({**base, "arm": "summarize_sinks"}) + "\n")
            with self.assertRaisesRegex(ValueError, "missing matched arms"):
                EVAL.read_cases(path, "lcm", 2, {"summarize_sinks", "evict_sinks"}, None)
            path.write_text("\n".join(json.dumps({**base, "arm": arm}) for arm in ("summarize_sinks", "evict_sinks")) + "\n")
            cases = EVAL.read_cases(path, "lcm", 2, {"summarize_sinks", "evict_sinks"}, None)
            self.assertEqual(len(cases), 2)

    def test_answer_scores_keep_strict_and_containment_separate(self):
        scores = EVAL.answer_scores("The answer is Samsung Galaxy S22", "Samsung Galaxy S22")
        self.assertFalse(scores["exact_match"])
        self.assertTrue(scores["answer_contained"])
        self.assertLess(scores["token_f1"], 1.0)

    def test_ask_sends_exported_context_and_collects_usage(self):
        case = {"context": "assistant: The receipt is rcpt-42", "question": "Which receipt?"}
        response = io.BytesIO(json.dumps({"model": "resolved-model", "choices": [{"message": {"content": "rcpt-42"}}], "usage": {"prompt_tokens": 11, "completion_tokens": 3}}).encode())
        with patch.object(EVAL.request, "urlopen", return_value=response) as send:
            answer, usage, elapsed, resolved_model = EVAL.ask(case, ("openrouter", "https://example.test/v1", "model", "secret"), 5)
        sent = send.call_args.args[0]
        body = json.loads(sent.data)
        self.assertIn("rcpt-42", body["messages"][1]["content"])
        self.assertIn("Which receipt?", body["messages"][1]["content"])
        self.assertEqual(sent.get_header("Authorization"), "Bearer secret")
        self.assertEqual(answer, "rcpt-42")
        self.assertEqual(usage["prompt_tokens"], 11)
        self.assertEqual(resolved_model, "resolved-model")
        self.assertGreaterEqual(elapsed, 0)

    def test_ask_retries_transient_success_without_choices(self):
        missing = io.BytesIO(json.dumps({"error": {"message": "temporary upstream failure"}}).encode())
        valid = io.BytesIO(json.dumps({"model": "resolved-model", "choices": [{"message": {"content": "42"}}]}).encode())
        with patch.object(EVAL.request, "urlopen", side_effect=[missing, valid]) as send, patch.object(EVAL.time, "sleep"):
            answer, _, _, model = EVAL.ask({"context": "answer 42", "question": "What?"}, ("openrouter", "https://example.test/v1", "model", "secret"), 5)
        self.assertEqual((answer, model), ("42", "resolved-model"))
        self.assertEqual(send.call_count, 2)

    def test_preference_question_requests_personalized_response(self):
        response = io.BytesIO(json.dumps({"choices": [{"message": {"content": "Use Premiere Pro settings."}}]}).encode())
        with patch.object(EVAL.request, "urlopen", return_value=response) as send:
            EVAL.ask({"context": "I use Premiere Pro", "question": "What tutorial?", "question_type": "single-session-preference"}, ("openrouter", "https://example.test/v1", "model", "secret"), 5)
        body = json.loads(send.call_args.args[0].data)
        self.assertIn("Tailor", body["messages"][0]["content"])
        self.assertNotIn("short answer", body["messages"][0]["content"])

    def test_summary_reports_paired_answer_quality_delta(self):
        base = {"lane": "longmemeval", "question_id": "q1", "question_type": "temporal", "latency_s": 0.1, "tokens_final": 10, "usage": {"prompt_tokens": 9, "completion_tokens": 1}, "answer_contained": False}
        rows = [
            {**base, "arm": "summarize_sinks", "exact_match": False, "token_f1": 0.0},
            {**base, "arm": "evict_sinks", "exact_match": True, "token_f1": 1.0},
        ]
        report = EVAL.summarize(rows, ("ollama", "http://localhost/v1", "local", ""), "lcm", 2)
        self.assertEqual(report["paired_evict_minus_summary"]["questions"], 1)
        self.assertEqual(report["paired_evict_minus_summary"]["mean_exact"], 1)
        self.assertEqual(report["by_lane"]["longmemeval"]["evict_sinks"]["exact_match"], 1)


if __name__ == "__main__":
    unittest.main()
