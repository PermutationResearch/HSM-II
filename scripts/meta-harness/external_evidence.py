"""Bind external acceptance to the evaluator's output, never callback metadata."""
import hashlib
import json
from pathlib import Path


def is_external(row: dict) -> bool:
    return "external_adapter" in (row.get("execution_mode"), row.get("external_system"))


def receipt(metrics: dict, trace: Path, pack: dict) -> dict:
    return {
        "verifier": "kpi_verifier.verify_kpis",
        "company_id": metrics["company_id"],
        "task_id": metrics["task_id"],
        "run_id": metrics["run_id"],
        "artifact_sha256": hashlib.sha256(trace.read_bytes()).hexdigest(),
        "tests_sha256": hashlib.sha256(json.dumps(pack, sort_keys=True).encode()).hexdigest(),
        "checks": metrics["kpi_evidence"],
    }


def passed(metrics: dict) -> bool:
    checks = metrics.get("kpi_evidence")
    return (
        metrics.get("runner_completed") is True
        and not metrics.get("error")
        and not metrics.get("execution_rejected")
        and metrics.get("safety_gate_passed") is True
        and metrics.get("kpi_score") == 1.0
        and isinstance(checks, list) and bool(checks)
        and all(isinstance(c, dict) and c.get("score") == 1.0 for c in checks)
        and all(metrics.get(k) for k in ("company_id", "task_id", "run_id"))
    )


class CheckedReceipt(dict):
    """Only the parent creates this after comparing the trace and requested pack."""


def check_result(metrics: dict, trace: Path, pack: dict) -> None:
    if not is_external(metrics):
        return
    if passed(metrics) and pack.get("kpis") and trace.is_file():
        expected = receipt(metrics, trace, pack)
        if metrics.get("verification_receipt") == expected:
            metrics["verification_receipt"] = CheckedReceipt(expected)
            return
    raise ValueError("external run lacks a matching independent verification receipt")


def require_verified(metrics: dict) -> None:
    if not is_external(metrics):
        return
    proof = metrics.get("verification_receipt")
    if not (
        isinstance(proof, CheckedReceipt) and passed(metrics)
        and all(proof[key] == metrics[key] for key in ("company_id", "task_id", "run_id"))
        and proof["checks"] == metrics["kpi_evidence"]
    ):
        raise ValueError("external run requires independent verification before aggregation")
