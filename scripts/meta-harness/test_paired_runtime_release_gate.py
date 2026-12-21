#!/usr/bin/env python3
"""Tests for paired voice release evidence and measured-gain acceptance."""

from __future__ import annotations

import hashlib
import json
import shutil
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MH = REPO / "scripts" / "meta-harness"
sys.path.insert(0, str(MH))

from paired_runtime_release_gate import RUNTIMES, evaluate  # noqa: E402


def _digest(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


class PairedRuntimeReleaseGateTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp_dir = tempfile.TemporaryDirectory(prefix="hsm-paired-release-")
        self.root = Path(self.temp_dir.name)
        schema_dir = REPO / "schemas"
        self.bundle_schema = json.loads((schema_dir / "paired_runtime_release_bundle.v1.json").read_text())
        self.matrix_schema = json.loads((schema_dir / "company_os_voice_eval_matrix.v1.json").read_text())
        self.task_pack_digest = "d" * 64
        self.scenario_raw = b'{"case_id":"scenario-1","prompt":"run the expected workflow"}\n'
        self.scenario_digest = _digest(self.scenario_raw)
        self.audio_raw: bytes | None = None
        self.candidate_thresholds: dict | None = None

    def tearDown(self) -> None:
        self.temp_dir.cleanup()

    def _write_bundle(self, bundle_role: str, candidate_id: str, scores: dict[str, float], policy_digest_override: str | None = None) -> Path:
        bundle_root = self.root / bundle_role
        bundle_root.mkdir()
        policy_digest = policy_digest_override or "sha256:" + ("c" if bundle_role == "candidate" else "b") * 64
        audio_ref = None
        if self.audio_raw is not None:
            audio_path = bundle_root / "scenarios" / "audio.wav"
            audio_path.parent.mkdir(exist_ok=True)
            audio_path.write_bytes(self.audio_raw)
            audio_ref = {"path": "scenarios/audio.wav", "sha256": _digest(self.audio_raw)}
        runtimes: dict[str, dict] = {}
        for runtime in RUNTIMES:
            (bundle_root / "scenarios").mkdir(exist_ok=True)
            (bundle_root / "scenarios" / "scenario-1.json").write_bytes(self.scenario_raw)
            trace_path = bundle_root / "traces" / f"{runtime}.ndjson"
            trace_path.parent.mkdir(exist_ok=True)
            trace_raw = b'{"event_type":"tool_complete","tool_name":"company_create_task"}\n'
            trace_path.write_bytes(trace_raw)
            trace_digest = _digest(trace_raw)
            result_path = bundle_root / "results" / f"{runtime}.json"
            result_path.parent.mkdir(exist_ok=True)
            result = {
                "scenario_id": "scenario-1",
                "runtime_mode": runtime,
                "scenario_sha256": self.scenario_digest,
                "trace_sha256": trace_digest,
                "active_runtime_policy_digest": policy_digest,
                "score": scores[runtime],
                "finalized": True,
                "tool_calls": 1,
                "latency_s": 1.0,
                "kpi_evidence": [
                    {"name": "task-created", "category": "deterministic", "score": 1.0},
                    {"name": "answer-correct", "category": "semantic", "score": 0.9},
                ],
                "judge_provenance": {"provider": "test", "model": "pinned-judge"},
            }
            result_raw = (json.dumps(result, sort_keys=True) + "\n").encode()
            result_path.write_bytes(result_raw)
            matrix = {
                "schema_version": "hsm.company_os.voice_eval_matrix.v1",
                "candidate_id": candidate_id,
                "runtime_mode": runtime,
                "generated_at": "2026-09-25T12:00:00+00:00",
                "provenance": {
                    "git_commit": "a" * 40 if bundle_role == "candidate" else "b" * 40,
                    "harness_digest": "e" * 64,
                    "task_pack_digest": self.task_pack_digest,
                    "runner_version": "test-runner-v1",
                    "active_runtime_policy_digest": policy_digest,
                },
                "thresholds": self.candidate_thresholds if bundle_role == "candidate" and self.candidate_thresholds else {
                    "minimum_score": 0.7,
                    "minimum_deterministic_score": 1.0,
                    "minimum_judge_score": 0.7,
                    "maximum_score_drop": 0.05,
                },
                "scenarios": [{
                    "scenario_id": "scenario-1",
                    "scenario_sha256": self.scenario_digest,
                    "scenario_artifact": {"path": "scenarios/scenario-1.json", "sha256": self.scenario_digest},
                    **({"audio_fixture_artifact": audio_ref} if audio_ref else {}),
                    "result_artifact": {
                        "path": result_path.relative_to(bundle_root).as_posix(),
                        "sha256": _digest(result_raw),
                    },
                    "trace_artifact": {
                        "path": trace_path.relative_to(bundle_root).as_posix(),
                        "sha256": trace_digest,
                    },
                    "trace_sha256": trace_digest,
                    "active_runtime_policy_digest": policy_digest,
                    "outcome": "success",
                    "score": scores[runtime],
                    "finalized": True,
                    "tool_calls": 1,
                    "latency_s": 1.0,
                    "kpi_evidence": result["kpi_evidence"],
                    "judge_provenance": result["judge_provenance"],
                }],
            }
            matrix_path = bundle_root / f"{runtime}.matrix.json"
            matrix_raw = (json.dumps(matrix, sort_keys=True) + "\n").encode()
            matrix_path.write_bytes(matrix_raw)
            runtimes[runtime] = {
                "matrix": {
                    "path": matrix_path.relative_to(bundle_root).as_posix(),
                    "sha256": _digest(matrix_raw),
                }
            }
        bundle = {
            "schema_version": "hsm.paired_runtime_release_bundle.v1",
            "bundle_role": bundle_role,
            "candidate_id": candidate_id,
            "generated_at": datetime.now(timezone.utc).isoformat(),
            "task_pack_digest": self.task_pack_digest,
            "runtimes": runtimes,
        }
        bundle_path = bundle_root / "bundle.json"
        bundle_path.write_text(json.dumps(bundle, sort_keys=True) + "\n", encoding="utf-8")
        return bundle_path

    def _evaluate(self, candidate_scores: dict[str, float]) -> dict:
        baseline_scores = {runtime: 0.9 for runtime in RUNTIMES}
        candidate_path = self._write_bundle("candidate", "candidate-1", candidate_scores)
        baseline_path = self._write_bundle("baseline", "baseline-1", baseline_scores)
        candidate = json.loads(candidate_path.read_text())
        baseline = json.loads(baseline_path.read_text())
        return evaluate(
            candidate_path,
            baseline_path,
            candidate,
            baseline,
            self.bundle_schema,
            self.matrix_schema,
        )

    def test_equal_scores_fail_so_no_gain_changes_are_pruned(self) -> None:
        report = self._evaluate({runtime: 0.9 for runtime in RUNTIMES})
        self.assertEqual(report["verdict"], "fail")
        self.assertTrue(any("not above zero" in row for row in report["findings"]))
        self.assertEqual(report["paired_gain"], {"scenario_pairs": 2, "mean_score_delta": 0.0})

    def test_one_small_gain_does_not_outweigh_a_larger_loss(self) -> None:
        # Old rule: any single positive delta counted as a gain. Mean delta here is -0.015.
        report = self._evaluate({"speech_to_speech": 0.91, "cascaded": 0.86})
        self.assertEqual(report["verdict"], "fail")
        self.assertTrue(any("not above zero" in row for row in report["findings"]), report["findings"])
        self.assertEqual(report["paired_gain"]["scenario_pairs"], 2)
        self.assertEqual(report["paired_gain"]["mean_score_delta"], -0.015)

    def test_the_report_shows_how_many_pairs_back_a_passing_gain(self) -> None:
        report = self._evaluate({"speech_to_speech": 0.9, "cascaded": 0.95})
        self.assertEqual(report["paired_gain"], {"scenario_pairs": 2, "mean_score_delta": 0.025})

    def test_candidate_cannot_set_its_own_pass_marks(self) -> None:
        self.candidate_thresholds = {
            "minimum_score": 0.0,
            "minimum_deterministic_score": 0.0,
            "minimum_judge_score": 0.0,
            "maximum_score_drop": 1.0,
        }
        report = self._evaluate({runtime: 0.05 for runtime in RUNTIMES})
        self.assertEqual(report["verdict"], "fail")
        loose = [row for row in report["findings"] if "looser than the gate" in row]
        self.assertEqual(len(loose), 8, report["findings"])  # four fields on each of two runtimes
        self.assertTrue(any("minimum_score declared as 0.0" in row and "floor of 0.7" in row for row in loose), loose)
        self.assertTrue(any("maximum_score_drop declared as 1.0" in row and "ceiling of 0.05" in row for row in loose), loose)
        for runtime in RUNTIMES:
            comparison = report["runtimes"][runtime]["comparison"]
            self.assertTrue(any("did not meet score" in row for row in comparison["findings"]), "the gate's own floor still applies to the scenario")
            self.assertTrue(any("regressed" in row for row in comparison["findings"]), "the gate's own drop ceiling still applies")

    def test_candidate_may_declare_stricter_pass_marks(self) -> None:
        self.candidate_thresholds = {
            "minimum_score": 0.95,
            "minimum_deterministic_score": 1.0,
            "minimum_judge_score": 0.7,
            "maximum_score_drop": 0.01,
        }
        report = self._evaluate({"speech_to_speech": 0.9, "cascaded": 0.99})
        self.assertFalse(any("looser" in row for row in report["findings"]), report["findings"])
        self.assertEqual(report["verdict"], "fail", "0.9 is under the stricter declared minimum of 0.95")

    def test_positive_gain_can_pass_when_both_runtime_scenarios_pass(self) -> None:
        report = self._evaluate({"speech_to_speech": 0.9, "cascaded": 0.95})
        self.assertEqual(report["verdict"], "pass", report["findings"])

    def test_gain_cannot_override_a_failing_runtime_scenario(self) -> None:
        report = self._evaluate({"speech_to_speech": 0.65, "cascaded": 0.95})
        self.assertEqual(report["verdict"], "fail")
        self.assertTrue(any("did not meet score" in row for row in report["runtimes"]["speech_to_speech"]["comparison"]["findings"]))

    def test_matrix_cannot_hide_failed_deterministic_result(self) -> None:
        candidate_path = self._write_bundle("candidate", "candidate-1", {runtime: 0.95 for runtime in RUNTIMES})
        baseline_path = self._write_bundle("baseline", "baseline-1", {runtime: 0.9 for runtime in RUNTIMES})
        matrix_path = candidate_path.parent / "cascaded.matrix.json"
        matrix = json.loads(matrix_path.read_text())
        result_path = candidate_path.parent / matrix["scenarios"][0]["result_artifact"]["path"]
        result = json.loads(result_path.read_text())
        result["kpi_evidence"][0]["score"] = 0.0
        result_raw = (json.dumps(result, sort_keys=True) + "\n").encode()
        result_path.write_bytes(result_raw)
        matrix["scenarios"][0]["result_artifact"]["sha256"] = _digest(result_raw)
        matrix_raw = (json.dumps(matrix, sort_keys=True) + "\n").encode()
        matrix_path.write_bytes(matrix_raw)
        candidate = json.loads(candidate_path.read_text())
        candidate["runtimes"]["cascaded"]["matrix"]["sha256"] = _digest(matrix_raw)
        report = evaluate(candidate_path, baseline_path, candidate, json.loads(baseline_path.read_text()), self.bundle_schema, self.matrix_schema)
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("kpi_evidence differs from result artifact", str(report["runtimes"]["cascaded"]))

    def test_candidate_and_baseline_must_observe_distinct_policies(self) -> None:
        same_digest = "sha256:" + "a" * 64
        candidate_path = self._write_bundle("candidate", "candidate-1", {runtime: 0.95 for runtime in RUNTIMES}, same_digest)
        baseline_path = self._write_bundle("baseline", "baseline-1", {runtime: 0.9 for runtime in RUNTIMES}, same_digest)
        report = evaluate(candidate_path, baseline_path, json.loads(candidate_path.read_text()), json.loads(baseline_path.read_text()), self.bundle_schema, self.matrix_schema)
        self.assertEqual(report["verdict"], "fail")
        self.assertTrue(any("same active runtime policy digest" in item for item in report["findings"]))

    def test_matrix_artifacts_resolve_relative_to_nested_matrix(self) -> None:
        candidate_path = self._write_bundle("candidate", "candidate-1", {"speech_to_speech": 0.9, "cascaded": 0.95})
        baseline_path = self._write_bundle("baseline", "baseline-1", {runtime: 0.9 for runtime in RUNTIMES})
        for bundle_path in (candidate_path, baseline_path):
            nested = bundle_path.parent / "nested"
            nested.mkdir()
            for directory in ("scenarios", "results", "traces"):
                shutil.move(str(bundle_path.parent / directory), str(nested / directory))
            bundle = json.loads(bundle_path.read_text())
            for runtime in RUNTIMES:
                matrix_name = f"{runtime}.matrix.json"
                shutil.move(str(bundle_path.parent / matrix_name), str(nested / matrix_name))
                bundle["runtimes"][runtime]["matrix"]["path"] = f"nested/{matrix_name}"
            bundle_path.write_text(json.dumps(bundle), encoding="utf-8")
        report = evaluate(candidate_path, baseline_path, json.loads(candidate_path.read_text()), json.loads(baseline_path.read_text()), self.bundle_schema, self.matrix_schema)
        self.assertEqual(report["verdict"], "pass", report["findings"])

    def test_candidate_and_baseline_must_use_same_audio_bytes(self) -> None:
        self.scenario_raw = b'{"case_id":"scenario-1","audio_fixture":"audio.wav"}\n'
        self.scenario_digest = _digest(self.scenario_raw)
        self.audio_raw = b"RIFF-candidate-audio"
        candidate_path = self._write_bundle("candidate", "candidate-1", {"speech_to_speech": 0.9, "cascaded": 0.95})
        self.audio_raw = b"RIFF-baseline-audio"
        baseline_path = self._write_bundle("baseline", "baseline-1", {runtime: 0.9 for runtime in RUNTIMES})
        report = evaluate(candidate_path, baseline_path, json.loads(candidate_path.read_text()), json.loads(baseline_path.read_text()), self.bundle_schema, self.matrix_schema)
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("candidate/baseline audio fixture bytes differ", str(report["runtimes"]))


if __name__ == "__main__":
    unittest.main()
