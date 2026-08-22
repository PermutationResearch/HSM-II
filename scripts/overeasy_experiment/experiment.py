#!/usr/bin/env python3
"""Contracts and local tooling for the bounded Overeasy experiment.

The simulation command validates artifact plumbing only. Its results are
deliberately marked ``not_evidence`` and the live gate always rejects them.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterable

REQUIRED_CATEGORIES = {
    "crash_recovery",
    "branching_isolation",
    "deterministic_replay",
    "checkpoint_receipts",
    "credential_isolation",
    "broker_only_publication",
}
ALLOWED_OPERATIONS = {
    "checkpoint_resume",
    "branch_isolation",
    "checkpoint_replay",
    "checkpoint_receipt",
    "credential_boundary",
    "publication_boundary",
}
RESULT_REQUIRED_FIELDS = {
    "schema",
    "run_id",
    "scenario_id",
    "category",
    "execution_mode",
    "verdict",
    "session_ids",
    "checkpoint",
    "base_digest",
    "result_digest",
    "binary_sha256",
    "started_at",
    "completed_at",
    "assertions",
    "redactions",
    "publication",
}


def load_manifest(path: Path) -> dict[str, Any]:
    return json.loads(path.read_text(encoding="utf-8"))


def _is_sha256(value: Any) -> bool:
    return isinstance(value, str) and len(value) == 64 and all(
        char in "0123456789abcdef" for char in value
    )


def validate_manifest(manifest: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    if manifest.get("schema") != "hsm.overeasy_experiment.scenarios.v1":
        errors.append("unsupported manifest schema")
    release = manifest.get("overeasy_release", {})
    if release.get("version") != "v0.1.9":
        errors.append("Overeasy release must be pinned to v0.1.9")
    if not _is_sha256(release.get("sha256")):
        errors.append("Overeasy release sha256 must be 64 lowercase hex characters")
    if "/download/v0.1.9/" not in str(release.get("asset_url", "")):
        errors.append("Overeasy asset URL must pin v0.1.9")

    scenarios = manifest.get("scenarios")
    if not isinstance(scenarios, list) or len(scenarios) != 20:
        errors.append("manifest must contain exactly 20 scenarios")
        scenarios = scenarios if isinstance(scenarios, list) else []
    identifiers = [row.get("id") for row in scenarios if isinstance(row, dict)]
    if len(identifiers) != len(set(identifiers)) or any(not item for item in identifiers):
        errors.append("scenario IDs must be non-empty and unique")
    if any(
        not isinstance(item, str)
        or re.fullmatch(r"[a-z0-9][a-z0-9-]{2,79}", item) is None
        for item in identifiers
    ):
        errors.append("scenario IDs must use the bounded slug grammar")
    categories = {
        row.get("category") for row in scenarios if isinstance(row, dict)
    }
    if categories != REQUIRED_CATEGORIES:
        errors.append("manifest must cover exactly the six required categories")
    for row in scenarios:
        if not isinstance(row, dict):
            errors.append("each scenario must be an object")
            continue
        scenario_id = row.get("id", "<unknown>")
        if row.get("operation") not in ALLOWED_OPERATIONS:
            errors.append(f"{scenario_id}: unsupported operation")
        if "command" in row:
            errors.append(f"{scenario_id}: arbitrary commands are forbidden")
        evidence = row.get("expected_evidence")
        if not isinstance(evidence, list) or not evidence or any(
            not isinstance(item, str) or not item for item in evidence
        ):
            errors.append(f"{scenario_id}: expected_evidence must be non-empty")
        timeout = row.get("timeout_seconds")
        if not isinstance(timeout, int) or not 1 <= timeout <= 180:
            errors.append(f"{scenario_id}: timeout_seconds must be within 1..180")
    return errors


def validate_result(result: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    missing = sorted(RESULT_REQUIRED_FIELDS - result.keys())
    if missing:
        errors.append(f"missing result fields: {', '.join(missing)}")
        return errors
    if result["schema"] != "hsm.overeasy_experiment.result.v1":
        errors.append("unsupported result schema")
    if result["execution_mode"] not in {"live", "simulation"}:
        errors.append("execution_mode must be live or simulation")
    if result["verdict"] not in {"pass", "fail", "not_evidence"}:
        errors.append("unsupported result verdict")
    if not isinstance(result["session_ids"], list) or not result["session_ids"]:
        errors.append("session_ids must be a non-empty list")
    for field in ("base_digest", "result_digest", "binary_sha256"):
        if not _is_sha256(result[field]):
            errors.append(f"{field} must be a sha256 digest")
    if not isinstance(result["assertions"], dict):
        errors.append("assertions must be an object")
    redactions = result["redactions"]
    if not isinstance(redactions, dict) or not isinstance(
        redactions.get("secret_values_detected"), int
    ):
        errors.append("redactions.secret_values_detected must be an integer")
    publication = result["publication"]
    if not isinstance(publication, dict):
        errors.append("publication must be an object")
    return errors


def scan_secret_leaks(payload: Any, secret_values: Iterable[str]) -> list[str]:
    serialized = json.dumps(payload, sort_keys=True, ensure_ascii=False)
    leaks: list[str] = []
    for index, value in enumerate(secret_values, start=1):
        if isinstance(value, str) and len(value) >= 8 and value in serialized:
            leaks.append(f"secret_{index}")
    return leaks


def _simulation_digest(label: str) -> str:
    return hashlib.sha256(label.encode("utf-8")).hexdigest()


def simulate_results(
    manifest: dict[str, Any], *, run_id: str
) -> list[dict[str, Any]]:
    now = datetime.now(timezone.utc).isoformat()
    binary_sha256 = manifest["overeasy_release"]["sha256"]
    rows: list[dict[str, Any]] = []
    for scenario in manifest["scenarios"]:
        scenario_id = scenario["id"]
        rows.append(
            {
                "schema": "hsm.overeasy_experiment.result.v1",
                "run_id": run_id,
                "scenario_id": scenario_id,
                "category": scenario["category"],
                "execution_mode": "simulation",
                "verdict": "not_evidence",
                "session_ids": [f"simulation-{scenario_id}"],
                "checkpoint": f"simulation:{scenario_id}",
                "base_digest": _simulation_digest("immutable-fixture-base"),
                "result_digest": _simulation_digest(scenario_id),
                "binary_sha256": binary_sha256,
                "started_at": now,
                "completed_at": now,
                "assertions": {
                    evidence: False for evidence in scenario["expected_evidence"]
                },
                "redactions": {"secret_values_detected": 0, "labels": []},
                "publication": {
                    "attempted": False,
                    "broker_handoff_only": True,
                    "candidate_artifact": f"candidates/{scenario_id}.json",
                },
                "notes": "Local contract simulation; no Modal sandbox or Overeasy session ran.",
            }
        )
    return rows


def evaluate_live_gate(
    manifest: dict[str, Any], results: list[dict[str, Any]]
) -> dict[str, Any]:
    reasons: list[str] = []
    expected = {row["id"]: row for row in manifest["scenarios"]}
    live = [row for row in results if row.get("execution_mode") == "live"]
    if len(live) != 20:
        reasons.append(f"requires 20 live results; found {len(live)}")
    ids = [row.get("scenario_id") for row in live]
    if set(ids) != set(expected) or len(ids) != len(set(ids)):
        reasons.append("live results do not match the 20-scenario manifest exactly")
    if any(
        expected.get(row.get("scenario_id"), {}).get("category")
        != row.get("category")
        for row in live
    ):
        reasons.append("scenario category binding failed")
    run_ids = {row.get("run_id") for row in live}
    expected_run_id = manifest.get("run_id")
    if len(run_ids) != 1 or None in run_ids or (
        expected_run_id is not None and run_ids != {expected_run_id}
    ):
        reasons.append("run identity binding failed")
    expected_base_digest = manifest.get("expected_base_digest")
    if expected_base_digest is not None and any(
        row.get("base_digest") != expected_base_digest for row in live
    ):
        reasons.append("immutable lower-directory digest binding failed")
    if any(validate_result(row) for row in live):
        reasons.append("one or more live results violate the evidence schema")
    if any(row.get("verdict") != "pass" for row in live):
        reasons.append("one or more live scenarios did not pass")
    if any(
        row.get("binary_sha256") != manifest["overeasy_release"]["sha256"]
        for row in live
    ):
        reasons.append("Overeasy binary digest binding failed")
    if any(
        row.get("redactions", {}).get("secret_values_detected") != 0 for row in live
    ):
        reasons.append("credential isolation failed")
    if any(
        row.get("publication", {}).get("attempted") is not False
        or row.get("publication", {}).get("broker_handoff_only") is not True
        or not row.get("publication", {}).get("candidate_artifact")
        for row in live
    ):
        reasons.append("broker-only publication boundary failed")
    for row in live:
        scenario = expected.get(row.get("scenario_id"))
        if scenario and any(
            row.get("assertions", {}).get(name) is not True
            for name in scenario["expected_evidence"]
        ):
            reasons.append(f"{row['scenario_id']}: required assertions did not all pass")
    return {
        "schema": "hsm.overeasy_experiment.summary.v1",
        "promotable": not reasons,
        "scenario_count": len(results),
        "live_count": len(live),
        "passed_live_count": sum(row.get("verdict") == "pass" for row in live),
        "reasons": reasons,
    }


def write_jsonl(path: Path, rows: Iterable[dict[str, Any]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as handle:
        for row in rows:
            handle.write(json.dumps(row, sort_keys=True, ensure_ascii=False) + "\n")


def read_jsonl(path: Path) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    with path.open("r", encoding="utf-8") as handle:
        for line_number, line in enumerate(handle, start=1):
            if not line.strip():
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(f"invalid JSONL at line {line_number}: {error}") from error
            if not isinstance(row, dict):
                raise ValueError(f"JSONL line {line_number} must be an object")
            rows.append(row)
    return rows


def _command_validate(args: argparse.Namespace) -> int:
    manifest = load_manifest(args.manifest)
    errors = validate_manifest(manifest)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    print(f"valid Overeasy experiment manifest: {len(manifest['scenarios'])} scenarios")
    return 0


def _command_simulate(args: argparse.Namespace) -> int:
    manifest = load_manifest(args.manifest)
    errors = validate_manifest(manifest)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    run_id = args.run_id or datetime.now(timezone.utc).strftime("simulation-%Y%m%dT%H%M%SZ")
    rows = simulate_results(manifest, run_id=run_id)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    write_jsonl(args.out_dir / "results.jsonl", rows)
    summary = evaluate_live_gate(manifest, rows)
    (args.out_dir / "manifest.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    (args.out_dir / "summary.json").write_text(
        json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(
        f"wrote {len(rows)} simulated contract rows; promotable={summary['promotable']}"
    )
    return 0


def _command_verify(args: argparse.Namespace) -> int:
    try:
        manifest = load_manifest(args.manifest)
        manifest_errors = validate_manifest(manifest)
        if manifest_errors:
            raise ValueError("; ".join(manifest_errors))
        rows = read_jsonl(args.results)
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    summary = evaluate_live_gate(manifest, rows)
    print(
        f"verified {len(rows)} rows; promotable={str(summary['promotable']).lower()}"
    )
    for reason in summary["reasons"]:
        print(f"reason: {reason}")
    return 0 if summary["promotable"] else 1


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    validate = subparsers.add_parser("validate")
    validate.add_argument("--manifest", type=Path, required=True)
    validate.set_defaults(handler=_command_validate)
    simulate = subparsers.add_parser("simulate")
    simulate.add_argument("--manifest", type=Path, required=True)
    simulate.add_argument("--out-dir", type=Path, required=True)
    simulate.add_argument("--run-id")
    simulate.set_defaults(handler=_command_simulate)
    verify = subparsers.add_parser("verify")
    verify.add_argument("--manifest", type=Path, required=True)
    verify.add_argument("--results", type=Path, required=True)
    verify.set_defaults(handler=_command_verify)
    return parser


def main() -> int:
    args = build_parser().parse_args()
    return args.handler(args)


if __name__ == "__main__":
    raise SystemExit(main())
