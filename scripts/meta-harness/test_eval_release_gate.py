#!/usr/bin/env python3
"""Public-CLI contract tests for the fixed-budget eval release gate."""

from __future__ import annotations

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from copy import deepcopy
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
GATE = REPO / "scripts" / "meta-harness" / "eval_release_gate.py"
SURFACES = ("empty", "deferred", "full")
MODEL_TIERS = ("hosted", "local", "mid_tier")
COMPACTION_ROUNDS = (1, 5)
SHA_A = "a" * 64
SHA_B = "b" * 64
SHA_C = "c" * 64


@dataclass
class EvalBundle:
    document: dict
    files: dict[str, dict]


def _json_bytes(document: dict) -> bytes:
    return json.dumps(document, sort_keys=True, separators=(",", ":")).encode()


def _document_digest(document: dict) -> str:
    return hashlib.sha256(_json_bytes(document)).hexdigest()


def _artifact(candidate_id: str) -> EvalBundle:
    budget = {
        "max_provider_attempts": 4,
        "max_tool_calls": 8,
        "max_input_tokens": 12_000,
        "max_output_tokens": 2_000,
        "max_spend_usd": 0.25,
        "max_wall_time_ms": 90_000,
    }
    provenance = {
        "git_commit": "1" * 40,
        "harness_digest": SHA_A,
        "task_pack_digest": SHA_B,
        "runner_version": "eval-release-gate.v1",
    }
    cells = []
    files: dict[str, dict] = {}
    for surface in SURFACES:
        for tier in MODEL_TIERS:
            for rounds in COMPACTION_ROUNDS:
                samples = []
                for sample_index in range(5):
                    sample_id = f"{surface}-{tier}-{rounds}-{sample_index}"
                    cost_path = f"artifacts/{sample_id}.cost.json"
                    cost_evidence = {
                        "schema_version": "hsm.eval_cost_evidence.v1",
                        "sample_id": sample_id,
                        "kind": "provider_billed" if tier != "local" else "local_metered",
                        "currency": "USD",
                        "line_items": [
                            {"source_id": f"charge-{sample_id}", "amount_usd": 0.01}
                        ],
                    }
                    files[cost_path] = cost_evidence
                    events = [
                        {"kind": "provider_attempt", "attempt_id": f"{sample_id}-attempt-1"},
                        {"kind": "provider_attempt", "attempt_id": f"{sample_id}-attempt-2"},
                        {"kind": "usage", "input_tokens": 1_000, "output_tokens": 200},
                    ]
                    if surface != "empty":
                        events.extend(
                            {"kind": "tool_call", "call_id": f"{sample_id}-tool-{index}"}
                            for index in range(2)
                        )
                    events.extend(
                        {"kind": "compaction", "round": round_index}
                        for round_index in range(1, rounds + 1)
                    )
                    result_path = f"artifacts/{sample_id}.result.json"
                    result = {
                        "schema_version": "hsm.eval_sample_result.v1",
                        "sample_id": sample_id,
                        "surface": surface,
                        "model_tier": tier,
                        "compaction_rounds": rounds,
                        "provider": "fixture-provider",
                        "model": f"fixture-{tier}",
                        "model_config_digest": SHA_B,
                        "provenance": provenance,
                        "started_at_ms": 10_000,
                        "completed_at_ms": 11_000 + sample_index * 100,
                        "outcome": "success",
                        "events": events,
                        "cost_evidence_artifact": {
                            "path": cost_path,
                            "sha256": _document_digest(cost_evidence),
                        },
                    }
                    files[result_path] = result
                    samples.append(
                        {
                            "sample_id": sample_id,
                            "result_artifact": {
                                "path": result_path,
                                "sha256": _document_digest(result),
                            },
                        }
                    )
                cells.append(
                    {
                        "surface": surface,
                        "model_tier": tier,
                        "compaction_rounds": rounds,
                        "provider": "fixture-provider",
                        "model": f"fixture-{tier}",
                        "model_config_digest": SHA_B,
                        "samples": samples,
                    }
                )
    document = {
        "schema_version": "hsm.eval_release_matrix.v1",
        "candidate_id": candidate_id,
        "generated_at": "2026-08-31T12:00:00Z",
        "provenance": provenance,
        "matrix": {
            "surfaces": list(SURFACES),
            "model_tiers": list(MODEL_TIERS),
            "compaction_rounds": list(COMPACTION_ROUNDS),
            "min_samples_per_cell": 5,
        },
        "fixed_budget": budget,
        "thresholds": {
            "min_success_rate": 0.8,
            "max_p95_latency_ms": 5_000,
            "max_mean_cost_usd": 0.05,
            "max_success_rate_drop": 0.05,
            "max_p95_latency_regression_ratio": 0.2,
            "max_mean_cost_regression_ratio": 0.2,
        },
        "baseline_artifact_sha256": SHA_A,
        "cells": cells,
    }
    return EvalBundle(document=document, files=files)


