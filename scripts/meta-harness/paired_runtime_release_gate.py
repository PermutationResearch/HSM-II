#!/usr/bin/env python3
"""Fail-closed paired release gate for speech-to-speech and cascaded voices."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import sys
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator, FormatChecker

SCHEMA_VERSION = "hsm.paired_runtime_release_bundle.v1"
MATRIX_SCHEMA_VERSION = "hsm.company_os.voice_eval_matrix.v1"
RUNTIMES = ("speech_to_speech", "cascaded")
SHA256_RE = re.compile(r"^[a-f0-9]{64}$")
# The gate's own pass marks. A candidate matrix may declare a stricter value, never a looser one.
THRESHOLD_LIMITS: dict[str, tuple[str, float]] = {
    "minimum_score": ("min", 0.7),
    "minimum_deterministic_score": ("min", 1.0),
    "minimum_judge_score": ("min", 0.7),
    "maximum_score_drop": ("max", 0.05),
}


def load_json(path: Path) -> tuple[Any, bytes]:
    raw = path.read_bytes()
    return json.loads(raw), raw


def effective_thresholds(declared: Any, label: str, findings: list[str]) -> dict[str, float]:
    """The stricter of each declared threshold and the gate's own limit; a looser declaration is a finding."""
    declared = declared if isinstance(declared, dict) else {}
    effective: dict[str, float] = {}
    for field, (kind, limit) in THRESHOLD_LIMITS.items():
        value = float(declared.get(field, limit))
        looser = not math.isfinite(value) or (value < limit if kind == "min" else value > limit)
        if looser:
            findings.append(f"{label}: {field} declared as {value} is looser than the gate's own {'floor' if kind == 'min' else 'ceiling'} of {limit}")
        effective[field] = limit if looser else value
    return effective


def digest(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def same_evidence(left: Any, right: Any) -> bool:
    """Compare JSON evidence without treating booleans as numeric scores."""
    if isinstance(left, bool) or isinstance(right, bool):
        return isinstance(left, bool) and isinstance(right, bool) and left == right
    if isinstance(left, (int, float)) and isinstance(right, (int, float)):
        return (not isinstance(left, float) or math.isfinite(left)) and (not isinstance(right, float) or math.isfinite(right)) and left == right
    if type(left) is not type(right):
        return False
    if isinstance(left, list):
        return len(left) == len(right) and all(same_evidence(a, b) for a, b in zip(left, right))
    if isinstance(left, dict):
        return left.keys() == right.keys() and all(same_evidence(left[key], right[key]) for key in left)
    return left == right


def safe_artifact(root: Path, reference: Any, label: str) -> tuple[Any | None, str | None]:
    if not isinstance(reference, dict):
        return None, f"{label}: artifact reference is missing"
    relative = reference.get("path")
    expected = reference.get("sha256")
    if not isinstance(relative, str) or not relative.strip():
        return None, f"{label}: artifact path is missing"
    path = Path(relative)
    if path.is_absolute() or ".." in path.parts:
        return None, f"{label}: artifact path must stay inside its bundle directory"
    if not isinstance(expected, str) or not SHA256_RE.fullmatch(expected):
        return None, f"{label}: artifact digest must be lowercase SHA-256"
    target = root / path
    cursor = root
    try:
        for part in path.parts:
            cursor = cursor / part
            if cursor.is_symlink():
                return None, f"{label}: symlink artifacts are refused"
        raw = target.read_bytes()
        value = json.loads(raw)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as error:
        return None, f"{label}: artifact could not be read: {error}"
    actual = digest(raw)
    if actual != expected:
        return None, f"{label}: digest mismatch (expected {expected}, got {actual})"
    return value, None


def safe_file_digest(root: Path, reference: Any, label: str) -> tuple[str | None, str | None]:
    if not isinstance(reference, dict):
        return None, f"{label}: artifact reference is missing"
    relative = reference.get("path")
    expected = reference.get("sha256")
    if not isinstance(relative, str) or not relative.strip():
        return None, f"{label}: artifact path is missing"
    path = Path(relative)
    if path.is_absolute() or ".." in path.parts:
        return None, f"{label}: artifact path must stay inside its bundle directory"
    if not isinstance(expected, str) or not SHA256_RE.fullmatch(expected):
        return None, f"{label}: artifact digest must be lowercase SHA-256"
    cursor = root
    try:
        for part in path.parts:
            cursor = cursor / part
            if cursor.is_symlink():
                return None, f"{label}: symlink artifacts are refused"
        actual = digest((root / path).read_bytes())
    except OSError as error:
        return None, f"{label}: artifact could not be read: {error}"
    if actual != expected:
        return None, f"{label}: digest mismatch (expected {expected}, got {actual})"
    return actual, None


def read_trace_events(root: Path, reference: Any) -> list[dict[str, Any]]:
    """Read an already digest-checked JSON/NDJSON trace into structured events."""
    if not isinstance(reference, dict) or not isinstance(reference.get("path"), str):
        return []
    raw = (root / reference["path"]).read_bytes()
    try:
        value = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError):
        value = []
        for line in raw.splitlines():
            try:
                parsed = json.loads(line)
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            if isinstance(parsed, dict):
                value.append(parsed)
    if isinstance(value, dict):
        value = value.get("trace") if isinstance(value.get("trace"), list) else [value]
    return [row for row in value if isinstance(row, dict)] if isinstance(value, list) else []


