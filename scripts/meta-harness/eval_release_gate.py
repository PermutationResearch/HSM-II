#!/usr/bin/env python3
"""Deterministic fixed-budget release gate for Company OS eval matrices.

This command is deliberately a pure artifact validator. Company OS
``validation_broker`` remains responsible for claims, proof reuse, receipts,
and promotion authority.
"""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import math
import re
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator, FormatChecker

SCHEMA_VERSION = "hsm.eval_release_matrix.v1"
SURFACES = ("empty", "deferred", "full")
MODEL_TIERS = ("hosted", "local", "mid_tier")
COMPACTION_ROUNDS = (1, 5)
MIN_SAMPLES = 5
# The gate's own pass marks. A candidate may declare a stricter value, never a looser one.
# ("min" fields must be at least the limit; "max" fields at most the limit.)
GATE_THRESHOLD_LIMITS: dict[str, tuple[str, float]] = {
    "min_success_rate": ("min", 0.8),
    "max_p95_latency_ms": ("max", 5_000.0),
    "max_mean_cost_usd": ("max", 0.05),
    "max_success_rate_drop": ("max", 0.05),
    "max_p95_latency_regression_ratio": ("max", 0.2),
    "max_mean_cost_regression_ratio": ("max", 0.2),
}
SHA256_RE = re.compile(r"^[a-f0-9]{64}$")
GIT_COMMIT_RE = re.compile(r"^[a-f0-9]{40,64}$")
@dataclass(frozen=True)
class CellMetrics:
    success_rate: float
    mean_cost_usd: float
    p50_latency_ms: float
    p95_latency_ms: float
    mean_provider_attempts: float
    mean_tool_calls: float
    mean_input_tokens: float
    mean_output_tokens: float

    def as_dict(self) -> dict[str, float]:
        return {
            "success_rate": round(self.success_rate, 6),
            "mean_cost_usd": round(self.mean_cost_usd, 8),
            "p50_latency_ms": round(self.p50_latency_ms, 3),
            "p95_latency_ms": round(self.p95_latency_ms, 3),
            "mean_provider_attempts": round(self.mean_provider_attempts, 3),
            "mean_tool_calls": round(self.mean_tool_calls, 3),
            "mean_input_tokens": round(self.mean_input_tokens, 3),
            "mean_output_tokens": round(self.mean_output_tokens, 3),
        }


class GateEvaluation:
    def __init__(self) -> None:
        self.findings: list[dict[str, Any]] = []

    def add(self, code: str, message: str, **details: Any) -> None:
        self.findings.append({"code": code, "message": message, "details": details})


