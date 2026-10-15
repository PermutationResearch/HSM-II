#!/usr/bin/env python3
"""Black-box checks for bounded Rust feedback without compiling the root crate."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


RUNNER = Path(os.environ.get("RUST_FEEDBACK_TEST_RUNNER", Path(__file__).with_name("rust-test-feedback.py")))


class FeedbackTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        self.harness = self.directory / "harness"
        self.harness.write_text(
            f"#!{sys.executable}\n"
            "import os, sys, time\n"
            "if '--list' in sys.argv:\n"
            "    if 'missing' not in sys.argv: print('example::works: test')\n"
            "else:\n"
            "    print('running 1 test', flush=True)\n"
            "    if 'slow' in sys.argv: time.sleep(30)\n"
            "    print('test result: ok. 1 passed')\n"
        )
        self.harness.chmod(0o755)
        self.wrapper = self.directory / "cargo.sh"
        event = json.dumps({"reason": "compiler-artifact", "profile": {"test": True},
                            "executable": str(self.harness)})
        self.wrapper.write_text(
            "#!/bin/bash\n"
            "if [[ \" $* \" == *' --no-run '* ]]; then\n"
            "printf '%s\\n' '" + event + "'\n"
            "else\nexec '" + str(self.harness) + "' \"$@\"\nfi\n"
        )

    def run_feedback(self, *args):
        output = self.directory / "evidence"
        environment = os.environ.copy()
        environment.pop("RUST_MIN_STACK", None)
        result = subprocess.run(
            [sys.executable, str(RUNNER), "--cargo-wrapper", str(self.wrapper),
             "--output", str(output), *args],
            env=environment, text=True, capture_output=True, timeout=20,
        )
        return result, json.loads((output / "timing.json").read_text())

    def test_runs_tests_through_cargo_and_records_both_phases(self):
        result, report = self.run_feedback("--filter", "works")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(report["status"], "passed")
        self.assertEqual(report["selected_tests"], 1)
        self.assertIn("--no-run", report["build"]["command"])
        self.assertIn(str(self.wrapper.resolve()), report["tests"]["command"])
        self.assertNotIn("--no-run", report["tests"]["command"])
        self.assertGreaterEqual(report["build"]["seconds"], 0)
        self.assertGreaterEqual(report["tests"]["seconds"], 0)

    def test_empty_filter_selection_is_failure(self):
        result, report = self.run_feedback("--filter", "missing")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertEqual(report["status"], "empty_selection")
        self.assertNotIn("tests", report)

    def test_test_execution_is_bounded(self):
        result, report = self.run_feedback("--filter", "slow", "--test-timeout", "1")
        self.assertEqual(result.returncode, 124, result.stdout + result.stderr)
        self.assertTrue(report["tests"]["timed_out"])
        self.assertLess(report["tests"]["seconds"], 5)

    def test_build_failure_does_not_execute_stale_artifact(self):
        self.wrapper.write_text(self.wrapper.read_text() + "exit 7\n")
        result, report = self.run_feedback("--full")
        self.assertEqual(result.returncode, 7, result.stdout + result.stderr)
        self.assertEqual(report["status"], "build_failed")
        self.assertNotIn("tests", report)

    def test_build_is_bounded(self):
        self.wrapper.write_text("#!/bin/bash\nsleep 30\n")
        result, report = self.run_feedback("--full", "--build-timeout", "1")
        self.assertEqual(result.returncode, 124, result.stdout + result.stderr)
        self.assertTrue(report["build"]["timed_out"])
        self.assertNotIn("tests", report)

    def test_standalone_worker_intent_avoids_cargo(self):
        self.wrapper.write_text("#!/bin/bash\nexit 19\n")
        result, report = self.run_feedback("--module", "worker_intent", "--full")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(report["status"], "passed")
        self.assertGreater(report["selected_tests"], 0)


if __name__ == "__main__":
    unittest.main()