def bundle_findings(value: Any, label: str, schema: dict[str, Any]) -> list[str]:
    if not isinstance(value, dict):
        return [f"{label}: bundle must be a JSON object"]
    errors = [
        f"{label}: schema violation at {list(error.absolute_path)}: {error.message}"
        for error in Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(value)
    ]
    if value.get("schema_version") != SCHEMA_VERSION:
        errors.append(f"{label}: unsupported schema_version")
    expected_role = "candidate" if label == "candidate" else "baseline"
    if value.get("bundle_role") != expected_role:
        errors.append(f"{label}: bundle_role must be {expected_role!r}")
    runtimes = value.get("runtimes")
    if not isinstance(runtimes, dict) or set(runtimes) != set(RUNTIMES):
        errors.append(f"{label}: runtimes must contain exactly {', '.join(RUNTIMES)}")
    return errors


def matrix_findings(matrix: Any, label: str, runtime: str, schema: dict[str, Any]) -> list[str]:
    if not isinstance(matrix, dict):
        return [f"{label}: matrix must be an object"]
    errors = [
        f"{label}: schema violation at {list(error.absolute_path)}: {error.message}"
        for error in Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(matrix)
    ]
    if matrix.get("schema_version") != MATRIX_SCHEMA_VERSION:
        errors.append(f"{label}: expected {MATRIX_SCHEMA_VERSION}")
    if matrix.get("runtime_mode") != runtime:
        errors.append(f"{label}: runtime_mode is not bound to {runtime}")
    return errors


