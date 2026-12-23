"""Public CLI checks for the strict JUnit evidence gate."""

import pathlib
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).with_name("ci-test-report.py")


class ReportTests(unittest.TestCase):
    def run_report(self, xml):
        with tempfile.TemporaryDirectory() as directory:
            report = pathlib.Path(directory) / "results.xml"
            report.write_text(xml)
            return subprocess.run([sys.executable, str(SCRIPT), str(report)], capture_output=True, text=True, check=False)

    def test_real_cases_pass(self):
        result = self.run_report('<testsuites><testsuite tests="1"><testcase name="fixture"/></testsuite></testsuites>')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("verified 1 tests", result.stdout)

    def test_skipped_cases_fail(self):
        result = self.run_report('<testsuite><testcase><skipped/></testcase></testsuite>')
        self.assertEqual(result.returncode, 1)
        self.assertIn("skipped tests", result.stderr)

    def test_failure_elements_and_declared_failures_fail(self):
        for xml in ('<testsuite><testcase><failure/></testcase></testsuite>', '<testsuite errors="1"><testcase/></testsuite>'):
            with self.subTest(xml=xml):
                self.assertEqual(self.run_report(xml).returncode, 1)

    def test_empty_invalid_or_missing_reports_fail(self):
        for xml in ('<testsuite tests="0"/>', '<not-junit/>', 'broken XML'):
            with self.subTest(xml=xml):
                self.assertEqual(self.run_report(xml).returncode, 1)
        result = subprocess.run([sys.executable, str(SCRIPT), "/nonexistent/ci-report.xml"], capture_output=True, check=False)
        self.assertEqual(result.returncode, 1)


if __name__ == "__main__":
    unittest.main()