class ArtifactBundle:
    """Loads digest-bound JSON artifacts relative to one matrix bundle."""

    def __init__(self, root: Path, evaluation: GateEvaluation, label: str) -> None:
        self.root = root.resolve()
        self.evaluation = evaluation
        self.label = label
        self.used_paths: dict[str, set[str]] = {
            "sample_result": set(),
            "cost_evidence": set(),
        }

    def load_json(
        self,
        reference: Any,
        kind: str,
        *,
        cell: str,
        sample_id: Any,
    ) -> Any | None:
        if not isinstance(reference, dict):
            self.evaluation.add(
                f"{kind}_artifact_missing",
                f"{self.label} sample requires a digest-bound {kind.replace('_', ' ')} artifact",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
            )
            return None
        path_value = reference.get("path")
        expected_digest = reference.get("sha256")
        if not isinstance(path_value, str) or not path_value.strip():
            self.evaluation.add(
                f"{kind}_artifact_ref_invalid",
                f"{self.label} {kind.replace('_', ' ')} path must not be blank",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
            )
            return None
        relative = Path(path_value)
        if relative.is_absolute() or ".." in relative.parts:
            self.evaluation.add(
                f"{kind}_artifact_path_invalid",
                f"{self.label} {kind.replace('_', ' ')} path must stay inside its matrix bundle",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
            )
            return None
        if not isinstance(expected_digest, str) or not SHA256_RE.fullmatch(expected_digest):
            self.evaluation.add(
                f"{kind}_artifact_ref_invalid",
                f"{self.label} {kind.replace('_', ' ')} reference requires a lowercase SHA-256",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
            )
            return None
        normalized = relative.as_posix()
        if normalized in self.used_paths[kind]:
            self.evaluation.add(
                f"{kind}_artifact_reused",
                f"{self.label} {kind.replace('_', ' ')} artifacts must be sample-unique",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
            )
            return None
        self.used_paths[kind].add(normalized)

        target = self.root / relative
        current = self.root
        try:
            for part in relative.parts:
                current = current / part
                if current.is_symlink():
                    self.evaluation.add(
                        f"{kind}_artifact_symlink_refused",
                        f"{self.label} {kind.replace('_', ' ')} artifact path must not contain symlinks",
                        artifact=self.label,
                        cell=cell,
                        sample_id=sample_id,
                        path=path_value,
                    )
                    return None
            raw = target.read_bytes()
        except OSError as error:
            self.evaluation.add(
                f"{kind}_artifact_read_failed",
                f"{self.label} {kind.replace('_', ' ')} artifact could not be read",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
                error=str(error),
            )
            return None
        actual_digest = hashlib.sha256(raw).hexdigest()
        if actual_digest != expected_digest:
            self.evaluation.add(
                f"{kind}_artifact_digest_mismatch",
                f"{self.label} {kind.replace('_', ' ')} artifact bytes do not match the declared digest",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
                expected=expected_digest,
                actual=actual_digest,
            )
            return None
        try:
            return json.loads(raw)
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            self.evaluation.add(
                f"{kind}_artifact_json_invalid",
                f"{self.label} {kind.replace('_', ' ')} artifact must be valid UTF-8 JSON",
                artifact=self.label,
                cell=cell,
                sample_id=sample_id,
                path=path_value,
                error=str(error),
            )
            return None


def _is_number(value: Any) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def _positive_number(value: Any) -> bool:
    return _is_number(value) and value > 0


def _nonnegative_number(value: Any) -> bool:
    return _is_number(value) and value >= 0


def _nonnegative_float(value: Any) -> float | None:
    return float(value) if _nonnegative_number(value) else None


def _effective_threshold(thresholds: dict[str, Any], field: str) -> float:
    """The stricter of the candidate's declared value and the gate's own limit."""
    kind, limit = GATE_THRESHOLD_LIMITS[field]
    declared = _nonnegative_float(thresholds.get(field))
    if declared is None:
        return limit
    return max(declared, limit) if kind == "min" else min(declared, limit)


def _nearest_rank(values: list[float], percentile: float) -> float:
    ordered = sorted(values)
    index = max(0, math.ceil(percentile * len(ordered)) - 1)
    return ordered[index]


def _mean(samples: list[dict[str, Any]], key: str) -> float:
    return sum(float(sample[key]) for sample in samples) / len(samples)


def _cell_key(cell: dict[str, Any]) -> tuple[Any, Any, Any]:
    return (cell.get("surface"), cell.get("model_tier"), cell.get("compaction_rounds"))


def _key_label(key: tuple[Any, Any, Any]) -> str:
    return f"{key[0]}|{key[1]}|{key[2]}"


