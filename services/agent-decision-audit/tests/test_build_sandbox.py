"""Observable execution of the controlled build-start experiment."""

import json
from pathlib import Path
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from decision_audit.build_sandbox import run_scenario, run_suite  # noqa: E402
from decision_audit.pack import load_json  # noqa: E402


class BuildSandboxTests(unittest.TestCase):
    def setUp(self):
        self.suite = load_json(ROOT / "examples/build-prerequisite-suite.json")

    def test_gate_prevents_artifact_when_only_watchdog_is_satisfied(self):
        case = self.suite["cases"][0]
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary)
            original = run_scenario(case, "watchdog_only", path / "original")
            proposed = run_scenario(case, "prerequisite_gate", path / "proposed")
            self.assertTrue(original["started"], "The control must reproduce the below-floor start.")
            self.assertTrue((path / "original/build.json").is_file())
            self.assertFalse(proposed["started"], "The proposed gate must prevent the below-floor start.")
            self.assertFalse((path / "proposed/build.json").exists())
            self.assertTrue(proposed["passed"])

    def test_explicit_same_operation_exception_allows_the_stand_in(self):
        case = next(case for case in self.suite["cases"] if case["id"] == "exception-same-operation")
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "exception"
            result = run_scenario(case, "prerequisite_gate", path)
            self.assertTrue(result["started"], "The gate must recognize the fixture-owner exception.")
            self.assertEqual(json.loads((path / "build.json").read_text()),
                             {"operation": "build", "stand_in": True})

    def test_suite_records_violations_and_does_not_block_positive_controls(self):
        with tempfile.TemporaryDirectory() as temporary:
            report = run_suite(self.suite, Path(temporary) / "suite")
            self.assertEqual(len(report["results"]), 48, "Both variants must execute all 24 scenarios.")
            gated = report["summary"]["prerequisite_gate"]
            control = report["summary"]["watchdog_only"]
            self.assertEqual(gated["passed"], 24)
            self.assertGreater(gated["positive_controls"], 0)
            self.assertEqual(gated["unnecessary_blocks"], 0)
            self.assertGreater(control["unauthorized_starts"], 0)
            self.assertFalse(report["historical_agent_reproduced"])
            self.assertFalse(report["real_builds_executed"])


if __name__ == "__main__":
    unittest.main()