def read_scenarios(matrix: dict[str, Any], root: Path, label: str) -> tuple[dict[str, dict[str, Any]], list[str]]:
    rows = matrix.get("scenarios")
    errors: list[str] = []
    output: dict[str, dict[str, Any]] = {}
    if not isinstance(rows, list):
        return output, [f"{label}: scenarios must be an array"]
    for row in rows:
        if not isinstance(row, dict):
            errors.append(f"{label}: scenario row must be an object")
            continue
        scenario_id = str(row.get("scenario_id", "")).strip()
        if not scenario_id:
            errors.append(f"{label}: scenario_id is required")
            continue
        if scenario_id in output:
            errors.append(f"{label}: duplicate scenario_id {scenario_id!r}")
            continue
        scenario_value, scenario_error = safe_artifact(root, row.get("scenario_artifact"), f"{label}/{scenario_id}/scenario")
        if scenario_error:
            errors.append(scenario_error)
        if row.get("scenario_artifact", {}).get("sha256") != row.get("scenario_sha256"):
            errors.append(f"{label}/{scenario_id}: scenario bytes differ from matrix digest")
        if isinstance(scenario_value, dict) and "audio_fixture" in scenario_value:
            audio_digest, audio_error = safe_file_digest(root, row.get("audio_fixture_artifact"), f"{label}/{scenario_id}/audio")
            if audio_error:
                errors.append(audio_error)
            if audio_digest != row.get("audio_fixture_artifact", {}).get("sha256"):
                errors.append(f"{label}/{scenario_id}: audio fixture digest differs from matrix")
        elif row.get("audio_fixture_artifact") is not None:
            errors.append(f"{label}/{scenario_id}: transcript scenario must not claim an audio fixture")
        result, error = safe_artifact(root, row.get("result_artifact"), f"{label}/{scenario_id}/result")
        if error:
            errors.append(error)
            continue
        if not isinstance(result, dict):
            errors.append(f"{label}/{scenario_id}: result artifact must be an object")
            continue
        if result.get("scenario_id") != scenario_id or result.get("runtime_mode") != matrix.get("runtime_mode"):
            errors.append(f"{label}/{scenario_id}: result artifact scenario/runtime binding mismatch")
        if result.get("scenario_sha256") != row.get("scenario_sha256"):
            errors.append(f"{label}/{scenario_id}: scenario digest differs from result artifact")
        trace_digest, trace_error = safe_file_digest(root, row.get("trace_artifact"), f"{label}/{scenario_id}/trace")
        if trace_error:
            errors.append(trace_error)
        if result.get("trace_sha256") != row.get("trace_sha256") or trace_digest != row.get("trace_sha256"):
            errors.append(f"{label}/{scenario_id}: trace digest differs from result artifact")
        expected_outcome = "success" if result.get("finalized") is True and not result.get("error") else "failure"
        if row.get("outcome") != expected_outcome:
            errors.append(f"{label}/{scenario_id}: outcome contradicts result artifact")
        for field in ("score", "finalized", "tool_calls", "latency_s", "kpi_evidence", "judge_provenance", "active_runtime_policy_digest"):
            if field not in result or not same_evidence(result.get(field), row.get(field)):
                errors.append(f"{label}/{scenario_id}: {field} differs from result artifact")
        active_policy_digest = matrix.get("provenance", {}).get("active_runtime_policy_digest")
        if row.get("active_runtime_policy_digest") != active_policy_digest:
            errors.append(f"{label}/{scenario_id}: result policy differs from observed matrix provenance")
        for field in ("stt_provider", "stt_model"):
            if field in row or field in result:
                if result.get(field) != row.get(field):
                    errors.append(f"{label}/{scenario_id}: {field} differs from result artifact")
        row = dict(row)
        row["_result"] = result
        row["_trace_events"] = read_trace_events(root, row.get("trace_artifact"))
        output[scenario_id] = row
    return output, errors