def _validate_top_level(document: Any, evaluation: GateEvaluation, label: str) -> bool:
    if not isinstance(document, dict):
        evaluation.add("artifact_not_object", f"{label} artifact must be a JSON object", artifact=label)
        return False
    if document.get("schema_version") != SCHEMA_VERSION:
        evaluation.add(
            "artifact_schema_unsupported",
            f"{label} artifact schema is unsupported",
            artifact=label,
            expected=SCHEMA_VERSION,
            actual=document.get("schema_version"),
        )
    if not isinstance(document.get("candidate_id"), str) or not document["candidate_id"].strip():
        evaluation.add("candidate_id_missing", f"{label} candidate_id must not be blank", artifact=label)
    if not isinstance(document.get("generated_at"), str) or not document["generated_at"].strip():
        evaluation.add("generated_at_missing", f"{label} generated_at must not be blank", artifact=label)

    provenance = document.get("provenance")
    if not isinstance(provenance, dict):
        evaluation.add("provenance_missing", f"{label} provenance must be an object", artifact=label)
    else:
        commit = provenance.get("git_commit")
        if not isinstance(commit, str) or not GIT_COMMIT_RE.fullmatch(commit):
            evaluation.add("git_commit_invalid", f"{label} git_commit must be a lowercase commit digest", artifact=label)
        for field in ("harness_digest", "task_pack_digest"):
            value = provenance.get(field)
            if not isinstance(value, str) or not SHA256_RE.fullmatch(value):
                evaluation.add("provenance_digest_invalid", f"{label} {field} must be lowercase SHA-256", artifact=label, field=field)
        if not isinstance(provenance.get("runner_version"), str) or not provenance["runner_version"].strip():
            evaluation.add("runner_version_missing", f"{label} runner_version must not be blank", artifact=label)

    matrix = document.get("matrix")
    if not isinstance(matrix, dict):
        evaluation.add("matrix_contract_missing", f"{label} matrix contract must be an object", artifact=label)
    else:
        expected_dimensions = {
            "surfaces": list(SURFACES),
            "model_tiers": list(MODEL_TIERS),
            "compaction_rounds": list(COMPACTION_ROUNDS),
        }
        for field, expected in expected_dimensions.items():
            if matrix.get(field) != expected:
                evaluation.add(
                    "matrix_dimension_invalid",
                    f"{label} matrix dimension {field} must match the release contract",
                    artifact=label,
                    field=field,
                    expected=expected,
                    actual=matrix.get(field),
                )
        minimum = matrix.get("min_samples_per_cell")
        if not isinstance(minimum, int) or isinstance(minimum, bool) or minimum < MIN_SAMPLES:
            evaluation.add(
                "sample_minimum_too_low",
                f"{label} requires at least {MIN_SAMPLES} samples per cell",
                artifact=label,
                actual=minimum,
            )

    budget = document.get("fixed_budget")
    if not isinstance(budget, dict):
        evaluation.add("fixed_budget_missing", f"{label} fixed_budget must be an object", artifact=label)
    else:
        for field in (
            "max_provider_attempts",
            "max_tool_calls",
            "max_input_tokens",
            "max_output_tokens",
            "max_wall_time_ms",
        ):
            if not _positive_number(budget.get(field)):
                evaluation.add("fixed_budget_invalid", f"{label} budget field must be positive", artifact=label, field=field)
        if not _nonnegative_number(budget.get("max_spend_usd")):
            evaluation.add("fixed_budget_invalid", f"{label} max_spend_usd must be nonnegative", artifact=label, field="max_spend_usd")
    return True


def _validate_json_schema(
    document: Any,
    schema: dict[str, Any],
    evaluation: GateEvaluation,
    label: str,
    *,
    schema_version: str = SCHEMA_VERSION,
    finding_code: str = "artifact_schema_invalid",
) -> None:
    validator = Draft202012Validator(schema, format_checker=FormatChecker())
    for error in sorted(validator.iter_errors(document), key=lambda item: list(item.absolute_path)):
        path = ".".join(str(part) for part in error.absolute_path) or "$"
        evaluation.add(
            finding_code,
            f"{label} artifact does not satisfy {schema_version}",
            artifact=label,
            path=path,
            validation=error.validator,
            problem=error.message,
        )


