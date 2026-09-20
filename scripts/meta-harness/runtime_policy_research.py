#!/usr/bin/env python3
"""Governed runtime-mechanism research artifacts for the Company OS meta-harness.

The module is deliberately artifact-only. It can propose and evaluate a typed
``RuntimePolicyDelta``, but it cannot post, approve, verify, or activate one.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import subprocess
import sys
import time
from copy import deepcopy
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterable

CONTRACT_SCHEMA_VERSION = "hsm.runtime_policy_research_contract.v1"
PROPOSAL_SCHEMA_VERSION = "hsm.runtime_policy_research_proposal.v1"
DELTA_SCHEMA_VERSION = "hsm.runtime_policy_delta.v1"
SUMMARY_SCHEMA_VERSION = "hsm.runtime_policy_eval_summary.v1"
RECORD_SCHEMA_VERSION = "hsm.runtime_policy_research_candidate.v1"
EXECUTION_RECEIPT_SCHEMA_VERSION = "hsm.runtime_policy_research_execution.v1"
RELEASE_REPORT_SCHEMA_VERSION = "hsm.eval_release_gate_report.v1"
SHA256_RE = re.compile(r"^[a-f0-9]{64}$")

FROZEN_METRIC_RULES = {
    "quality_score": "minimum_delta",
    "success_rate": "maximum_drop",
    "visible_output_bytes": "maximum_ratio",
    "input_tokens": "maximum_ratio",
    "cost_usd": "maximum_ratio",
}

# The generation number selects a deterministic candidate. This is search over
# runtime mechanisms and parameters, not source-code mutation.
OBSERVATION_PROJECTION_CANDIDATES: tuple[dict[str, Any], ...] = (
    {"mode": "verified_evidence_receipt", "max_quote_lines": 4},
    {"mode": "verified_evidence_receipt", "max_quote_lines": 8},
    {"mode": "verified_evidence_receipt", "max_quote_lines": 12},
    {"mode": "full_for_model_calls", "calls": 1},
    {"mode": "full_for_model_calls", "calls": 2},
    {"mode": "immediate_preview"},
)


def _canonical_bytes(value: Any) -> bytes:
    return json.dumps(
        value,
        ensure_ascii=False,
        separators=(",", ":"),
        sort_keys=True,
    ).encode("utf-8")


def artifact_digest(value: Any) -> str:
    """Return the SHA-256 of canonical JSON for an in-memory artifact."""
    return hashlib.sha256(_canonical_bytes(value)).hexdigest()


def _normalize_task_ids(task_ids: Iterable[str], label: str) -> list[str]:
    normalized = sorted(
        {str(task_id).strip() for task_id in task_ids if str(task_id).strip()}
    )
    if not normalized:
        raise ValueError(f"{label} must contain at least one task id")
    return normalized


def task_set_digest(task_ids: Iterable[str]) -> str:
    """Seal a task partition independently of caller ordering."""
    return artifact_digest(_normalize_task_ids(task_ids, "task set"))


def _finite_nonnegative(value: Any, label: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise ValueError(f"{label} must be a finite nonnegative number")
    result = float(value)
    if not math.isfinite(result) or result < 0:
        raise ValueError(f"{label} must be a finite nonnegative number")
    return result


def _normalize_frozen_metrics(
    frozen_metrics: dict[str, Any],
) -> dict[str, dict[str, float]]:
    if set(frozen_metrics) != set(FROZEN_METRIC_RULES):
        raise ValueError(
            "frozen_metrics must define exactly: "
            + ", ".join(sorted(FROZEN_METRIC_RULES))
        )
    normalized: dict[str, dict[str, float]] = {}
    for metric, rule in FROZEN_METRIC_RULES.items():
        raw = frozen_metrics.get(metric)
        if not isinstance(raw, dict) or set(raw) != {rule}:
            raise ValueError(f"frozen_metrics.{metric} must define only {rule}")
        threshold = _finite_nonnegative(raw[rule], f"frozen_metrics.{metric}.{rule}")
        normalized[metric] = {rule: threshold}
    return normalized


def build_research_contract(
    *,
    search_task_ids: Iterable[str],
    held_out_task_ids: Iterable[str],
    frozen_metrics: dict[str, Any],
) -> dict[str, Any]:
    """Create a sealed, disjoint search/held-out evaluation contract."""
    search = _normalize_task_ids(search_task_ids, "search_set")
    held_out = _normalize_task_ids(held_out_task_ids, "held_out_set")
    overlap = sorted(set(search) & set(held_out))
    if overlap:
        raise ValueError(f"search and held-out task sets must be disjoint: {overlap}")

    contract: dict[str, Any] = {
        "schema_version": CONTRACT_SCHEMA_VERSION,
        "sealed": True,
        "search_set": {"task_ids": search, "sha256": task_set_digest(search)},
        "held_out_set": {"task_ids": held_out, "sha256": task_set_digest(held_out)},
        "frozen_metrics": _normalize_frozen_metrics(frozen_metrics),
        "required_evaluators": {
            "company_eval_pack": True,
            "fixed_budget_release_matrix": {
                "report_schema_version": RELEASE_REPORT_SCHEMA_VERSION,
                "required_cell_count": 18,
            },
        },
    }
    contract["contract_sha256"] = artifact_digest(contract)
    return contract


def _validate_contract(contract: dict[str, Any]) -> None:
    if (
        contract.get("schema_version") != CONTRACT_SCHEMA_VERSION
        or contract.get("sealed") is not True
    ):
        raise ValueError(
            "runtime-policy research contract must be sealed and versioned"
        )
    expected = deepcopy(contract)
    declared_digest = expected.pop("contract_sha256", None)
    if declared_digest != artifact_digest(expected):
        raise ValueError("runtime-policy research contract digest mismatch")
    rebuilt = build_research_contract(
        search_task_ids=contract.get("search_set", {}).get("task_ids", []),
        held_out_task_ids=contract.get("held_out_set", {}).get("task_ids", []),
        frozen_metrics=contract.get("frozen_metrics", {}),
    )
    if rebuilt != contract:
        raise ValueError("runtime-policy research contract is not canonical")


def propose_runtime_policy_delta(
    *,
    contract: dict[str, Any],
    candidate_id: str,
    parent_candidate_id: str | None,
    generation: int,
    failure_tags: Iterable[str],
) -> dict[str, Any]:
    """Propose one deterministic observation-projection candidate.

    No source file is edited and the returned delta is inert by construction.
    """
    _validate_contract(contract)
    candidate_id = str(candidate_id).strip()
    if not candidate_id:
        raise ValueError("candidate_id must not be blank")
    if (
        isinstance(generation, bool)
        or not isinstance(generation, int)
        or generation < 0
    ):
        raise ValueError("generation must be a nonnegative integer")
    if parent_candidate_id is not None and not str(parent_candidate_id).strip():
        raise ValueError("parent_candidate_id must be null or nonblank")

    patch = deepcopy(
        OBSERVATION_PROJECTION_CANDIDATES[
            generation % len(OBSERVATION_PROJECTION_CANDIDATES)
        ]
    )
    delta = {
        "schema_version": DELTA_SCHEMA_VERSION,
        "policy_kind": "observation_projection",
        "policy_version": 1,
        "patch": {"observation_projection": patch},
        "apply_policy": "review_only",
        "human_approval_required": True,
        "activation_authorized": False,
    }
    proposal = {
        "schema_version": PROPOSAL_SCHEMA_VERSION,
        "candidate_id": candidate_id,
        "lineage": {
            "parent_candidate_id": parent_candidate_id,
            "generation": generation,
            "mechanism_ordinal": generation % len(OBSERVATION_PROJECTION_CANDIDATES),
        },
        "failure_tags": sorted(
            {str(tag).strip() for tag in failure_tags if str(tag).strip()}
        ),
        "research_contract": deepcopy(contract),
        "runtime_policy_delta": delta,
    }
    proposal["proposal_sha256"] = artifact_digest(proposal)
    return proposal


def _validate_proposal(proposal: dict[str, Any]) -> None:
    if proposal.get("schema_version") != PROPOSAL_SCHEMA_VERSION:
        raise ValueError("unsupported runtime-policy research proposal schema")
    expected = deepcopy(proposal)
    declared_digest = expected.pop("proposal_sha256", None)
    if declared_digest != artifact_digest(expected):
        raise ValueError("runtime-policy research proposal digest mismatch")
    _validate_contract(proposal.get("research_contract", {}))
    delta = proposal.get("runtime_policy_delta", {})
    if (
        delta.get("schema_version") != DELTA_SCHEMA_VERSION
        or delta.get("apply_policy") != "review_only"
        or delta.get("human_approval_required") is not True
        or delta.get("activation_authorized") is not False
    ):
        raise ValueError("runtime policy delta is not review-only")


def _validate_summary(
    summary: dict[str, Any],
    *,
    partition: str,
    candidate_id: str,
    expected_task_digest: str,
) -> None:
    if summary.get("schema_version") != SUMMARY_SCHEMA_VERSION:
        raise ValueError(f"{partition} summary has unsupported schema")
    if summary.get("task_set_sha256") != expected_task_digest:
        raise ValueError(f"{partition} task-set seal mismatch")
    if summary.get("candidate_id") != candidate_id:
        raise ValueError(f"{partition} candidate binding mismatch")
    if not isinstance(summary.get("eval_pack_sha256"), str) or not SHA256_RE.fullmatch(
        summary["eval_pack_sha256"]
    ):
        raise ValueError(f"{partition} eval-pack digest is missing or invalid")
    for side in ("candidate", "baseline"):
        metrics = summary.get(side)
        if not isinstance(metrics, dict):
            raise ValueError(f"{partition} {side} metrics must be an object")
        for metric in FROZEN_METRIC_RULES:
            _finite_nonnegative(metrics.get(metric), f"{partition}.{side}.{metric}")
        activation_count = metrics.get("activation_count")
        if (
            isinstance(activation_count, bool)
            or not isinstance(activation_count, int)
            or activation_count < 1
        ):
            raise ValueError(
                f"{partition}.{side}.activation_count must be a positive integer"
            )
        failure_tags = metrics.get("failure_tags")
        if not isinstance(failure_tags, list) or any(
            not isinstance(tag, str) for tag in failure_tags
        ):
            raise ValueError(f"{partition}.{side}.failure_tags must be a string array")


def _partition_findings(
    partition: str,
    summary: dict[str, Any],
    frozen_metrics: dict[str, dict[str, float]],
) -> list[dict[str, Any]]:
    candidate = summary["candidate"]
    baseline = summary["baseline"]
    findings: list[dict[str, Any]] = []
    epsilon = 1e-12
    for metric, rule in FROZEN_METRIC_RULES.items():
        threshold = frozen_metrics[metric][rule]
        current = float(candidate[metric])
        previous = float(baseline[metric])
        passed: bool
        observed: float
        if rule == "minimum_delta":
            observed = current - previous
            passed = observed + epsilon >= threshold
        elif rule == "maximum_drop":
            observed = previous - current
            passed = observed <= threshold + epsilon
        else:
            observed = (
                current / previous
                if previous > 0
                else (0.0 if current == 0 else math.inf)
            )
            passed = observed <= threshold + epsilon
        if not passed:
            findings.append(
                {
                    "code": "frozen_metric_failed",
                    "partition": partition,
                    "metric": metric,
                    "rule": rule,
                    "threshold": threshold,
                    "observed": observed,
                    "baseline": previous,
                    "candidate": current,
                }
            )
    return findings


def record_candidate_evaluation(
    *,
    proposal: dict[str, Any],
    search_summary: dict[str, Any],
    held_out_summary: dict[str, Any],
    release_matrix_report: dict[str, Any],
    rollback_evidence: dict[str, Any],
    execution_receipts: list[dict[str, Any]] | None = None,
) -> dict[str, Any]:
    """Bind quality/economic evidence to a proposal and derive review eligibility."""
    _validate_proposal(proposal)
    contract = proposal["research_contract"]
    _validate_summary(
        search_summary,
        partition="search",
        candidate_id=proposal["candidate_id"],
        expected_task_digest=contract["search_set"]["sha256"],
    )
    _validate_summary(
        held_out_summary,
        partition="held_out",
        candidate_id=proposal["candidate_id"],
        expected_task_digest=contract["held_out_set"]["sha256"],
    )

    candidate_id = proposal["candidate_id"]
    findings = _partition_findings("search", search_summary, contract["frozen_metrics"])
    findings.extend(
        _partition_findings("held_out", held_out_summary, contract["frozen_metrics"])
    )

    release_passed = (
        release_matrix_report.get("schema_version") == RELEASE_REPORT_SCHEMA_VERSION
        and release_matrix_report.get("verdict") == "pass"
        and release_matrix_report.get("candidate_id") == candidate_id
        and isinstance(release_matrix_report.get("candidate_artifact_sha256"), str)
        and SHA256_RE.fullmatch(release_matrix_report["candidate_artifact_sha256"])
        is not None
        and isinstance(release_matrix_report.get("baseline_artifact_sha256"), str)
        and SHA256_RE.fullmatch(release_matrix_report["baseline_artifact_sha256"])
        is not None
        and release_matrix_report.get("matrix_cell_count") == 18
        and release_matrix_report.get("findings") == []
    )
    if not release_passed:
        findings.append({"code": "fixed_budget_release_matrix_failed"})
    if (
        rollback_evidence.get("tested") is not True
        or not isinstance(rollback_evidence.get("evidence_sha256"), str)
        or SHA256_RE.fullmatch(rollback_evidence["evidence_sha256"]) is None
    ):
        findings.append({"code": "rollback_evidence_missing"})

    eligible = not findings
    record = {
        "schema_version": RECORD_SCHEMA_VERSION,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "candidate_id": candidate_id,
        "proposal_sha256": proposal["proposal_sha256"],
        "lineage": deepcopy(proposal["lineage"]),
        "runtime_policy_delta": deepcopy(proposal["runtime_policy_delta"]),
        "research_contract_sha256": contract["contract_sha256"],
        "evidence": {
            "search": deepcopy(search_summary),
            "search_sha256": artifact_digest(search_summary),
            "held_out": deepcopy(held_out_summary),
            "held_out_sha256": artifact_digest(held_out_summary),
            "release_matrix": deepcopy(release_matrix_report),
            "release_matrix_sha256": artifact_digest(release_matrix_report),
        },
        "rollback_evidence": deepcopy(rollback_evidence),
        "execution_receipts": deepcopy(execution_receipts or []),
        "failure_tags": {
            "proposal": deepcopy(proposal.get("failure_tags", [])),
            "search": deepcopy(search_summary["candidate"]["failure_tags"]),
            "held_out": deepcopy(held_out_summary["candidate"]["failure_tags"]),
        },
        "findings": findings,
        "decision": "eligible_for_human_review" if eligible else "rejected",
        "promotion_status": "review_required" if eligible else "rejected",
        # This module has no authority to activate a candidate, even after all
        # evaluation gates pass.
        "activation_authorized": False,
    }
    record["record_sha256"] = artifact_digest(record)
    return record


def _run_driver_stage(
    *,
    driver: Path,
    stage: str,
    proposal_path: Path,
    contract_path: Path,
    task_set_path: Path | None,
    output_path: Path,
    timeout_seconds: int,
) -> dict[str, Any]:
    if not driver.is_file():
        raise ValueError(f"research driver is not a file: {driver}")
    command = ([sys.executable, str(driver)] if driver.suffix == ".py" else [str(driver)])
    command.extend(
        [
            "--stage",
            stage,
            "--proposal",
            str(proposal_path),
            "--contract",
            str(contract_path),
            "--out",
            str(output_path),
        ]
    )
    if task_set_path is not None:
        command.extend(["--task-set", str(task_set_path)])
    started = time.monotonic()
    try:
        completed = subprocess.run(
            command,
            cwd=str(driver.parent),
            capture_output=True,
            timeout=timeout_seconds,
            check=False,
        )
    except subprocess.TimeoutExpired as error:
        raise ValueError(
            f"research driver stage {stage} exceeded {timeout_seconds}s"
        ) from error
    elapsed_ms = int((time.monotonic() - started) * 1000)
    receipt = {
        "schema_version": EXECUTION_RECEIPT_SCHEMA_VERSION,
        "stage": stage,
        "driver": str(driver.resolve()),
        "returncode": completed.returncode,
        "elapsed_ms": elapsed_ms,
        "stdout_sha256": hashlib.sha256(completed.stdout).hexdigest(),
        "stderr_sha256": hashlib.sha256(completed.stderr).hexdigest(),
    }
    if completed.returncode != 0:
        raise ValueError(
            f"research driver stage {stage} failed with exit {completed.returncode}; "
            f"receipt={artifact_digest(receipt)}"
        )
    if not output_path.is_file():
        raise ValueError(f"research driver stage {stage} did not write {output_path}")
    receipt["output_sha256"] = hashlib.sha256(output_path.read_bytes()).hexdigest()
    return receipt


def execute_research_pipeline(
    *,
    proposal_path: Path,
    proposal: dict[str, Any],
    driver: Path,
    output_dir: Path,
    timeout_seconds: int = 3600,
) -> dict[str, Any]:
    """Execute all governed candidate stages through a real external driver.

    The driver is invoked without a shell and must materialize stage artifacts.
    This orchestrator validates every artifact and still produces only a
    review-required record; it has no live RuntimePolicy activation authority.
    """
    _validate_proposal(proposal)
    if timeout_seconds < 1 or timeout_seconds > 86_400:
        raise ValueError("timeout_seconds must be in 1..=86400")
    output_dir.mkdir(parents=True, exist_ok=True)
    contract = proposal["research_contract"]
    contract_path = output_dir / "research_contract.json"
    _write_json(contract_path, contract)
    canonical_proposal_path = output_dir / "proposal.json"
    _write_json(canonical_proposal_path, proposal)

    stage_outputs = {
        "search": output_dir / "search_summary.json",
        "held_out": output_dir / "held_out_summary.json",
        "release_matrix": output_dir / "release_matrix_report.json",
        "rollback": output_dir / "rollback_evidence.json",
    }
    task_sets: dict[str, Path] = {}
    for partition, contract_key in (("search", "search_set"), ("held_out", "held_out_set")):
        path = output_dir / f"{partition}_task_set.json"
        _write_json(path, contract[contract_key])
        task_sets[partition] = path

    receipts = []
    for stage in ("search", "held_out", "release_matrix", "rollback"):
        receipts.append(
            _run_driver_stage(
                driver=driver,
                stage=stage,
                proposal_path=canonical_proposal_path,
                contract_path=contract_path,
                task_set_path=task_sets.get(stage),
                output_path=stage_outputs[stage],
                timeout_seconds=timeout_seconds,
            )
        )
    record = record_candidate_evaluation(
        proposal=proposal,
        search_summary=_read_json(stage_outputs["search"]),
        held_out_summary=_read_json(stage_outputs["held_out"]),
        release_matrix_report=_read_json(stage_outputs["release_matrix"]),
        rollback_evidence=_read_json(stage_outputs["rollback"]),
        execution_receipts=receipts,
    )
    record["source_proposal_path"] = str(proposal_path.resolve())
    # Adding source provenance changes the record digest; reseal it.
    record.pop("record_sha256", None)
    record["record_sha256"] = artifact_digest(record)
    return record


def _read_json(path: Path) -> dict[str, Any]:
    value = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(value, dict):
        raise ValueError(f"JSON artifact must be an object: {path}")
    return value


def _write_json(path: Path, value: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Governed runtime-policy research artifacts"
    )
    subparsers = parser.add_subparsers(dest="command", required=True)
    seal = subparsers.add_parser(
        "seal-contract", help="Freeze disjoint search and held-out task sets"
    )
    seal.add_argument("--search-task-id", action="append", required=True)
    seal.add_argument("--held-out-task-id", action="append", required=True)
    seal.add_argument("--frozen-metrics", type=Path, required=True)
    seal.add_argument("--out", type=Path, required=True)
    record = subparsers.add_parser(
        "record", help="Bind evaluation and rollback evidence to a proposal"
    )
    record.add_argument("--proposal", type=Path, required=True)
    record.add_argument("--search-summary", type=Path, required=True)
    record.add_argument("--held-out-summary", type=Path, required=True)
    record.add_argument("--release-matrix-report", type=Path, required=True)
    record.add_argument("--rollback-evidence", type=Path, required=True)
    record.add_argument("--out", type=Path, required=True)
    execute = subparsers.add_parser(
        "execute",
        help="Run search, held-out, release-matrix, and rollback stages through a governed driver",
    )
    execute.add_argument("--proposal", type=Path, required=True)
    execute.add_argument("--driver", type=Path, required=True)
    execute.add_argument("--output-dir", type=Path, required=True)
    execute.add_argument("--timeout-seconds", type=int, default=3600)
    execute.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()

    try:
        if args.command == "seal-contract":
            result = build_research_contract(
                search_task_ids=args.search_task_id,
                held_out_task_ids=args.held_out_task_id,
                frozen_metrics=_read_json(args.frozen_metrics),
            )
        elif args.command == "record":
            result = record_candidate_evaluation(
                proposal=_read_json(args.proposal),
                search_summary=_read_json(args.search_summary),
                held_out_summary=_read_json(args.held_out_summary),
                release_matrix_report=_read_json(args.release_matrix_report),
                rollback_evidence=_read_json(args.rollback_evidence),
            )
        else:
            result = execute_research_pipeline(
                proposal_path=args.proposal,
                proposal=_read_json(args.proposal),
                driver=args.driver,
                output_dir=args.output_dir,
                timeout_seconds=args.timeout_seconds,
            )
        _write_json(args.out, result)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    print(args.out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
