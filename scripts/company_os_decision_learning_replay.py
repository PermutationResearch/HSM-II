#!/usr/bin/env python3
"""Replay mature Company OS Decision Episodes through paired learning policies.

Raw Decision Episodes record an observed outcome for the chosen option, not an
identified counterfactual for every alternative. This adapter therefore requires
a predeclared, evidence-linked utility for every sealed alternative and refuses
incomplete cases rather than inventing regret or business value.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import math
import pathlib
from datetime import datetime, timezone
from typing import Any, Dict, List, Optional, Tuple


ROOT = pathlib.Path(__file__).resolve().parents[1]
BENCHMARK_PATH = ROOT / "scripts" / "company_os_decision_learning_benchmark.py"
PILOT_PATH = ROOT / "scripts" / "company_os_decision_learning_pilot.py"
CLAIMS_PATH = ROOT / "scripts" / "company_os_decision_learning_claims.py"
BENCHMARK_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_benchmark", BENCHMARK_PATH
)
benchmark = importlib.util.module_from_spec(BENCHMARK_SPEC)
assert BENCHMARK_SPEC.loader is not None
BENCHMARK_SPEC.loader.exec_module(benchmark)
PILOT_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_pilot", PILOT_PATH
)
pilot = importlib.util.module_from_spec(PILOT_SPEC)
assert PILOT_SPEC.loader is not None
PILOT_SPEC.loader.exec_module(pilot)
CLAIMS_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_claims", CLAIMS_PATH
)
claims = importlib.util.module_from_spec(CLAIMS_SPEC)
assert CLAIMS_SPEC.loader is not None
CLAIMS_SPEC.loader.exec_module(claims)

REPLAY_SCHEMA = "hsm.company_os.decision_learning_replay.v1"
MAX_INPUT_BYTES = 32 * 1024 * 1024
CONTROLLED_SYNTHETIC_EVIDENCE_CLASS = "controlled_synthetic_fixture_not_customer_evidence"
HISTORICAL_REPLAY_EVIDENCE_CLASS = "historical_replay_not_prospective_customer_roi_evidence"
CUSTOMER_PILOT_EVIDENCE_CLASS = "customer_pilot_outcome_evidence_pending_independent_review"


class ReplayPackError(ValueError):
    """A replay pack cannot support an auditable paired comparison."""


def _parse_timestamp(value: Any, field: str) -> datetime:
    if not isinstance(value, str) or not value.strip():
        raise ReplayPackError(f"{field} must be a non-empty RFC3339 timestamp")
    try:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError as error:
        raise ReplayPackError(f"{field} must be an RFC3339 timestamp") from error
    if parsed.tzinfo is None:
        raise ReplayPackError(f"{field} must include a timezone")
    return parsed.astimezone(timezone.utc)


def _require_digest(value: Any, field: str) -> str:
    if (
        not isinstance(value, str)
        or not value.startswith("sha256:")
        or len(value) != len("sha256:") + 64
        or any(character not in "0123456789abcdef" for character in value[7:])
    ):
        raise ReplayPackError(f"{field} must be a lowercase sha256 digest")
    return value


def _optional_digest(value: Any, field: str) -> Optional[str]:
    return None if value is None else _require_digest(value, field)


def _require_text(value: Any, field: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise ReplayPackError(f"{field} must be non-empty")
    return value.strip()


def _finite_number(value: Any, field: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ReplayPackError(f"{field} must be a finite number")
    return float(value)


def _canonical_digest(value: Dict[str, Any]) -> str:
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("utf-8")
    return "sha256:" + hashlib.sha256(encoded).hexdigest()


def _complete_qualification(evidence: Any, learning_id: str) -> Dict[str, bool]:
    if not isinstance(evidence, dict):
        raise ReplayPackError(f"learning {learning_id} evidence must be an object")
    required = (
        "evaluation_passed",
        "evaluator_independent",
        "promotion_verified",
        "promoter_independent",
        "observed_successor",
    )
    completed = {}
    for field in required:
        if evidence.get(field) is not True:
            raise ReplayPackError(f"learning {learning_id} is not qualified: {field}")
        completed[field] = True
    return completed


def _case_to_scenario(case: Dict[str, Any]) -> Dict[str, Any]:
    episode_id = _require_text(case.get("episode_id"), "episodes[].episode_id")
    segment = _require_text(case.get("segment"), f"episode {episode_id}.segment")
    sealed = case.get("sealed_alternatives")
    if not isinstance(sealed, list) or len(sealed) < 2:
        raise ReplayPackError(f"episode {episode_id} requires at least two sealed alternatives")
    alternatives = [_require_text(option, f"episode {episode_id}.sealed_alternatives") for option in sealed]
    if len(set(alternatives)) != len(alternatives):
        raise ReplayPackError(f"episode {episode_id} repeats a sealed alternative")

    utilities = case.get("utility_by_option")
    if not isinstance(utilities, dict) or set(utilities) != set(alternatives):
        raise ReplayPackError(
            f"episode {episode_id} must declare a utility for every sealed alternative"
        )
    actions = {
        option: _finite_number(utilities[option], f"episode {episode_id}.utility_by_option.{option}")
        for option in alternatives
    }
    selected_option = _require_text(case.get("selected_option"), f"episode {episode_id}.selected_option")
    if selected_option not in actions:
        raise ReplayPackError(f"episode {episode_id} selected option is not sealed")
    observed_utility = _finite_number(
        case.get("observed_utility"), f"episode {episode_id}.observed_utility"
    )
    if not math.isclose(observed_utility, actions[selected_option], rel_tol=0.0, abs_tol=1e-9):
        raise ReplayPackError(
            f"episode {episode_id} observed utility must equal its selected-option utility"
        )
    if case.get("outcome_status") != "mature":
        raise ReplayPackError(f"episode {episode_id} requires a mature outcome")
    _require_text(case.get("outcome_metric"), f"episode {episode_id}.outcome_metric")
    evidence_refs = case.get("outcome_evidence_refs")
    if not isinstance(evidence_refs, list) or not evidence_refs:
        raise ReplayPackError(f"episode {episode_id} requires outcome evidence refs")
    for ref in evidence_refs:
        _require_text(ref, f"episode {episode_id}.outcome_evidence_refs")
    _require_text(
        case.get("counterfactual_method"), f"episode {episode_id}.counterfactual_method"
    )
    baseline_action = _require_text(
        case.get("baseline_action"), f"episode {episode_id}.baseline_action"
    )
    if baseline_action not in actions:
        raise ReplayPackError(f"episode {episode_id} baseline action is not sealed")

    scenario = {
        "id": episode_id,
        "segment": segment,
        "baseline_action": baseline_action,
        "actions": actions,
        "outcome_evidence_refs": list(evidence_refs),
        "counterfactual_method": case["counterfactual_method"],
        "historical_selected_option": selected_option,
        "historical_observed_utility": observed_utility,
    }
    override_by_action = case.get("human_override_by_action")
    if override_by_action is not None:
        if not isinstance(override_by_action, dict) or set(override_by_action) != set(alternatives):
            raise ReplayPackError(
                f"episode {episode_id} must declare override behavior for every alternative"
            )
        if any(not isinstance(value, bool) for value in override_by_action.values()):
            raise ReplayPackError(f"episode {episode_id} override behavior must be boolean")
        scenario["human_override_by_action"] = dict(override_by_action)
    return scenario


def _rounds_for_cases(cases: List[Dict[str, Any]]) -> Tuple[List[Dict[str, Any]], Dict[str, int], List[str]]:
    ordered = []
    seen_ids = set()
    for case in cases:
        if not isinstance(case, dict):
            raise ReplayPackError("episodes must contain objects")
        scenario = _case_to_scenario(case)
        episode_id = scenario["id"]
        if episode_id in seen_ids:
            raise ReplayPackError(f"episode {episode_id} appears more than once")
        seen_ids.add(episode_id)
        ordered.append((_parse_timestamp(case.get("opened_at"), f"episode {episode_id}.opened_at"), case, scenario))
    if not ordered:
        raise ReplayPackError("replay pack requires at least one mature Decision Episode")
    ordered.sort(key=lambda item: (item[0], item[2]["id"]))
    timestamps = sorted({opened_at for opened_at, _, _ in ordered})
    rounds_by_time = {opened_at: index + 1 for index, opened_at in enumerate(timestamps)}
    rounds_by_episode = {
        scenario["id"]: rounds_by_time[opened_at] for opened_at, _, scenario in ordered
    }
    scheduled = [
        {"round": rounds_by_time[opened_at], "scenario": scenario}
        for opened_at, _, scenario in ordered
    ]
    return scheduled, rounds_by_episode, [scenario["id"] for _, _, scenario in ordered]


def _compile_learnings(
    raw_learnings: Any,
    cases: List[Dict[str, Any]],
    rounds_by_episode: Dict[str, int],
    total_rounds: int,
) -> Tuple[List[Dict[str, Any]], List[Dict[str, Any]]]:
    if not isinstance(raw_learnings, list):
        raise ReplayPackError("qualified_learnings must be a list")
    opened_at_by_round = {}
    opened_at_by_episode = {}
    for case in cases:
        opened_at = _parse_timestamp(case.get("opened_at"), "episodes[].opened_at")
        opened_at_by_round.setdefault(rounds_by_episode[case["episode_id"]], opened_at)
        opened_at_by_episode[case["episode_id"]] = opened_at
    known_segments = {case["segment"] for case in cases}
    known_actions_by_segment = {}
    for case in cases:
        segment = case["segment"]
        actions = set(case["sealed_alternatives"])
        known_actions_by_segment[segment] = (
            actions
            if segment not in known_actions_by_segment
            else known_actions_by_segment[segment] & actions
        )
    learnings = []
    bindings = []
    seen_ids = set()
    for raw in raw_learnings:
        if not isinstance(raw, dict):
            raise ReplayPackError("qualified_learnings must contain objects")
        learning_id = _require_text(raw.get("improvement_episode_id"), "learning id")
        if learning_id in seen_ids:
            raise ReplayPackError(f"learning {learning_id} appears more than once")
        seen_ids.add(learning_id)
        source_episode_id = _require_text(
            raw.get("source_decision_episode_id"), f"learning {learning_id}.source_decision_episode_id"
        )
        if source_episode_id not in rounds_by_episode:
            raise ReplayPackError(f"learning {learning_id} source episode is outside this replay pack")
        source_observed_at = _parse_timestamp(
            raw.get("source_observed_at"), f"learning {learning_id}.source_observed_at"
        )
        qualified_at = _parse_timestamp(raw.get("qualified_at"), f"learning {learning_id}.qualified_at")
        if source_observed_at >= qualified_at:
            raise ReplayPackError(
                f"learning {learning_id} qualification predates its source outcome evidence"
            )
        if source_observed_at < opened_at_by_episode[source_episode_id]:
            raise ReplayPackError(
                f"learning {learning_id} source outcome predates its source Decision Episode"
            )
        segment = _require_text(raw.get("segment"), f"learning {learning_id}.segment")
        if segment not in known_segments:
            raise ReplayPackError(f"learning {learning_id} targets no replay scenario")
        recommended_action = _require_text(
            raw.get("recommended_action"), f"learning {learning_id}.recommended_action"
        )
        if recommended_action not in known_actions_by_segment[segment]:
            raise ReplayPackError(f"learning {learning_id} action is not sealed for segment {segment}")
        if raw.get("has_policy_authority") is not False:
            raise ReplayPackError(f"learning {learning_id} must not have policy authority")
        evidence = _complete_qualification(raw.get("evidence"), learning_id)
        digests = {
            digest: _require_digest(raw.get(digest), f"learning {learning_id}.{digest}")
            for digest in (
                "source_outcome_document_digest",
                "source_learning_document_digest",
                "evaluation_digest",
                "promotion_digest",
                "successor_digest",
            )
        }

        eligible_rounds = [
            round_number
            for round_number in range(1, total_rounds + 1)
            if opened_at_by_round[round_number] > qualified_at
        ]
        learnings.append(
            {
                "id": learning_id,
                "source_round": rounds_by_episode[source_episode_id],
                "qualified_at_round": eligible_rounds[0] if eligible_rounds else total_rounds + 1,
                "segment": segment,
                "recommended_action": recommended_action,
                "evidence": evidence,
                "has_policy_authority": False,
            }
        )
        bindings.append(
            {
                "improvement_episode_id": learning_id,
                "source_decision_episode_id": source_episode_id,
                "source_observed_at": source_observed_at.isoformat().replace("+00:00", "Z"),
                "qualified_at": qualified_at.isoformat().replace("+00:00", "Z"),
                **digests,
            }
        )
    return learnings, bindings


def compile_replay_pack(
    pack: Dict[str, Any], pilot_protocol: Optional[Dict[str, Any]] = None
) -> Tuple[Dict[str, Any], Dict[str, Any]]:
    if not isinstance(pack, dict) or pack.get("schema") != REPLAY_SCHEMA:
        raise ReplayPackError(f"schema must equal {REPLAY_SCHEMA}")
    source = pack.get("source")
    if not isinstance(source, dict):
        raise ReplayPackError("source must be an object")
    company_id = _require_text(source.get("company_id"), "source.company_id")
    exported_at = _parse_timestamp(source.get("exported_at"), "source.exported_at")
    export_digest = _require_digest(
        source.get("decision_story_export_digest"), "source.decision_story_export_digest"
    )
    evidence_class = source.get("evidence_class", HISTORICAL_REPLAY_EVIDENCE_CLASS)
    if evidence_class not in {
        CONTROLLED_SYNTHETIC_EVIDENCE_CLASS,
        HISTORICAL_REPLAY_EVIDENCE_CLASS,
        CUSTOMER_PILOT_EVIDENCE_CLASS,
    }:
        raise ReplayPackError("source.evidence_class is not a supported replay evidence class")
    pilot_protocol_digest = _optional_digest(
        source.get("decision_learning_pilot_protocol_digest"),
        "source.decision_learning_pilot_protocol_digest",
    )
    pilot_id = None
    if evidence_class == CUSTOMER_PILOT_EVIDENCE_CLASS:
        if pilot_protocol is None:
            raise ReplayPackError(
                "customer-pilot replay requires the approved --pilot-protocol input"
            )
        if pilot_protocol_digest is None:
            raise ReplayPackError(
                "customer-pilot replay requires source.decision_learning_pilot_protocol_digest"
            )
        readiness = pilot.build_readiness_report(pilot_protocol)
        if readiness["status"] != "ready_for_baseline_capture":
            raise ReplayPackError("customer-pilot replay requires an approved, frozen pilot protocol")
        if readiness["pilot_protocol_digest"] != pilot_protocol_digest:
            raise ReplayPackError("customer-pilot replay protocol digest does not match the replay source")
        pilot_id = readiness["pilot_id"]
    elif pilot_protocol is not None:
        raise ReplayPackError(
            "--pilot-protocol is reserved for customer-pilot replay evidence; set source.evidence_class accordingly"
        )
    costs = pack.get("costs")
    if not isinstance(costs, dict):
        raise ReplayPackError("costs must be an object")
    for cost in ("base_decision", "qualified_learning_retrieval", "human_override"):
        if _finite_number(costs.get(cost), f"costs.{cost}") < 0.0:
            raise ReplayPackError(f"costs.{cost} cannot be negative")

    raw_cases = pack.get("episodes")
    if not isinstance(raw_cases, list):
        raise ReplayPackError("episodes must be a list")
    scheduled, rounds_by_episode, included_ids = _rounds_for_cases(raw_cases)
    rounds = max(row["round"] for row in scheduled)
    learnings, learning_bindings = _compile_learnings(
        raw_learnings=pack.get("qualified_learnings"),
        cases=raw_cases,
        rounds_by_episode=rounds_by_episode,
        total_rounds=rounds,
    )
    spec = {
        "spec_id": "decision-episode-replay-v1",
        "rounds": rounds,
        "baseline_action": "__case_supplied__",
        "override_regret_threshold": 50.0,
        "costs": {
            name: _finite_number(costs[name], f"costs.{name}")
            for name in ("base_decision", "qualified_learning_retrieval", "human_override")
        },
        "learnings": learnings,
    }
    provenance = {
        "schema": REPLAY_SCHEMA,
        "company_id": company_id,
        "exported_at": exported_at.isoformat().replace("+00:00", "Z"),
        "decision_story_export_digest": export_digest,
        "evidence_class": evidence_class,
        "decision_learning_pilot_protocol_digest": pilot_protocol_digest,
        "decision_learning_pilot_id": pilot_id,
        "replay_pack_digest": _canonical_digest(pack),
        "included_episode_ids": included_ids,
        "included_learning_ids": [learning["id"] for learning in learnings],
        "learning_bindings": learning_bindings,
        "scoring_contract": "mature observed utility plus predeclared counterfactual utility for every sealed alternative",
    }
    return {"spec": spec, "scheduled_decisions": scheduled}, provenance


def run_replay_pack(
    pack: Dict[str, Any], pilot_protocol: Optional[Dict[str, Any]] = None
) -> Dict[str, Any]:
    compiled, provenance = compile_replay_pack(pack, pilot_protocol=pilot_protocol)
    report = benchmark.run_scheduled_benchmark(
        compiled["spec"], compiled["scheduled_decisions"]
    )
    report["replay_provenance"] = provenance
    report["benchmark"] = "company-os-decision-learning-replay"
    report["schema_version"] = REPLAY_SCHEMA
    report["claim_assessment"] = claims.assess_replay(
        evidence_class=provenance["evidence_class"],
        provenance=provenance,
        traces=report["traces"],
    )
    return report


def _load_pack(path: pathlib.Path) -> Dict[str, Any]:
    if path.is_symlink() or not path.is_file():
        raise ReplayPackError(f"{path} is not a regular input file")
    if path.stat().st_size > MAX_INPUT_BYTES:
        raise ReplayPackError(f"{path} exceeds {MAX_INPUT_BYTES} bytes")
    return json.loads(path.read_text(encoding="utf-8"))


def _write_text(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Replay mature Company OS Decision Episodes through paired decision-learning policies"
    )
    parser.add_argument("--input", type=pathlib.Path, required=True)
    parser.add_argument(
        "--pilot-protocol",
        type=pathlib.Path,
        help="approved predeclared pilot protocol, required only for customer-pilot evidence",
    )
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--trace-output", type=pathlib.Path)
    parser.add_argument("--csv-output", type=pathlib.Path)
    parser.add_argument("--quiet", action="store_true")
    args = parser.parse_args(argv)

    pilot_protocol = (
        pilot._load_protocol(args.pilot_protocol) if args.pilot_protocol is not None else None
    )
    report = run_replay_pack(_load_pack(args.input), pilot_protocol=pilot_protocol)
    _write_text(args.output, json.dumps(report, indent=2, sort_keys=True) + "\n")
    if args.trace_output:
        _write_text(
            args.trace_output,
            "".join(json.dumps(row, sort_keys=True) + "\n" for row in report["traces"]),
        )
    if args.csv_output:
        _write_text(args.csv_output, benchmark.round_metrics_csv(report))
    if not args.quiet:
        print(benchmark._render_summary(report))
        print(f"report: {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