def _validate_thresholds(document: dict[str, Any], evaluation: GateEvaluation) -> dict[str, float] | None:
    thresholds = document.get("thresholds")
    if not isinstance(thresholds, dict):
        evaluation.add("thresholds_missing", "candidate thresholds must be an object")
        return None
    ranged = (
        "min_success_rate",
        "max_success_rate_drop",
        "max_p95_latency_regression_ratio",
        "max_mean_cost_regression_ratio",
    )
    for field in ranged:
        value = thresholds.get(field)
        numeric_value = _nonnegative_float(value)
        if numeric_value is None or numeric_value > 1:
            evaluation.add("threshold_invalid", "threshold must be between 0 and 1", field=field, actual=value)
    for field in ("max_p95_latency_ms", "max_mean_cost_usd"):
        value = thresholds.get(field)
        if not _positive_number(value):
            evaluation.add("threshold_invalid", "threshold must be positive", field=field, actual=value)
    for field, (kind, limit) in GATE_THRESHOLD_LIMITS.items():
        declared = _nonnegative_float(thresholds.get(field))
        if declared is not None and _effective_threshold(thresholds, field) != declared:
            evaluation.add(
                "threshold_looser_than_gate",
                "candidate declares a looser threshold than the gate's own limit",
                field=field,
                declared=declared,
                gate_limit=limit,
                bound=kind,
            )
    return thresholds


def _validate_sample(
    sample: Any,
    key: tuple[Any, Any, Any],
    cell: dict[str, Any],
    matrix_provenance: Any,
    budget: dict[str, Any],
    evaluation: GateEvaluation,
    label: str,
    runtime_mode: Any,
    bundle: ArtifactBundle,
    result_schema: dict[str, Any],
    cost_schema: dict[str, Any],
) -> dict[str, Any] | None:
    if not isinstance(sample, dict):
        evaluation.add("sample_invalid", f"{label} sample must be an object", cell=_key_label(key))
        return None
    sample_id = sample.get("sample_id")
    if not isinstance(sample_id, str) or not sample_id.strip():
        evaluation.add("sample_id_missing", f"{label} sample_id must not be blank", cell=_key_label(key))
    result = bundle.load_json(
        sample.get("result_artifact"),
        "sample_result",
        cell=_key_label(key),
        sample_id=sample_id,
    )
    if result is None:
        return None
    before_schema = len(evaluation.findings)
    _validate_json_schema(
        result,
        result_schema,
        evaluation,
        f"{label} sample result",
        schema_version="hsm.eval_sample_result.v1",
        finding_code="sample_result_artifact_schema_invalid",
    )
    if len(evaluation.findings) != before_schema or not isinstance(result, dict):
        return None

    expected_bindings = {
        "sample_id": sample_id,
        "surface": key[0],
        "model_tier": key[1],
        "compaction_rounds": key[2],
        "provider": cell.get("provider"),
        "model": cell.get("model"),
        "model_config_digest": cell.get("model_config_digest"),
        "provenance": matrix_provenance,
    }
    if runtime_mode is not None:
        expected_bindings["runtime_mode"] = runtime_mode
    valid = True
    for field, expected in expected_bindings.items():
        if result.get(field) != expected:
            evaluation.add(
                "sample_result_binding_mismatch",
                f"{label} sample result is not bound to its matrix context",
                artifact=label,
                cell=_key_label(key),
                sample_id=sample_id,
                field=field,
                expected=expected,
                actual=result.get(field),
            )
            valid = False

    started_at_ms = result["started_at_ms"]
    completed_at_ms = result["completed_at_ms"]
    if completed_at_ms < started_at_ms:
        evaluation.add(
            "sample_timing_invalid",
            f"{label} sample completion precedes its start",
            artifact=label,
            cell=_key_label(key),
            sample_id=sample_id,
        )
        valid = False

    events = result["events"]
    event_ids: set[tuple[str, str]] = set()
    for event in events:
        identity_field = "attempt_id" if event["kind"] == "provider_attempt" else "call_id" if event["kind"] == "tool_call" else None
        if identity_field is not None:
            identity = (event["kind"], event[identity_field])
            if identity in event_ids:
                evaluation.add(
                    "sample_event_id_duplicate",
                    f"{label} sample event identities must be unique",
                    artifact=label,
                    cell=_key_label(key),
                    sample_id=sample_id,
                    kind=event["kind"],
                    event_id=event[identity_field],
                )
                valid = False
            event_ids.add(identity)
    compaction_rounds = [event["round"] for event in events if event["kind"] == "compaction"]
    if compaction_rounds != list(range(1, key[2] + 1)):
        evaluation.add(
            "compaction_rounds_mismatch",
            f"{label} sample result does not contain the required ordered compaction rounds",
            artifact=label,
            cell=_key_label(key),
            sample_id=sample_id,
            expected=list(range(1, key[2] + 1)),
            actual=compaction_rounds,
        )
        valid = False

    cost_evidence = bundle.load_json(
        result.get("cost_evidence_artifact"),
        "cost_evidence",
        cell=_key_label(key),
        sample_id=sample_id,
    )
    if cost_evidence is None:
        return None
    before_schema = len(evaluation.findings)
    _validate_json_schema(
        cost_evidence,
        cost_schema,
        evaluation,
        f"{label} cost evidence",
        schema_version="hsm.eval_cost_evidence.v1",
        finding_code="cost_evidence_artifact_schema_invalid",
    )
    if len(evaluation.findings) != before_schema or not isinstance(cost_evidence, dict):
        return None
    if cost_evidence.get("sample_id") != sample_id:
        evaluation.add(
            "cost_evidence_binding_mismatch",
            f"{label} cost evidence is not bound to its sample",
            artifact=label,
            cell=_key_label(key),
            sample_id=sample_id,
            actual=cost_evidence.get("sample_id"),
        )
        valid = False

    derived = {
        "success": result["outcome"] == "success",
        "provider_attempts": sum(event["kind"] == "provider_attempt" for event in events),
        "tool_calls": sum(event["kind"] == "tool_call" for event in events),
        "input_tokens": sum(event["input_tokens"] for event in events if event["kind"] == "usage"),
        "output_tokens": sum(event["output_tokens"] for event in events if event["kind"] == "usage"),
        "cost_usd": sum(float(item["amount_usd"]) for item in cost_evidence["line_items"]),
        "latency_ms": completed_at_ms - started_at_ms,
    }
    comparisons = (
        ("provider_attempts", "max_provider_attempts"),
        ("tool_calls", "max_tool_calls"),
        ("input_tokens", "max_input_tokens"),
        ("output_tokens", "max_output_tokens"),
        ("cost_usd", "max_spend_usd"),
        ("latency_ms", "max_wall_time_ms"),
    )
    for field, limit_field in comparisons:
        raw_limit = budget.get(limit_field)
        limit = _nonnegative_float(raw_limit)
        if limit is not None and float(derived[field]) > limit:
            evaluation.add(
                "fixed_budget_exceeded",
                f"{label} sample exceeded its fixed budget",
                cell=_key_label(key),
                sample_id=sample_id,
                metric=field,
                actual=derived[field],
                limit=raw_limit,
            )
    return derived if valid else None


