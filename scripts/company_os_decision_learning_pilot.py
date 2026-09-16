#!/usr/bin/env python3
"""Preflight a Company OS decision-learning pilot before data collection.

The decision-learning replay measures a later outcome; this command governs the
earlier commitment.  It freezes what counts as a comparable decision, which
metrics are allowed to decide success, when learning may be consumed, and which
claims remain out of bounds.  It deliberately has no network or Company OS
write path, and it cannot turn a protocol into customer-outcome evidence.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import pathlib
from datetime import datetime, timezone
from typing import Any, Dict, Iterable, List, Optional


ROOT = pathlib.Path(__file__).resolve().parents[1]
CLAIMS_PATH = ROOT / "scripts" / "company_os_decision_learning_claims.py"
CLAIMS_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_claims", CLAIMS_PATH
)
claims = importlib.util.module_from_spec(CLAIMS_SPEC)
assert CLAIMS_SPEC.loader is not None
CLAIMS_SPEC.loader.exec_module(claims)

PILOT_SCHEMA = "hsm.company_os.decision_learning_pilot.v1"
READINESS_SCHEMA = "hsm.company_os.decision_learning_pilot_readiness.v1"
EVIDENCE_CLASS = "predeclared_protocol_not_customer_outcome_evidence"
MAX_INPUT_BYTES = 2 * 1024 * 1024
PLACEHOLDER = "REQUIRED_BEFORE_APPROVAL"

BASELINE_ARM = "without_company_os_learning"
LEARNING_ARM = "with_qualified_company_os_learning"
REQUIRED_PHASES = (
    ("baseline_capture", False),
    ("shadow_comparison", False),
    ("controlled_rollout", True),
)
REQUIRED_COMPARABILITY_FIELDS = {
    "decision_family",
    "sealed_alternatives_version",
    "outcome_metric",
    "outcome_horizon",
}
METRIC_DIRECTIONS = {
    "outcome_quality": "higher",
    "realized_regret": "lower",
    "recommendation_regret": "lower",
    "override_rate": "lower",
    "process_cost": "lower",
    "evidence_accuracy": "higher",
}
QUALIFICATION_FIELDS = (
    "evaluation_passed",
    "evaluator_independent",
    "promotion_verified",
    "promoter_independent",
    "observed_successor",
    "strictly_prior_to_consuming_decision",
    "learning_influence_recorded",
)
INTEGRITY_BOOLEAN_FIELDS = (
    "identical_case_information",
    "identical_tool_access",
    "matched_model",
    "matched_token_budget",
    "matched_latency_budget",
    "matched_monetary_budget",
    "qualified_learning_treatment_only",
    "evaluator_blinded_to_treatment",
)
INTEGRITY_TEXT_FIELDS = (
    "held_out_or_temporally_fresh_case_method",
    "evaluator_isolation_method",
    "leakage_check_method",
    "uncertainty_interval_method",
    "failure_thresholds_ref",
)


class PilotProtocolError(ValueError):
    """The predeclared pilot protocol is incomplete or inconsistent."""


def _canonical_digest(value: Dict[str, Any]) -> str:
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return "sha256:" + hashlib.sha256(encoded).hexdigest()


def _require_object(value: Any, field: str) -> Dict[str, Any]:
    if not isinstance(value, dict):
        raise PilotProtocolError(f"{field} must be an object")
    return value


def _require_text(value: Any, field: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise PilotProtocolError(f"{field} must be non-empty")
    return value.strip()


def _require_string_list(value: Any, field: str) -> List[str]:
    if not isinstance(value, list) or not value:
        raise PilotProtocolError(f"{field} must be a non-empty list")
    result = [_require_text(item, field) for item in value]
    if len(result) != len(set(result)):
        raise PilotProtocolError(f"{field} must not repeat values")
    return result


def _require_timestamp(value: Any, field: str) -> str:
    rendered = _require_text(value, field)
    try:
        parsed = datetime.fromisoformat(rendered.replace("Z", "+00:00"))
    except ValueError as error:
        raise PilotProtocolError(f"{field} must be an RFC3339 timestamp") from error
    if parsed.tzinfo is None:
        raise PilotProtocolError(f"{field} must include a timezone")
    return parsed.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def _require_nonnegative_finite_number(value: Any, field: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise PilotProtocolError(f"{field} must be a finite number")
    if value < 0:
        raise PilotProtocolError(f"{field} cannot be negative")
    return float(value)


def _reject_unknown_keys(value: Dict[str, Any], allowed: Iterable[str], field: str) -> None:
    unexpected = sorted(set(value).difference(allowed))
    if unexpected:
        raise PilotProtocolError(f"{field} has unsupported fields: {', '.join(unexpected)}")


def _validate_decision_family(value: Any) -> Dict[str, Any]:
    family = _require_object(value, "decision_family")
    _reject_unknown_keys(
        family,
        {
            "id",
            "owner_ref",
            "comparison_unit",
            "sealed_alternatives_ref",
            "constraints_ref",
        },
        "decision_family",
    )
    return {
        "id": _require_text(family.get("id"), "decision_family.id"),
        "owner_ref": _require_text(family.get("owner_ref"), "decision_family.owner_ref"),
        "comparison_unit": _require_text(
            family.get("comparison_unit"), "decision_family.comparison_unit"
        ),
        "sealed_alternatives_ref": _require_text(
            family.get("sealed_alternatives_ref"), "decision_family.sealed_alternatives_ref"
        ),
        "constraints_ref": _require_text(
            family.get("constraints_ref"), "decision_family.constraints_ref"
        ),
    }


def _validate_outcome(value: Any) -> Dict[str, Any]:
    outcome = _require_object(value, "outcome")
    _reject_unknown_keys(
        outcome,
        {
            "metric_ref",
            "direction",
            "unit",
            "outcome_horizon",
            "maturity_condition",
            "evidence_source_ref",
        },
        "outcome",
    )
    if outcome.get("direction") not in {"maximize", "minimize"}:
        raise PilotProtocolError("outcome.direction must be maximize or minimize")
    return {
        "metric_ref": _require_text(outcome.get("metric_ref"), "outcome.metric_ref"),
        "direction": outcome["direction"],
        "unit": _require_text(outcome.get("unit"), "outcome.unit"),
        "outcome_horizon": _require_text(
            outcome.get("outcome_horizon"), "outcome.outcome_horizon"
        ),
        "maturity_condition": _require_text(
            outcome.get("maturity_condition"), "outcome.maturity_condition"
        ),
        "evidence_source_ref": _require_text(
            outcome.get("evidence_source_ref"), "outcome.evidence_source_ref"
        ),
    }


def _validate_comparison(value: Any) -> Dict[str, Any]:
    comparison = _require_object(value, "comparison")
    _reject_unknown_keys(
        comparison,
        {
            "arms",
            "phases",
            "matched_fields",
            "stratify_by",
            "counterfactual_method",
            "cost_method",
            "minimum_mature_episodes_per_arm",
            "sample_size_rationale",
            "integrity_controls",
        },
        "comparison",
    )
    arms = _require_string_list(comparison.get("arms"), "comparison.arms")
    if arms != [BASELINE_ARM, LEARNING_ARM]:
        raise PilotProtocolError(
            "comparison.arms must be the baseline arm followed by the qualified-learning arm"
        )
    phases = comparison.get("phases")
    if not isinstance(phases, list) or len(phases) != len(REQUIRED_PHASES):
        raise PilotProtocolError("comparison.phases must declare baseline, shadow, and controlled rollout")
    normalized_phases = []
    for index, ((expected_id, expected_learning), phase) in enumerate(zip(REQUIRED_PHASES, phases)):
        phase_object = _require_object(phase, f"comparison.phases[{index}]")
        _reject_unknown_keys(phase_object, {"id", "learning_consumption_enabled"}, f"comparison.phases[{index}]")
        if phase_object.get("id") != expected_id:
            raise PilotProtocolError(f"comparison.phases[{index}].id must equal {expected_id}")
        if phase_object.get("learning_consumption_enabled") is not expected_learning:
            raise PilotProtocolError(
                f"comparison.phases[{index}] ({expected_id}).learning_consumption_enabled must be {str(expected_learning).lower()}"
            )
        normalized_phases.append(
            {"id": expected_id, "learning_consumption_enabled": expected_learning}
        )
    matched_fields = _require_string_list(comparison.get("matched_fields"), "comparison.matched_fields")
    missing_fields = sorted(REQUIRED_COMPARABILITY_FIELDS.difference(matched_fields))
    if missing_fields:
        raise PilotProtocolError(
            "comparison.matched_fields must include " + ", ".join(missing_fields)
        )
    stratify_by = _require_string_list(comparison.get("stratify_by"), "comparison.stratify_by")
    minimum = comparison.get("minimum_mature_episodes_per_arm")
    if isinstance(minimum, bool) or not isinstance(minimum, int) or minimum < 2:
        raise PilotProtocolError("comparison.minimum_mature_episodes_per_arm must be an integer of at least 2")
    return {
        "arms": arms,
        "phases": normalized_phases,
        "matched_fields": matched_fields,
        "stratify_by": stratify_by,
        "counterfactual_method": _require_text(
            comparison.get("counterfactual_method"), "comparison.counterfactual_method"
        ),
        "cost_method": _require_text(comparison.get("cost_method"), "comparison.cost_method"),
        "minimum_mature_episodes_per_arm": minimum,
        "sample_size_rationale": _require_text(
            comparison.get("sample_size_rationale"), "comparison.sample_size_rationale"
        ),
        "integrity_controls": _validate_integrity_controls(
            comparison.get("integrity_controls")
        ),
    }


def _validate_integrity_controls(value: Any) -> Dict[str, Any]:
    controls = _require_object(value, "comparison.integrity_controls")
    _reject_unknown_keys(
        controls,
        {*INTEGRITY_BOOLEAN_FIELDS, *INTEGRITY_TEXT_FIELDS},
        "comparison.integrity_controls",
    )
    normalized: Dict[str, Any] = {}
    for field in INTEGRITY_BOOLEAN_FIELDS:
        if controls.get(field) is not True:
            raise PilotProtocolError(f"comparison.integrity_controls.{field} must be true")
        normalized[field] = True
    for field in INTEGRITY_TEXT_FIELDS:
        normalized[field] = _require_text(
            controls.get(field), f"comparison.integrity_controls.{field}"
        )
    return normalized


def _validate_learning_admission(value: Any) -> Dict[str, bool]:
    admission = _require_object(value, "learning_admission")
    _reject_unknown_keys(
        admission,
        {*QUALIFICATION_FIELDS, "has_policy_authority", "has_execution_authority"},
        "learning_admission",
    )
    normalized = {}
    for field in QUALIFICATION_FIELDS:
        if admission.get(field) is not True:
            raise PilotProtocolError(f"learning_admission.{field} must be true")
        normalized[field] = True
    if admission.get("has_policy_authority") is not False:
        raise PilotProtocolError("learning_admission.has_policy_authority must be false")
    if admission.get("has_execution_authority") is not False:
        raise PilotProtocolError("learning_admission.has_execution_authority must be false")
    normalized["has_policy_authority"] = False
    normalized["has_execution_authority"] = False
    return normalized


def _validate_metric_contracts(value: Any) -> List[Dict[str, str]]:
    if not isinstance(value, list) or len(value) != len(METRIC_DIRECTIONS):
        raise PilotProtocolError("metric_contracts must declare each required decision-learning metric once")
    contracts = []
    seen = set()
    for index, raw in enumerate(value):
        contract = _require_object(raw, f"metric_contracts[{index}]")
        _reject_unknown_keys(contract, {"id", "direction", "definition_ref"}, f"metric_contracts[{index}]")
        metric = _require_text(contract.get("id"), f"metric_contracts[{index}].id")
        if metric not in METRIC_DIRECTIONS:
            raise PilotProtocolError(f"metric_contracts[{index}].id is not a decision-learning metric")
        if metric in seen:
            raise PilotProtocolError(f"metric_contracts repeats {metric}")
        if contract.get("direction") != METRIC_DIRECTIONS[metric]:
            raise PilotProtocolError(
                f"metric_contracts[{index}].direction must be {METRIC_DIRECTIONS[metric]} for {metric}"
            )
        contracts.append(
            {
                "id": metric,
                "direction": METRIC_DIRECTIONS[metric],
                "definition_ref": _require_text(
                    contract.get("definition_ref"), f"metric_contracts[{index}].definition_ref"
                ),
            }
        )
        seen.add(metric)
    if seen != set(METRIC_DIRECTIONS):
        raise PilotProtocolError("metric_contracts must cover all required metrics")
    return contracts


def _validate_success_criteria(value: Any) -> List[Dict[str, Any]]:
    if not isinstance(value, list) or len(value) != len(METRIC_DIRECTIONS):
        raise PilotProtocolError("success_criteria must declare one numeric threshold for every metric")
    criteria = []
    seen = set()
    for index, raw in enumerate(value):
        criterion = _require_object(raw, f"success_criteria[{index}]")
        _reject_unknown_keys(criterion, {"metric", "direction", "minimum_delta"}, f"success_criteria[{index}]")
        metric = _require_text(criterion.get("metric"), f"success_criteria[{index}].metric")
        if metric not in METRIC_DIRECTIONS:
            raise PilotProtocolError(f"success_criteria[{index}].metric is not a decision-learning metric")
        if metric in seen:
            raise PilotProtocolError(f"success_criteria repeats {metric}")
        if criterion.get("direction") != METRIC_DIRECTIONS[metric]:
            raise PilotProtocolError(
                f"success_criteria[{index}].direction must be {METRIC_DIRECTIONS[metric]} for {metric}"
            )
        minimum_delta = criterion.get("minimum_delta")
        criteria.append(
            {
                "metric": metric,
                "direction": METRIC_DIRECTIONS[metric],
                "minimum_delta": (
                    None
                    if minimum_delta is None
                    else _require_nonnegative_finite_number(
                        minimum_delta, f"success_criteria[{index}].minimum_delta"
                    )
                ),
            }
        )
        seen.add(metric)
    if seen != set(METRIC_DIRECTIONS):
        raise PilotProtocolError("success_criteria must cover all required metrics")
    return criteria


def _validate_governance(value: Any) -> Dict[str, Any]:
    governance = _require_object(value, "governance")
    _reject_unknown_keys(
        governance,
        {
            "pilot_owner_ref",
            "outcome_owner_ref",
            "independent_evaluator_ref",
            "independent_promoter_ref",
            "baseline_shadow_authority_ref",
            "controlled_rollout_requires_separate_authority",
        },
        "governance",
    )
    normalized = {
        key: _require_text(governance.get(key), f"governance.{key}")
        for key in (
            "pilot_owner_ref",
            "outcome_owner_ref",
            "independent_evaluator_ref",
            "independent_promoter_ref",
            "baseline_shadow_authority_ref",
        )
    }
    independent = [
        normalized["pilot_owner_ref"],
        normalized["independent_evaluator_ref"],
        normalized["independent_promoter_ref"],
    ]
    if len(independent) != len(set(independent)):
        raise PilotProtocolError(
            "pilot owner, independent evaluator, and independent promoter must be distinct"
        )
    if governance.get("controlled_rollout_requires_separate_authority") is not True:
        raise PilotProtocolError(
            "governance.controlled_rollout_requires_separate_authority must be true"
        )
    normalized["controlled_rollout_requires_separate_authority"] = True
    return normalized


def _validate_approval(value: Any) -> Dict[str, Optional[str]]:
    approval = _require_object(value, "approval")
    _reject_unknown_keys(approval, {"status", "approved_by", "approved_at", "authority_ref"}, "approval")
    status = approval.get("status")
    if status not in {"draft", "approved"}:
        raise PilotProtocolError("approval.status must be draft or approved")
    if status == "draft":
        for field in ("approved_by", "approved_at", "authority_ref"):
            if approval.get(field) is not None:
                raise PilotProtocolError(f"approval.{field} must be null while approval.status is draft")
        return {"status": "draft", "approved_by": None, "approved_at": None, "authority_ref": None}
    return {
        "status": "approved",
        "approved_by": _require_text(approval.get("approved_by"), "approval.approved_by"),
        "approved_at": _require_timestamp(approval.get("approved_at"), "approval.approved_at"),
        "authority_ref": _require_text(approval.get("authority_ref"), "approval.authority_ref"),
    }


def validate_protocol(protocol: Dict[str, Any]) -> Dict[str, Any]:
    """Validate and return a canonical protocol form without adding a result."""
    protocol = _require_object(protocol, "pilot protocol")
    _reject_unknown_keys(
        protocol,
        {
            "schema",
            "pilot_id",
            "evidence_class",
            "decision_family",
            "outcome",
            "comparison",
            "learning_admission",
            "metric_contracts",
            "success_criteria",
            "governance",
            "approval",
        },
        "pilot protocol",
    )
    if protocol.get("schema") != PILOT_SCHEMA:
        raise PilotProtocolError(f"schema must equal {PILOT_SCHEMA}")
    if protocol.get("evidence_class") != EVIDENCE_CLASS:
        raise PilotProtocolError(f"evidence_class must equal {EVIDENCE_CLASS}")
    canonical = {
        "schema": PILOT_SCHEMA,
        "pilot_id": _require_text(protocol.get("pilot_id"), "pilot_id"),
        "evidence_class": EVIDENCE_CLASS,
        "decision_family": _validate_decision_family(protocol.get("decision_family")),
        "outcome": _validate_outcome(protocol.get("outcome")),
        "comparison": _validate_comparison(protocol.get("comparison")),
        "learning_admission": _validate_learning_admission(protocol.get("learning_admission")),
        "metric_contracts": _validate_metric_contracts(protocol.get("metric_contracts")),
        "success_criteria": _validate_success_criteria(protocol.get("success_criteria")),
        "governance": _validate_governance(protocol.get("governance")),
        "approval": _validate_approval(protocol.get("approval")),
    }
    if canonical["approval"]["status"] == "approved" and any(
        criterion["minimum_delta"] is None for criterion in canonical["success_criteria"]
    ):
        raise PilotProtocolError("approved protocols require numeric success_criteria minimum_delta values")
    return canonical


def _contains_placeholder(value: Any) -> bool:
    if isinstance(value, str):
        return value == PLACEHOLDER or value.startswith(f"{PLACEHOLDER}:")
    if isinstance(value, dict):
        return any(_contains_placeholder(item) for item in value.values())
    if isinstance(value, list):
        return any(_contains_placeholder(item) for item in value)
    return False


def build_readiness_report(protocol: Dict[str, Any]) -> Dict[str, Any]:
    """Build a non-outcome readiness artifact from a validated protocol."""
    canonical = validate_protocol(protocol)
    blockers = []
    if canonical["approval"]["status"] != "approved":
        blockers.append("protocol_is_not_approved")
    if _contains_placeholder(canonical):
        blockers.append("protocol_contains_required_before_approval_placeholder")
    if any(criterion["minimum_delta"] is None for criterion in canonical["success_criteria"]):
        blockers.append("success_criteria_are_not_frozen")
    status = "ready_for_baseline_capture" if not blockers else "draft_not_ready"
    report = {
        "schema": READINESS_SCHEMA,
        "pilot_protocol_digest": _canonical_digest(canonical),
        "pilot_id": canonical["pilot_id"],
        "evidence_class": EVIDENCE_CLASS,
        "status": status,
        "ready_for": ["baseline_capture"] if not blockers else [],
        "not_ready_for": [
            "shadow_comparison",
            "controlled_rollout",
            "customer_roi_claim",
        ],
        "blockers": blockers,
        "claim_boundary": (
            "This artifact freezes a measurement protocol. It is not a customer outcome, "
            "causal-effect, ROI, or production-readiness result."
        ),
        "controlled_rollout_gate": (
            "A separate authority is required before learning can influence a live decision."
        ),
    }
    report["claim_assessment"] = claims.assess_pilot_protocol(
        pilot_id=canonical["pilot_id"], status=status
    )
    return report


def _load_protocol(path: pathlib.Path) -> Dict[str, Any]:
    if path.is_symlink() or not path.is_file():
        raise PilotProtocolError(f"{path} is not a regular input file")
    if path.stat().st_size > MAX_INPUT_BYTES:
        raise PilotProtocolError(f"{path} exceeds {MAX_INPUT_BYTES} bytes")
    try:
        parsed = json.loads(path.read_text(encoding="utf-8"))
    except json.JSONDecodeError as error:
        raise PilotProtocolError(f"{path} is not valid JSON") from error
    return _require_object(parsed, "pilot protocol")


def _write_text(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Preflight a Company OS decision-learning pilot before data collection"
    )
    parser.add_argument("--input", type=pathlib.Path, required=True)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument(
        "--allow-draft",
        action="store_true",
        help="write a draft-not-ready report instead of failing for an unapproved protocol",
    )
    args = parser.parse_args(argv)

    report = build_readiness_report(_load_protocol(args.input))
    _write_text(args.output, json.dumps(report, indent=2, sort_keys=True) + "\n")
    if report["status"] != "ready_for_baseline_capture" and not args.allow_draft:
        raise PilotProtocolError("pilot is not ready; use --allow-draft only to inspect a draft protocol")
    print(f"pilot readiness: {report['status']}")
    print(f"protocol digest: {report['pilot_protocol_digest']}")
    print(f"report: {args.output}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except PilotProtocolError as error:
        raise SystemExit(f"error: {error}")
