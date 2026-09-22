#!/usr/bin/env python3

import json
import hashlib
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))

from apex_deterministic_verifier import grade_trajectory, normalize_eur  # noqa: E402
from apex_matched_benchmark import report  # noqa: E402


class ApexDeterministicVerifierTests(unittest.TestCase):
    def test_normalizes_exact_and_unrounded_euro_answers(self):
        self.assertEqual(normalize_eur("EUR 393.0").normalized, "EUR 393.0")
        self.assertEqual(normalize_eur("EUR 392967484.8").normalized, "EUR 393.0")

    def test_grades_last_agent_message(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "trajectory.json"
            path.write_text(
                json.dumps(
                    {
                        "schema_version": "ATIF-v1.7",
                        "steps": [
                            {"source": "user", "message": "task"},
                            {"source": "agent", "message": "EUR 392967484.8"},
                        ],
                    }
                ),
                encoding="utf-8",
            )
            result = grade_trajectory(path, task_id="task-1", expected="EUR 393.0")
            self.assertEqual(result["score"], 1.0)
            self.assertEqual(result["normalized_answer"], "EUR 393.0")


class ApexMatchedReportTests(unittest.TestCase):
    def _run(self, root: Path, *, score: float = 1.0, valid_grader: bool = True, answer: str = "EUR 393.0") -> None:
        (root / "agent").mkdir(parents=True)
        (root / "verifier").mkdir(parents=True)
        (root / "agent" / "trajectory.json").write_text(
            json.dumps({"schema_version": "ATIF-v1.7", "agent": {"model_name": "test-model"}, "steps": [{"source": "user", "message": "task prompt"}, {"source": "agent", "message": answer}]}),
            encoding="utf-8",
        )
        (root / "result.json").write_text(
            json.dumps(
                {
                    "config": {"agent": {"model_name": "test-model"}},
                    "started_at": "2026-01-01T00:00:00Z",
                    "finished_at": "2026-01-01T00:00:10Z",
                    "agent_execution": {
                        "started_at": "2026-01-01T00:00:01Z",
                        "finished_at": "2026-01-01T00:00:09Z",
                    },
                    "agent_result": {"n_input_tokens": 100, "n_cache_tokens": 25, "n_output_tokens": 20, "cost_usd": 0.01},
                    "verifier_result": {"rewards": {"reward": score}},
                }
            ),
            encoding="utf-8",
        )
        details = {
            "grading_run_status": "success" if valid_grader else "error",
            "verifier_results": [{"verifier_id": "deterministic_final_answer", "score": score}] if valid_grader else [],
        }
        (root / "verifier" / "grade_details.json").write_text(json.dumps(details), encoding="utf-8")
        (root / "agent" / "task.txt").write_text("task prompt", encoding="utf-8")
        capture = {
            "schema": "hsm.apex.execution_capture.v1", "capture_source": "harbor_codex_runner",
            "task_id": "task-1", "task_content_sha256": self._ref(root, "agent/task.txt")["sha256"],
            "model": "test-model", "model_evidence": "configured_and_trajectory",
            "harness": {"name": "codex", "version": "test"},
            "budget": {"agent_timeout_sec": 600, "cpus": 2, "memory_mb": 2048},
            "tool_exposure": {"schema": "hsm.apex.configured_tools.v1", "mcp_servers": [{"name": "world", "transport": "streamable-http", "url": "http://world:8000/mcp"}], "builtin_config": {"web_search": "disabled"}},
        }
        (root / "agent" / "execution-capture.json").write_text(json.dumps(capture), encoding="utf-8")

    def _ref(self, root, path):
        return {"path": path, "sha256": hashlib.sha256((root / path).read_bytes()).hexdigest()}

    def _arm(self, root):
        return {"task_id": "task-1", "run_dir": str(root), "artifacts": {
            key: self._ref(root, path) for key, path in {
                "capture": "agent/execution-capture.json", "task": "agent/task.txt", "result": "result.json",
                "trajectory": "agent/trajectory.json", "grader": "verifier/grade_details.json",
            }.items()
        }}

    def _manifest(self, root):
        return {"schema": "hsm.apex.matched_benchmark.v1", "model": "test-model", "expected_answer": "EUR 393.0", "tasks": [{"task_id": "task-1", "company_os": self._arm(root / "company"), "direct": self._arm(root / "direct")}]}

    def _pair(self, root):
        self._run(root / "company")
        self._run(root / "direct")
        return self._manifest(root)

    def test_report_matches_arms_and_counts_empty_grader_as_infrastructure(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            company = root / "company"
            direct = root / "direct"
            self._run(company)
            self._run(direct, valid_grader=False)
            result = report(
                {
                    "schema": "hsm.apex.matched_benchmark.v1",
                    "model": "test-model",
                    "expected_answer": "EUR 393.0",
                    "tasks": [
                        {
                            "task_id": "task-1",
                            "company_os": self._arm(company),
                            "direct": self._arm(direct),
                        }
                    ],
                }
            )
            self.assertEqual(result["aggregate"]["company_os"]["passes"], 1)
            self.assertEqual(result["aggregate"]["direct"]["infrastructure_failures"], 1)
            self.assertEqual(result["tasks"][0]["company_os"]["normalized_answer"], "EUR 393.0")

    def test_mutated_result_bytes_are_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = self._pair(root)
            path = root / "direct/result.json"
            path.write_text(path.read_text() + " ")
            with self.assertRaisesRegex(ValueError, "digest"):
                report(manifest)

    def test_task_model_and_budget_mismatches_are_refused(self):
        for field, value in [("task_id", "other"), ("model", "other-model"), ("budget", {"agent_timeout_sec": 10})]:
            with self.subTest(field=field), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self._pair(root)
                path = root / "direct/agent/execution-capture.json"
                capture = json.loads(path.read_text())
                capture[field] = value
                path.write_text(json.dumps(capture))
                with self.assertRaises(ValueError):
                    report(self._manifest(root))

    def test_tool_exposure_difference_requires_declared_experiment(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self._pair(root)
            path = root / "direct/agent/execution-capture.json"
            capture = json.loads(path.read_text())
            capture["tool_exposure"]["builtin_config"]["web_search"] = "enabled"
            path.write_text(json.dumps(capture))
            manifest = self._manifest(root)
            with self.assertRaisesRegex(ValueError, "tool_exposure"):
                report(manifest)
            manifest["experiment"] = {"vary": ["tool_exposure"], "reason": "Measure tool exposure"}
            result = report(manifest)
            self.assertEqual(result["experiment"]["vary"], ["tool_exposure"])

    def test_legacy_directory_search_cannot_certify_a_pair(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            manifest = self._pair(root)
            manifest["tasks"][0]["company_os"].pop("artifacts")
            with self.assertRaisesRegex(ValueError, "artifact"):
                report(manifest)

    def test_malformed_trajectory_cannot_use_raw_answer_fallback(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self._pair(root)
            (root / "direct/agent/trajectory.json").write_text('invalid [REDACTED] EUR 393.0')
            with self.assertRaisesRegex(ValueError, "JSON"):
                report(self._manifest(root))


if __name__ == "__main__":
    unittest.main()