def _legacy_artifact(candidate_id: str) -> EvalBundle:
    bundle = _artifact(candidate_id)
    for cell in bundle.document["cells"]:
        for sample_index, sample in enumerate(cell["samples"]):
            sample_id = sample["sample_id"]
            cell_rounds = cell["compaction_rounds"]
            sample.clear()
            sample.update(
                {
                    "sample_id": sample_id,
                    "success": True,
                    "provider_attempts": 2,
                    "tool_calls": 0 if cell["surface"] == "empty" else 2,
                    "input_tokens": 1_000,
                    "output_tokens": 200,
                    "cost_usd": 0.01,
                    "latency_ms": 1_000 + sample_index * 100,
                    "compaction_rounds_observed": cell_rounds,
                    "cost_evidence": {
                        "kind": "provider_billed",
                        "source_digest": SHA_C,
                        "verified": True,
                    },
                }
            )
    bundle.files.clear()
    return bundle


def _seal(bundle: EvalBundle) -> None:
    for cell in bundle.document["cells"]:
        for sample in cell["samples"]:
            reference = sample.get("result_artifact")
            if not isinstance(reference, dict):
                continue
            result = bundle.files[reference["path"]]
            cost_reference = result["cost_evidence_artifact"]
            cost_reference["sha256"] = _document_digest(bundle.files[cost_reference["path"]])
            reference["sha256"] = _document_digest(result)


def _result(bundle: EvalBundle, cell_index: int, sample_index: int) -> dict:
    reference = bundle.document["cells"][cell_index]["samples"][sample_index]["result_artifact"]
    return bundle.files[reference["path"]]


def _cost(bundle: EvalBundle, cell_index: int, sample_index: int) -> dict:
    result = _result(bundle, cell_index, sample_index)
    return bundle.files[result["cost_evidence_artifact"]["path"]]


