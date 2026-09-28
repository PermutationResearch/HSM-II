import importlib.util
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
spec = importlib.util.spec_from_file_location("compaction_answer_judge", Path(__file__).with_name("compaction_answer_judge.py"))
judge = importlib.util.module_from_spec(spec)
spec.loader.exec_module(judge)


class JudgeTests(unittest.TestCase):
    def test_preference_reference_is_a_rubric(self):
        text = judge.prompt("single-session-preference", "What should I use?", "Prefer Premiere Pro", "Use Premiere Pro", False)
        self.assertIn("not required wording", text)
        self.assertIn("relevant personal information", text)

    def test_retry_on_missing_choices_then_accept_yes(self):
        missing = io.BytesIO(json.dumps({"error": {"message": "temporary"}}).encode())
        valid = io.BytesIO(json.dumps({"model": "judge-model", "choices": [{"message": {"content": "YES"}}]}).encode())
        with patch.object(judge.request, "urlopen", side_effect=[missing, valid]) as send, patch.object(judge.time, "sleep"):
            result = judge.judge_once("https://example.test/v1", "secret", "model", "prompt", 5)
        self.assertEqual(result, (True, "judge-model"))
        self.assertEqual(send.call_count, 2)


if __name__ == "__main__":
    unittest.main()