def _validate_cells(
    document: dict[str, Any],
    evaluation: GateEvaluation,
    label: str,
    enforce_thresholds: bool,
    bundle: ArtifactBundle,
    result_schema: dict[str, Any],
    cost_schema: dict[str, Any],
) -> dict[tuple[Any, Any, Any], tuple[dict[str, Any], CellMetrics]]:
    cells = document.get("cells")
    if not isinstance(cells, list):
        evaluation.add("cells_missing", f"{label} cells must be an array", artifact=label)
        return {}
    expected = set(itertools.product(SURFACES, MODEL_TIERS, COMPACTION_ROUNDS))
    seen: dict[tuple[Any, Any, Any], dict[str, Any]] = {}
    for cell in cells:
        if not isinstance(cell, dict):
            evaluation.add("matrix_cell_invalid", f"{label} matrix cell must be an object", artifact=label)
            continue
        key = _cell_key(cell)
        if key not in expected:
            evaluation.add("matrix_cell_unexpected", f"{label} contains an unexpected matrix cell", artifact=label, cell=_key_label(key))
            continue
        if key in seen:
            evaluation.add("matrix_cell_duplicate", f"{label} contains a duplicate matrix cell", artifact=label, cell=_key_label(key))
            continue
        seen[key] = cell

    for key in sorted(expected - set(seen), key=str):
        evaluation.add("matrix_cell_missing", f"{label} is missing a required matrix cell", artifact=label, cell=_key_label(key))

    raw_budget = document.get("fixed_budget")
    budget = raw_budget if isinstance(raw_budget, dict) else {}
    raw_matrix = document.get("matrix")
    minimum = raw_matrix.get("min_samples_per_cell", MIN_SAMPLES) if isinstance(raw_matrix, dict) else MIN_SAMPLES
    minimum = minimum if isinstance(minimum, int) and not isinstance(minimum, bool) else MIN_SAMPLES
    raw_thresholds = document.get("thresholds")
    thresholds = raw_thresholds if isinstance(raw_thresholds, dict) else {}
    measured: dict[tuple[Any, Any, Any], tuple[dict[str, Any], CellMetrics]] = {}
    globally_seen_sample_ids: set[str] = set()
    for key, cell in seen.items():
        for field in ("provider", "model"):
            if not isinstance(cell.get(field), str) or not cell[field].strip():
                evaluation.add("model_identity_missing", f"{label} cell model identity must not be blank", artifact=label, cell=_key_label(key), field=field)
        digest = cell.get("model_config_digest")
        if not isinstance(digest, str) or not SHA256_RE.fullmatch(digest):
            evaluation.add("model_config_digest_invalid", f"{label} cell requires a lowercase SHA-256 model config digest", artifact=label, cell=_key_label(key))
        samples = cell.get("samples")
        if not isinstance(samples, list):
            evaluation.add("samples_missing", f"{label} cell samples must be an array", artifact=label, cell=_key_label(key))
            continue
        if len(samples) < minimum:
            evaluation.add("sample_size_insufficient", f"{label} cell has insufficient samples", artifact=label, cell=_key_label(key), minimum=minimum, actual=len(samples))
        sample_ids: set[str] = set()
        derived_samples: list[dict[str, Any]] = []
        for sample in samples:
            derived = _validate_sample(
                sample,
                key,
                cell,
                document.get("provenance"),
                budget,
                evaluation,
                label,
                document.get("runtime_mode"),
                bundle,
                result_schema,
                cost_schema,
            )
            if derived is not None:
                derived_samples.append(derived)
            if isinstance(sample, dict) and isinstance(sample.get("sample_id"), str):
                sample_id = sample["sample_id"]
                if sample_id in sample_ids or sample_id in globally_seen_sample_ids:
                    evaluation.add("sample_id_duplicate", f"{label} sample_id must be artifact-unique", artifact=label, cell=_key_label(key), sample_id=sample_id)
                sample_ids.add(sample_id)
                globally_seen_sample_ids.add(sample_id)
        if not samples or len(derived_samples) != len(samples):
            continue
        latencies = [float(sample["latency_ms"]) for sample in derived_samples]
        metrics = CellMetrics(
            success_rate=sum(1 for sample in derived_samples if sample["success"] is True) / len(derived_samples),
            mean_cost_usd=_mean(derived_samples, "cost_usd"),
            p50_latency_ms=_nearest_rank(latencies, 0.50),
            p95_latency_ms=_nearest_rank(latencies, 0.95),
            mean_provider_attempts=_mean(derived_samples, "provider_attempts"),
            mean_tool_calls=_mean(derived_samples, "tool_calls"),
            mean_input_tokens=_mean(derived_samples, "input_tokens"),
            mean_output_tokens=_mean(derived_samples, "output_tokens"),
        )
        measured[key] = (cell, metrics)
        if enforce_thresholds:
            min_success_rate = _effective_threshold(thresholds, "min_success_rate")
            if metrics.success_rate < min_success_rate:
                evaluation.add("success_rate_below_gate", "candidate cell success rate is below the release threshold", cell=_key_label(key), actual=metrics.success_rate, minimum=min_success_rate)
            max_p95_latency_ms = _effective_threshold(thresholds, "max_p95_latency_ms")
            if metrics.p95_latency_ms > max_p95_latency_ms:
                evaluation.add("latency_over_gate", "candidate cell p95 latency exceeds the release threshold", cell=_key_label(key), actual=metrics.p95_latency_ms, maximum=max_p95_latency_ms)
            max_mean_cost_usd = _effective_threshold(thresholds, "max_mean_cost_usd")
            if metrics.mean_cost_usd > max_mean_cost_usd:
                evaluation.add("cost_over_gate", "candidate cell mean cost exceeds the release threshold", cell=_key_label(key), actual=metrics.mean_cost_usd, maximum=max_mean_cost_usd)
    return measured