class EvalReleaseGateCliTests(unittest.TestCase):
    def _run(
        self,
        candidate: EvalBundle,
        baseline: EvalBundle,
        *,
        seal: bool = True,
    ) -> subprocess.CompletedProcess[str]:
        candidate = deepcopy(candidate)
        baseline = deepcopy(baseline)
        if seal:
            _seal(candidate)
            _seal(baseline)
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            candidate_root = root / "candidate"
            baseline_root = root / "baseline"
            candidate_root.mkdir()
            baseline_root.mkdir()
            for bundle_root, bundle in ((candidate_root, candidate), (baseline_root, baseline)):
                for relative_path, document in bundle.files.items():
                    target = bundle_root / relative_path
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(_json_bytes(document))
            baseline_path = baseline_root / "matrix.json"
            baseline_path.write_bytes(_json_bytes(baseline.document))
            candidate.document["baseline_artifact_sha256"] = hashlib.sha256(
                baseline_path.read_bytes()
            ).hexdigest()
            candidate_path = candidate_root / "matrix.json"
            candidate_path.write_bytes(_json_bytes(candidate.document))
            return subprocess.run(
                [
                    sys.executable,
                    str(GATE),
                    "--candidate",
                    str(candidate_path),
                    "--baseline",
                    str(baseline_path),
                    "--json",
                ],
                cwd=REPO,
                capture_output=True,
                text=True,
            )

    def test_incomplete_matrix_fails_with_reason_coded_finding(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["cells"].pop()

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("matrix_cell_missing", [row["code"] for row in report["findings"]])

    def test_complete_attributed_matrix_passes_and_reports_every_cell(self) -> None:
        proc = self._run(_artifact("candidate"), _artifact("baseline"))

        self.assertEqual(proc.returncode, 0, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["verdict"], "pass")
        self.assertEqual(report["matrix_cell_count"], 18)
        self.assertEqual(report["findings"], [])
        self.assertEqual(report["metrics"]["deferred|mid_tier|5"]["success_rate"], 1.0)

    def test_inline_metrics_without_bound_result_artifacts_are_rejected(self) -> None:
        proc = self._run(_legacy_artifact("candidate"), _artifact("baseline"))

        self.assertEqual(proc.returncode, 1, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertIn(
            "sample_result_artifact_missing",
            [row["code"] for row in report["findings"]],
        )

    def test_tampered_cost_evidence_fails_closed(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        _seal(candidate)
        _cost(candidate, 0, 0)["line_items"][0]["amount_usd"] = 0.03
        proc = self._run(candidate, baseline, seal=False)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertIn(
            "cost_evidence_artifact_digest_mismatch",
            [row["code"] for row in report["findings"]],
        )

    def test_result_artifact_must_bind_to_its_matrix_cell(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        _result(candidate, 0, 0)["surface"] = "full"

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn(
            "sample_result_binding_mismatch",
            [row["code"] for row in json.loads(proc.stdout)["findings"]],
        )

    def test_budget_contract_drift_and_sample_overrun_fail(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["fixed_budget"]["max_tool_calls"] = 1

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        codes = [row["code"] for row in json.loads(proc.stdout)["findings"]]
        self.assertIn("benchmark_contract_drift", codes)
        self.assertIn("fixed_budget_exceeded", codes)

    def test_insufficient_sample_size_fails(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["cells"][0]["samples"].pop()

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn(
            "sample_size_insufficient",
            [row["code"] for row in json.loads(proc.stdout)["findings"]],
        )

    def test_success_cost_and_latency_regressions_fail(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        _result(candidate, 0, 0)["outcome"] = "failure"
        _result(candidate, 0, 1)["outcome"] = "failure"
        for sample_index in range(5):
            _cost(candidate, 0, sample_index)["line_items"][0]["amount_usd"] = 0.02
            _result(candidate, 0, sample_index)["completed_at_ms"] = 17_000

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        codes = [row["code"] for row in json.loads(proc.stdout)["findings"]]
        self.assertIn("success_rate_regression", codes)
        self.assertIn("cost_regression", codes)
        self.assertIn("latency_regression", codes)

    def test_schema_unknown_fields_and_invalid_timestamp_fail(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["generated_at"] = "yesterday"
        candidate.document["ambient_authority"] = True

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        self.assertIn(
            "artifact_schema_invalid",
            [row["code"] for row in json.loads(proc.stdout)["findings"]],
        )

    def test_invalid_regression_threshold_returns_a_structured_refusal(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["thresholds"]["max_success_rate_drop"] = "unbounded"

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["verdict"], "fail")
        self.assertIn("threshold_invalid", [row["code"] for row in report["findings"]])

    def test_candidate_cannot_declare_looser_thresholds_than_the_gate(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["thresholds"] = {
            "min_success_rate": 0.0,
            "max_p95_latency_ms": 1e9,
            "max_mean_cost_usd": 1e9,
            "max_success_rate_drop": 1.0,
            "max_p95_latency_regression_ratio": 1.0,
            "max_mean_cost_regression_ratio": 1.0,
        }

        proc = self._run(candidate, baseline)

        self.assertEqual(proc.returncode, 1, proc.stderr)
        report = json.loads(proc.stdout)
        self.assertEqual(report["verdict"], "fail")
        loose = [row for row in report["findings"] if row["code"] == "threshold_looser_than_gate"]
        self.assertEqual(
            sorted(row["details"]["field"] for row in loose),
            sorted(["min_success_rate", "max_p95_latency_ms", "max_mean_cost_usd", "max_success_rate_drop", "max_p95_latency_regression_ratio", "max_mean_cost_regression_ratio"]),
        )
        by_field = {row["details"]["field"]: row["details"] for row in loose}
        self.assertEqual(by_field["min_success_rate"]["declared"], 0.0)
        self.assertEqual(by_field["min_success_rate"]["gate_limit"], 0.8)

    def test_candidate_may_declare_stricter_thresholds(self) -> None:
        baseline = _artifact("baseline")
        candidate = _artifact("candidate")
        candidate.document["thresholds"]["min_success_rate"] = 0.9
        candidate.document["thresholds"]["max_p95_latency_ms"] = 4_000

        proc = self._run(candidate, baseline)

        self.assertNotIn("threshold_looser_than_gate", proc.stdout)


if __name__ == "__main__":
    unittest.main()
