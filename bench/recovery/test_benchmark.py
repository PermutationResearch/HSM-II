"""Exercise the CLI against native code. No model, network or Zword needed."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CLI = Path(__file__).with_name("benchmark.py")


class RecoveryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name) / "run"
        subprocess.run([sys.executable, CLI, "build", cls.root, "--seed", "371"], check=True)

    def setUp(self):
        self.response = json.loads((self.root / "control-exact.json").read_text())
        self.first = self.response["answers"]["probe-01"]

    def score(self, success=True):
        path = self.root / "answer.json"
        path.write_text(json.dumps(self.response))
        proc = subprocess.run([sys.executable, CLI, "score", self.root, path, "--label", "sample"],
                              capture_output=True, text=True)
        if success:
            self.assertEqual(proc.returncode, 0, proc.stderr)
            return json.loads(proc.stdout)
        self.assertNotEqual(proc.returncode, 0)
        return proc.stderr

    def test_compiled_functions_agree_with_independent_rules(self):
        self.assertEqual(self.score()["totals"], dict(predicted=3, recovered=3, cited=3))

    def test_partial_control_predicts_but_does_not_recover(self):
        self.response = json.loads((self.root / "control-partial.json").read_text())
        self.assertEqual(self.score()["totals"], dict(predicted=3, recovered=0, cited=3))

    def test_wrong_bytes_invalidate_only_the_citation(self):
        self.first["hex"] = "00"
        self.assertEqual(self.score()["totals"], dict(predicted=3, recovered=3, cited=2))

    def test_last_input_is_graded(self):
        self.first["rule"] = f"({self.first['rule']}) if x < 255 else 999"
        self.assertEqual(self.score()["results"]["probe-01"]["matches"], 255)

    def test_forbidden_syntax_even_in_unused_branch(self):
        self.first["rule"] = f"({self.first['rule']}) if x < 256 else abs(x)"
        self.assertEqual(self.score()["totals"]["recovered"], 2)

    def test_missing_answer_stays_in_denominator(self):
        del self.response["answers"]["probe-01"]
        result = self.score()
        self.assertEqual(len(result["results"]), 3)
        self.assertEqual(result["totals"]["recovered"], 2)

    def test_reject_wrong_packet(self):
        self.response["packet"] = "other"
        self.assertIn("does not match", self.score(success=False))

    def test_late_arithmetic_error_cannot_pass(self):
        self.first["rule"] = "1 // (255 - x)"
        self.assertEqual(self.score()["results"]["probe-01"]["matches"], 0)


if __name__ == "__main__":
    unittest.main()
