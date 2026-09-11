#!/usr/bin/env python3

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[1]
RUNNER = REPO_ROOT / "scripts/company-os-benchmark.py"
COMPARATOR = REPO_ROOT / "scripts/compare_bench.py"


def metric(name, path, higher_is_better, budget):
    return {
        "name": name,
        "unit": "score" if higher_is_better else "usd",
        "higher_is_better": higher_is_better,
        "source": {"kind": "json_path", "path": path},
        "budget": budget,
    }


class CompanyOsBenchmarkTests(unittest.TestCase):
    def run_manifest(self, manifest, root):
        manifest_path = root / "manifest.json"
        output_path = root / "result.json"
        markdown_path = root / "result.md"
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        completed = subprocess.run(
            [
                sys.executable,
                str(RUNNER),
                "--manifest",
                str(manifest_path),
                "--root",
                str(root),
                "--out",
                str(output_path),
                "--markdown",
                str(markdown_path),
                "--sha",
                "test-sha",
                "--ref",
                "test-ref",
                "--mode",
                "test",
            ],
            cwd=REPO_ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        result = json.loads(output_path.read_text(encoding="utf-8")) if output_path.exists() else None
        markdown = markdown_path.read_text(encoding="utf-8") if markdown_path.exists() else ""
        return completed, result, markdown

    def test_stdout_metrics_wall_time_and_evidence_are_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            payload = json.dumps(
                {
                    "quality": 0.92,
                    "cost_usd": 0.03,
                    "evidence_refs": ["company-os:task:task-123"],
                }
            )
            manifest = {
                "schema_version": "hsm.company_benchmark.v1",
                "name": "task-value",
                "workload": {
                    "argv": [sys.executable, "-c", f"print({payload!r})"],
                    "warmups": 1,
                    "samples": 3,
                    "result": {"kind": "stdout_json"},
                },
                "metrics": [
                    metric("task.quality", "quality", True, 0.8),
                    metric("task.cost", "cost_usd", False, 0.05),
                    {
                        "name": "task.wall_time",
                        "unit": "ms",
                        "higher_is_better": False,
                        "source": {"kind": "wall_time_ms"},
                    },
                ],
            }

            completed, result, markdown = self.run_manifest(manifest, root)

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(result["schema"], "hsm.company_benchmark_result.v1")
            self.assertEqual(result["status"], "pass")
            self.assertEqual(len(result["sample_results"]), 3)
            self.assertEqual(result["metrics"][0]["value"], 0.92)
            self.assertIn("company-os:task:task-123", markdown)
            self.assertIn("Verdict: PASS", markdown)

    def test_budget_breach_writes_results_and_exits_one(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            payload = json.dumps({"quality": 0.5})
            manifest = {
                "schema_version": "hsm.company_benchmark.v1",
                "name": "quality-floor",
                "workload": {
                    "argv": [sys.executable, "-c", f"print({payload!r})"],
                    "warmups": 0,
                    "samples": 2,
                    "result": {"kind": "stdout_json"},
                },
                "metrics": [metric("task.quality", "quality", True, 0.8)],
            }

            completed, result, markdown = self.run_manifest(manifest, root)

            self.assertEqual(completed.returncode, 1)
            self.assertEqual(result["status"], "fail")
            self.assertIn("below required minimum", result["failures"][0])
            self.assertIn("Verdict: FAIL", markdown)

    def test_json_file_adapter_supports_phase_and_sample_placeholders(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            writer = (
                "import json,sys; "
                "open(sys.argv[1], 'w').write(json.dumps({'mean_score': 0.88, "
                "'token_usage': {'mean_tokens_per_task': 1200}}))"
            )
            manifest = {
                "schema_version": "hsm.company_benchmark.v1",
                "name": "company-eval-summary",
                "workload": {
                    "argv": [sys.executable, "-c", writer, "summary-{phase}-{sample}.json"],
                    "warmups": 1,
                    "samples": 2,
                    "result": {"kind": "json_file", "path": "summary-{phase}-{sample}.json"},
                },
                "metrics": [
                    metric("task.quality", "mean_score", True, 0.75),
                    {
                        "name": "task.tokens",
                        "unit": "tokens",
                        "higher_is_better": False,
                        "source": {"kind": "json_path", "path": "token_usage.mean_tokens_per_task"},
                        "budget": 2_000,
                    },
                ],
            }

            completed, result, markdown = self.run_manifest(manifest, root)

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(result["metrics"][1]["value"], 1_200)
            self.assertIn("file:summary-sample-0.json", markdown)

    def test_invalid_manifest_exits_two_without_a_result_claim(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = {
                "schema_version": "hsm.company_benchmark.v1",
                "name": "invalid",
                "workload": {"argv": ["true"], "unknown": True},
                "metrics": [
                    {
                        "name": "wall",
                        "unit": "ms",
                        "higher_is_better": False,
                        "source": {"kind": "wall_time_ms"},
                    }
                ],
            }

            completed, result, _ = self.run_manifest(manifest, root)

            self.assertEqual(completed.returncode, 2)
            self.assertIsNone(result)
            self.assertIn("unknown field", completed.stderr)

    def test_resource_usage_and_per_metric_regression_budget_are_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = {
                "schema_version": "hsm.company_benchmark.v1",
                "name": "resource-observations",
                "workload": {
                    "argv": [sys.executable, "-c", "sum(i*i for i in range(20000))"],
                    "warmups": 0,
                    "samples": 2,
                },
                "metrics": [
                    {
                        "name": "process.cpu_time",
                        "unit": "ms",
                        "higher_is_better": False,
                        "source": {"kind": "resource_usage", "stat": "cpu_time_ms"},
                        "regression_budget": 0.2,
                    },
                    {
                        "name": "process.major_faults",
                        "unit": "faults",
                        "higher_is_better": False,
                        "source": {"kind": "resource_usage", "stat": "major_page_faults"},
                    },
                ],
            }

            completed, result, markdown = self.run_manifest(manifest, root)

            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertGreater(result["metrics"][0]["value"], 0)
            self.assertGreaterEqual(result["metrics"][1]["value"], 0)
            self.assertEqual(result["metrics"][0]["regression_budget"], 0.2)
            self.assertIn("20.0%", markdown)

    def test_comparator_uses_baseline_metric_budget_and_handles_zero(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base = {
                "schema_version": 1,
                "git_sha": "base",
                "metrics": [
                    {
                        "name": "latency",
                        "value": 100,
                        "stddev": 1,
                        "samples": 20,
                        "unit": "ms",
                        "higher_is_better": False,
                        "regression_budget": 0.05,
                    },
                    {
                        "name": "error_rate",
                        "value": 0,
                        "stddev": 0,
                        "samples": 20,
                        "unit": "ratio",
                        "higher_is_better": False,
                    },
                ],
            }
            head = json.loads(json.dumps(base))
            head["git_sha"] = "head"
            head["metrics"][0]["value"] = 106
            base_path = root / "base.json"
            head_path = root / "head.json"
            base_path.write_text(json.dumps(base), encoding="utf-8")
            head_path.write_text(json.dumps(head), encoding="utf-8")
            completed = subprocess.run(
                [
                    sys.executable,
                    str(COMPARATOR),
                    "--base",
                    str(base_path),
                    "--head",
                    str(head_path),
                    "--threshold",
                    "0.10",
                    "--min-samples",
                    "3",
                    "--max-cv",
                    "0.25",
                    "--markdown",
                    str(root / "comparison.md"),
                    "--json-out",
                    str(root / "comparison.json"),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            comparison = json.loads((root / "comparison.json").read_text(encoding="utf-8"))

            self.assertEqual(completed.returncode, 1, completed.stderr)
            self.assertEqual(comparison["metrics"][0]["threshold"], 0.05)
            self.assertIn("regression 6.00% > 5.00%", comparison["metrics"][0]["reasons"])
            self.assertEqual(comparison["metrics"][1]["delta"], 0)


if __name__ == "__main__":
    unittest.main()