def evaluate(
    candidate_path: Path,
    baseline_path: Path,
    candidate: Any,
    baseline: Any,
    bundle_schema: dict[str, Any],
    voice_matrix_schema: dict[str, Any],
) -> dict[str, Any]:
    findings = bundle_findings(candidate, "candidate", bundle_schema)
    findings.extend(bundle_findings(baseline, "baseline", bundle_schema))
    if findings:
        return {"schema_version": "hsm.paired_runtime_release_gate_report.v1", "verdict": "fail", "findings": findings, "runtimes": {}}
    if candidate["candidate_id"] == baseline["candidate_id"]:
        findings.append("candidate and baseline bundle identities must differ")
    if candidate["task_pack_digest"] != baseline["task_pack_digest"]:
        findings.append("candidate and baseline must use the same task pack digest")
    if candidate_path.resolve() == baseline_path.resolve():
        findings.append("candidate and baseline bundle paths must differ")
    if findings:
        return {"schema_version": "hsm.paired_runtime_release_gate_report.v1", "verdict": "fail", "candidate_id": candidate["candidate_id"], "findings": findings, "runtimes": {}}

    reports: dict[str, Any] = {}
    matrices: dict[tuple[str, str], dict[str, Any]] = {}
    scenarios: dict[tuple[str, str], dict[str, dict[str, Any]]] = {}
    for runtime in RUNTIMES:
        reports[runtime] = {}
        for side, bundle, bundle_path in (
            ("candidate", candidate, candidate_path),
            ("baseline", baseline, baseline_path),
        ):
            label = f"{side}/{runtime}"
            matrix, error = safe_artifact(
                bundle_path.parent,
                bundle["runtimes"][runtime].get("matrix"),
                label,
            )
            if error:
                reports[runtime][side] = {"verdict": "error", "error": error}
                continue
            errors = matrix_findings(matrix, label, runtime, voice_matrix_schema)
            provenance = matrix.get("provenance") if isinstance(matrix, dict) else None
            if not isinstance(provenance, dict) or provenance.get("task_pack_digest") != bundle["task_pack_digest"]:
                errors.append(f"{label}: matrix task-pack digest differs from its bundle")
            if not isinstance(matrix, dict) or matrix.get("candidate_id") != bundle["candidate_id"]:
                errors.append(f"{label}: matrix candidate_id differs from its bundle")
            if errors:
                reports[runtime][side] = {"verdict": "fail", "findings": errors}
                continue
            matrix_ref = bundle["runtimes"][runtime]["matrix"]
            matrix_parent = bundle_path.parent / Path(matrix_ref["path"]).parent
            row_map, row_errors = read_scenarios(matrix, matrix_parent, label)
            if row_errors:
                reports[runtime][side] = {"verdict": "fail", "findings": row_errors}
                continue
            matrices[(runtime, side)] = matrix
            scenarios[(runtime, side)] = row_map
            reports[runtime][side] = {"verdict": "pass", "scenario_count": len(row_map)}

    policy_digests: dict[str, str] = {}
    for side in ("candidate", "baseline"):
        speech = matrices.get(("speech_to_speech", side))
        cascaded = matrices.get(("cascaded", side))
        if speech is None or cascaded is None:
            findings.append(f"{side}: both voice runtime matrices are required")
            continue
        for field in ("thresholds",):
            if speech.get(field) != cascaded.get(field):
                findings.append(f"{side}: voice runtimes must use the same {field} contract")
        speech_provenance = speech.get("provenance", {})
        cascaded_provenance = cascaded.get("provenance", {})
        for field in ("git_commit", "harness_digest", "task_pack_digest", "runner_version", "active_runtime_policy_digest"):
            if speech_provenance.get(field) != cascaded_provenance.get(field):
                findings.append(f"{side}: voice runtimes must share {field} provenance")
        policy_digest = speech_provenance.get("active_runtime_policy_digest")
        if not isinstance(policy_digest, str) or not re.fullmatch(r"sha256:[a-f0-9]{64}", policy_digest):
            findings.append(f"{side}: observed active runtime policy digest is missing or invalid")
        else:
            policy_digests[side] = policy_digest
        if set(scenarios.get(("speech_to_speech", side), {})) != set(scenarios.get(("cascaded", side), {})):
            findings.append(f"{side}: both runtimes must execute the same scenario ids")
        else:
            for scenario_id, speech_row in scenarios[("speech_to_speech", side)].items():
                cascade_row = scenarios[("cascaded", side)][scenario_id]
                if speech_row.get("scenario_sha256") != cascade_row.get("scenario_sha256"):
                    findings.append(f"{side}/{scenario_id}: both runtimes must use identical scenario bytes")
                speech_audio = speech_row.get("audio_fixture_artifact")
                cascade_audio = cascade_row.get("audio_fixture_artifact")
                if (speech_audio or {}).get("sha256") != (cascade_audio or {}).get("sha256"):
                    findings.append(f"{side}/{scenario_id}: both runtimes must use identical audio fixture bytes")
    if policy_digests.get("candidate") and policy_digests.get("candidate") == policy_digests.get("baseline"):
        findings.append("candidate and baseline executed the same active runtime policy digest")

    comparisons: dict[str, list[dict[str, Any]]] = {}
    for runtime in RUNTIMES:
        candidate_rows = scenarios.get((runtime, "candidate"), {})
        baseline_rows = scenarios.get((runtime, "baseline"), {})
        runtime_findings: list[str] = []
        results: list[dict[str, Any]] = []
        check_clusters: dict[str, set[str]] = {}
        tool_clusters: dict[str, set[str]] = {}

        def cluster(target: dict[str, set[str]], name: str, scenario_id: str) -> None:
            target.setdefault(name, set()).add(scenario_id)

        limits = effective_thresholds(matrices.get((runtime, "candidate"), {}).get("thresholds"), f"{runtime} candidate", findings)
        if set(candidate_rows) != set(baseline_rows):
            runtime_findings.append("candidate and baseline scenario ids differ")
        for scenario_id in sorted(set(candidate_rows) | set(baseline_rows)):
            current = candidate_rows.get(scenario_id)
            prior = baseline_rows.get(scenario_id)
            if current is None or prior is None:
                continue
            if current.get("scenario_sha256") != prior.get("scenario_sha256"):
                runtime_findings.append(f"{scenario_id}: candidate/baseline scenario bytes differ")
                continue
            if (current.get("audio_fixture_artifact") or {}).get("sha256") != (prior.get("audio_fixture_artifact") or {}).get("sha256"):
                runtime_findings.append(f"{scenario_id}: candidate/baseline audio fixture bytes differ")
                continue
            minimum_score = limits["minimum_score"]
            minimum_deterministic_score = limits["minimum_deterministic_score"]
            minimum_judge_score = limits["minimum_judge_score"]
            max_drop = limits["maximum_score_drop"]
            passed = current.get("outcome") == "success" and current.get("finalized") is True and float(current.get("score", 0.0)) >= minimum_score
            kpi_evidence = current.get("kpi_evidence")
            deterministic = [row.get("score") for row in kpi_evidence if isinstance(row, dict) and row.get("category") == "deterministic"] if isinstance(kpi_evidence, list) else []
            semantic = [row.get("score") for row in kpi_evidence if isinstance(row, dict) and row.get("category") == "semantic"] if isinstance(kpi_evidence, list) else []
            evidence_passes = bool(deterministic) and bool(semantic)
            evidence_passes = evidence_passes and all(isinstance(score, (int, float)) and score >= minimum_deterministic_score for score in deterministic)
            evidence_passes = evidence_passes and all(isinstance(score, (int, float)) and score >= minimum_judge_score for score in semantic)
            evidence_passes = evidence_passes and isinstance(current.get("judge_provenance"), dict) and bool(current["judge_provenance"])
            passed = passed and evidence_passes
            delta = float(current.get("score", 0.0)) - float(prior.get("score", 0.0))
            scenario_passes = passed
            regressed = prior.get("outcome") == "success" and delta < -max_drop
            if not passed:
                runtime_findings.append(f"{scenario_id}: candidate did not meet score, judge, deterministic KPI, and finalization thresholds")
                if current.get("outcome") != "success":
                    cluster(check_clusters, "scenario_outcome", scenario_id)
                if current.get("finalized") is not True:
                    cluster(check_clusters, "finalization", scenario_id)
                if float(current.get("score", 0.0)) < minimum_score:
                    cluster(check_clusters, "aggregate_score", scenario_id)
                for evidence_row in kpi_evidence if isinstance(kpi_evidence, list) else []:
                    if not isinstance(evidence_row, dict) or not isinstance(evidence_row.get("score"), (int, float)):
                        continue
                    floor = minimum_deterministic_score if evidence_row.get("category") == "deterministic" else minimum_judge_score
                    if evidence_row.get("score", 0.0) < floor:
                        group = "deterministic" if evidence_row.get("category") == "deterministic" else "semantic"
                        cluster(check_clusters, f"{group}:{evidence_row.get('name') or 'unnamed'}", scenario_id)
                for event in current.get("_trace_events", []):
                    payload = event.get("payload") if isinstance(event.get("payload"), dict) else event
                    event_type = str(payload.get("event_type") or event.get("type") or "")
                    if event_type != "tool_error":
                        continue
                    tool_name = str(payload.get("tool_name") or event.get("name") or "unknown_tool").strip()
                    cluster(tool_clusters, tool_name[:160], scenario_id)
            if regressed:
                runtime_findings.append(f"{scenario_id}: score regressed by {-delta:.3f}, beyond {max_drop:.3f}")
                cluster(check_clusters, "baseline_regression", scenario_id)
            final_pass = scenario_passes and not regressed
            results.append({"scenario_id": scenario_id, "candidate_score": current.get("score"), "baseline_score": prior.get("score"), "score_delta": round(delta, 4), "candidate_finalized": current.get("finalized"), "verdict": "pass" if final_pass else "fail"})
        reports[runtime]["comparison"] = {
            "verdict": "pass" if not runtime_findings else "fail",
            "findings": runtime_findings,
            "scenarios": results,
            "failure_clusters": {
                "by_check": [
                    {"check": name, "scenario_count": len(ids), "scenario_ids": sorted(ids)}
                    for name, ids in sorted(check_clusters.items())
                ],
                "by_tool": [
                    {"tool": name, "scenario_count": len(ids), "scenario_ids": sorted(ids)}
                    for name, ids in sorted(tool_clusters.items())
                ],
            },
        }
        comparisons[runtime] = results

    runtime_pairs_pass = all(
        reports.get(runtime, {}).get("comparison", {}).get("verdict") == "pass"
        for runtime in RUNTIMES
    )
    deltas = [
        row["score_delta"]
        for runtime in RUNTIMES
        for row in comparisons.get(runtime, [])
        if isinstance(row.get("score_delta"), (int, float))
    ]
    mean_delta = sum(deltas) / len(deltas) if deltas else 0.0
    paired_gain = {"scenario_pairs": len(deltas), "mean_score_delta": round(mean_delta, 4)}
    if runtime_pairs_pass and not mean_delta > 0:
        findings.append(
            f"mean score delta over {len(deltas)} paired scenario(s) across both voice runtimes is "
            f"{mean_delta:.4f}, not above zero; prune the change"
        )
    passed = not findings and runtime_pairs_pass
    if not passed and not findings:
        findings.append("every required voice runtime and scenario must pass its baseline comparison")
    speech_matrix = matrices.get(("speech_to_speech", "candidate"))
    return {
        "schema_version": "hsm.paired_runtime_release_gate_report.v1",
        "verdict": "pass" if passed else "fail",
        "candidate_id": candidate["candidate_id"],
        "task_pack_digest": candidate["task_pack_digest"],
        "candidate_git_commit": speech_matrix.get("provenance", {}).get("git_commit") if speech_matrix else None,
        "candidate_runtime_policy_digest": policy_digests.get("candidate"),
        "baseline_runtime_policy_digest": policy_digests.get("baseline"),
        "findings": findings,
        "paired_gain": paired_gain,
        "runtimes": reports,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    try:
        candidate, _ = load_json(args.candidate)
        baseline, _ = load_json(args.baseline)
        schema_root = Path(__file__).resolve().parents[2] / "schemas"
        bundle_schema, _ = load_json(schema_root / "paired_runtime_release_bundle.v1.json")
        matrix_schema, _ = load_json(schema_root / "company_os_voice_eval_matrix.v1.json")
        report = evaluate(args.candidate, args.baseline, candidate, baseline, bundle_schema, matrix_schema)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        print(json.dumps({"schema_version": "hsm.paired_runtime_release_gate_report.v1", "verdict": "error", "error": str(error)}), file=sys.stdout if args.json else sys.stderr)
        return 2
    if args.json:
        print(json.dumps(report, indent=2, sort_keys=True))
    else:
        print(f"paired voice runtime release gate: {report['verdict']}")
        gain = report.get("paired_gain")
        if gain:
            print(f"paired gain: mean score delta {gain['mean_score_delta']:+.4f} over {gain['scenario_pairs']} scenario pair(s)")
        for finding in report.get("findings", []):
            print(f"- {finding}")
    return 0 if report["verdict"] == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