def evaluate(
    candidate: Any,
    baseline: Any,
    schema: dict[str, Any],
    result_schema: dict[str, Any],
    cost_schema: dict[str, Any],
    candidate_root: Path,
    baseline_root: Path,
    candidate_artifact_digest: str,
    baseline_artifact_digest: str,
) -> dict[str, Any]:
    evaluation = GateEvaluation()
    _validate_json_schema(candidate, schema, evaluation, "candidate")
    _validate_json_schema(baseline, schema, evaluation, "baseline")
    candidate_ok = _validate_top_level(candidate, evaluation, "candidate")
    baseline_ok = _validate_top_level(baseline, evaluation, "baseline")
    if not candidate_ok or not baseline_ok:
        return _report(candidate, evaluation, {}, candidate_artifact_digest=candidate_artifact_digest)
    assert isinstance(candidate, dict) and isinstance(baseline, dict)
    thresholds = _validate_thresholds(candidate, evaluation)

    declared_baseline_digest = candidate.get("baseline_artifact_sha256")
    if declared_baseline_digest != baseline_artifact_digest:
        evaluation.add(
            "baseline_digest_mismatch",
            "candidate is not bound to the supplied baseline artifact",
            expected=declared_baseline_digest,
            actual=baseline_artifact_digest,
        )
    if candidate.get("candidate_id") == baseline.get("candidate_id"):
        evaluation.add("candidate_baseline_identity_equal", "candidate_id must differ from baseline candidate_id")
    for field in ("matrix", "fixed_budget"):
        if candidate.get(field) != baseline.get(field):
            evaluation.add("benchmark_contract_drift", "candidate and baseline must use the same benchmark contract", field=field)
    candidate_provenance = candidate.get("provenance", {})
    baseline_provenance = baseline.get("provenance", {})
    if isinstance(candidate_provenance, dict) and isinstance(baseline_provenance, dict):
        if candidate_provenance.get("task_pack_digest") != baseline_provenance.get("task_pack_digest"):
            evaluation.add("task_pack_drift", "candidate and baseline task-pack digests must match")

    candidate_cells = _validate_cells(
        candidate,
        evaluation,
        "candidate",
        enforce_thresholds=True,
        bundle=ArtifactBundle(candidate_root, evaluation, "candidate"),
        result_schema=result_schema,
        cost_schema=cost_schema,
    )
    baseline_cells = _validate_cells(
        baseline,
        evaluation,
        "baseline",
        enforce_thresholds=False,
        bundle=ArtifactBundle(baseline_root, evaluation, "baseline"),
        result_schema=result_schema,
        cost_schema=cost_schema,
    )
    if thresholds is not None:
        for key in sorted(set(candidate_cells) & set(baseline_cells), key=str):
            candidate_cell, current = candidate_cells[key]
            baseline_cell, previous = baseline_cells[key]
            for field in ("provider", "model", "model_config_digest"):
                if candidate_cell.get(field) != baseline_cell.get(field):
                    evaluation.add("model_identity_drift", "candidate and baseline cells must use the same model identity", cell=_key_label(key), field=field)
            success_drop = previous.success_rate - current.success_rate
            max_success_drop = _effective_threshold(thresholds, "max_success_rate_drop")
            if success_drop > max_success_drop:
                evaluation.add("success_rate_regression", "candidate success rate regressed beyond tolerance", cell=_key_label(key), baseline=previous.success_rate, candidate=current.success_rate, maximum_drop=max_success_drop)
            latency_ratio = (current.p95_latency_ms - previous.p95_latency_ms) / previous.p95_latency_ms if previous.p95_latency_ms > 0 else (math.inf if current.p95_latency_ms > 0 else 0.0)
            max_latency_ratio = _effective_threshold(thresholds, "max_p95_latency_regression_ratio")
            if latency_ratio > max_latency_ratio:
                evaluation.add("latency_regression", "candidate p95 latency regressed beyond tolerance", cell=_key_label(key), baseline=previous.p95_latency_ms, candidate=current.p95_latency_ms, regression_ratio=latency_ratio, maximum_ratio=max_latency_ratio)
            cost_ratio = (current.mean_cost_usd - previous.mean_cost_usd) / previous.mean_cost_usd if previous.mean_cost_usd > 0 else (math.inf if current.mean_cost_usd > 0 else 0.0)
            max_cost_ratio = _effective_threshold(thresholds, "max_mean_cost_regression_ratio")
            if cost_ratio > max_cost_ratio:
                evaluation.add("cost_regression", "candidate mean cost regressed beyond tolerance", cell=_key_label(key), baseline=previous.mean_cost_usd, candidate=current.mean_cost_usd, regression_ratio=cost_ratio, maximum_ratio=max_cost_ratio)

    metrics = {key_label: metrics.as_dict() for key, (_, metrics) in candidate_cells.items() if (key_label := _key_label(key))}
    return _report(
        candidate,
        evaluation,
        metrics,
        baseline_artifact_digest,
        candidate_artifact_digest,
    )


def _report(
    candidate: Any,
    evaluation: GateEvaluation,
    metrics: dict[str, Any],
    baseline_digest: str | None = None,
    candidate_artifact_digest: str | None = None,
) -> dict[str, Any]:
    candidate_id = candidate.get("candidate_id") if isinstance(candidate, dict) else None
    return {
        "schema_version": "hsm.eval_release_gate_report.v1",
        "verdict": "pass" if not evaluation.findings else "fail",
        "candidate_id": candidate_id,
        "candidate_artifact_sha256": candidate_artifact_digest,
        "baseline_artifact_sha256": baseline_digest,
        "matrix_cell_count": len(metrics),
        "findings": evaluation.findings,
        "metrics": dict(sorted(metrics.items())),
    }


def _load(path: Path) -> tuple[Any, str]:
    raw = path.read_bytes()
    return json.loads(raw), hashlib.sha256(raw).hexdigest()


def main() -> int:
    parser = argparse.ArgumentParser(description="Validate a fixed-budget Company OS eval release matrix")
    parser.add_argument("--candidate", type=Path, required=True, help="candidate matrix artifact")
    parser.add_argument("--baseline", type=Path, required=True, help="baseline matrix artifact")
    parser.add_argument("--json", action="store_true", help="emit the structured report as JSON")
    args = parser.parse_args()
    try:
        candidate, candidate_digest = _load(args.candidate)
        baseline, baseline_digest = _load(args.baseline)
        schema_root = Path(__file__).resolve().parents[2] / "schemas"
        schema, _ = _load(schema_root / "eval_release_matrix.v1.json")
        result_schema, _ = _load(schema_root / "eval_sample_result.v1.json")
        cost_schema, _ = _load(schema_root / "eval_cost_evidence.v1.json")
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        print(json.dumps({"schema_version": "hsm.eval_release_gate_report.v1", "verdict": "error", "error": "artifact_read_failed", "message": str(error)}), file=sys.stdout if args.json else sys.stderr)
        return 2
    report = evaluate(
        candidate,
        baseline,
        schema,
        result_schema,
        cost_schema,
        args.candidate.parent,
        args.baseline.parent,
        candidate_digest,
        baseline_digest,
    )
    if args.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        print(f"eval release gate: {report['verdict']} ({len(report['findings'])} findings)")
        for finding in report["findings"]:
            print(f"- {finding['code']}: {finding['message']}")
    return 0 if report["verdict"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
