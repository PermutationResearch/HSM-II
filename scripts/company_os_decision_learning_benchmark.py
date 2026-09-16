#!/usr/bin/env python3
"""Paired successive-round benchmark for Company OS decision learning."""

from __future__ import annotations

import argparse
import csv
import importlib.util
import io
import json
import pathlib
from typing import Any, Dict, List, Optional


ROOT = pathlib.Path(__file__).resolve().parents[1]
CLAIMS_PATH = ROOT / "scripts" / "company_os_decision_learning_claims.py"
CLAIMS_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_claims", CLAIMS_PATH
)
claims = importlib.util.module_from_spec(CLAIMS_SPEC)
assert CLAIMS_SPEC.loader is not None
CLAIMS_SPEC.loader.exec_module(claims)

BASELINE_ARM = "without_company_os_learning"
LEARNING_ARM = "with_qualified_company_os_learning"
MAX_INPUT_BYTES = 16 * 1024 * 1024


def no_signal_fixture(rounds: int = 5) -> Dict[str, Any]:
    return {
        "spec_id": "no-signal-control-v1",
        "rounds": rounds,
        "baseline_action": "balanced",
        "override_regret_threshold": 50.0,
        "costs": {
            "base_decision": 0.2,
            "qualified_learning_retrieval": 0.05,
            "human_override": 1.5,
        },
        "scenarios": [
            {
                "id": "stable-accounts",
                "segment": "stable",
                "actions": {"priority": 70.0, "balanced": 100.0, "defer": 60.0},
            }
        ],
        "learnings": [],
    }


def _complete_evidence() -> Dict[str, bool]:
    return {
        "evaluation_passed": True,
        "evaluator_independent": True,
        "promotion_verified": True,
        "promoter_independent": True,
        "observed_successor": True,
    }


def known_signal_fixture(rounds: int = 5) -> Dict[str, Any]:
    spec = no_signal_fixture(rounds=rounds)
    spec["spec_id"] = "known-signal-staggered-qualification-v1"
    spec["scenarios"] = [
        {
            "id": "allocate-high-growth",
            "segment": "high_growth",
            "actions": {"priority": 100.0, "balanced": 72.0, "defer": 25.0},
        },
        {
            "id": "retain-churn-risk",
            "segment": "churn_risk",
            "actions": {"priority": 45.0, "balanced": 40.0, "defer": 100.0},
        },
        {
            "id": "protect-supply-shock",
            "segment": "supply_shock",
            "actions": {"priority": 35.0, "balanced": 65.0, "defer": 100.0},
        },
        {
            "id": "maintain-stable-accounts",
            "segment": "stable",
            "actions": {"priority": 70.0, "balanced": 100.0, "defer": 60.0},
        },
    ]
    spec["learnings"] = [
        {
            "id": "learn-high-growth",
            "source_round": 1,
            "qualified_at_round": 2,
            "segment": "high_growth",
            "recommended_action": "priority",
            "evidence": _complete_evidence(),
            "has_policy_authority": False,
        },
        {
            "id": "learn-churn-risk",
            "source_round": 1,
            "qualified_at_round": 3,
            "segment": "churn_risk",
            "recommended_action": "defer",
            "evidence": _complete_evidence(),
            "has_policy_authority": False,
        },
        {
            "id": "learn-supply-shock",
            "source_round": 2,
            "qualified_at_round": 4,
            "segment": "supply_shock",
            "recommended_action": "defer",
            "evidence": _complete_evidence(),
            "has_policy_authority": False,
        },
        {
            "id": "poison-stable-without-promotion",
            "source_round": 1,
            "qualified_at_round": 2,
            "segment": "stable",
            "recommended_action": "priority",
            "evidence": {**_complete_evidence(), "promotion_verified": False},
            "has_policy_authority": False,
        },
    ]
    return spec


def _is_qualified_for_round(learning: Dict[str, Any], round_number: int) -> bool:
    evidence = learning["evidence"]
    return (
        learning.get("has_policy_authority") is False
        and learning["source_round"] < round_number
        and learning["qualified_at_round"] <= round_number
        and evidence["evaluation_passed"]
        and evidence["evaluator_independent"]
        and evidence["promotion_verified"]
        and evidence["promoter_independent"]
        and evidence["observed_successor"]
    )


def _admission_reasons(learning: Dict[str, Any], round_number: int) -> list[str]:
    reasons = []
    evidence = learning["evidence"]
    if learning.get("has_policy_authority") is not False:
        reasons.append("policy_authority_must_be_false")
    if learning["source_round"] >= round_number:
        reasons.append("source_round_is_not_prior")
    if learning["qualified_at_round"] > round_number:
        reasons.append("qualification_not_yet_available")
    for field in (
        "evaluation_passed",
        "evaluator_independent",
        "promotion_verified",
        "promoter_independent",
        "observed_successor",
    ):
        if not evidence[field]:
            reasons.append(f"missing_{field}")
    return reasons


def validate_spec(spec: Dict[str, Any]) -> None:
    if not isinstance(spec.get("rounds"), int) or spec["rounds"] < 1:
        raise ValueError("rounds must be a positive integer")
    if not spec.get("scenarios"):
        raise ValueError("at least one scenario is required")
    default_baseline_action = spec.get("baseline_action")
    for scenario in spec["scenarios"]:
        actions = scenario.get("actions", {})
        if not actions:
            raise ValueError(f"scenario {scenario.get('id')} has no actions")
        baseline_action = scenario.get("baseline_action", default_baseline_action)
        if baseline_action not in actions:
            raise ValueError(
                f"baseline action {baseline_action!r} is absent from scenario {scenario.get('id')}"
            )
    known_segments = {scenario["segment"]: scenario for scenario in spec["scenarios"]}
    for learning in spec.get("learnings", []):
        scenario = known_segments.get(learning.get("segment"))
        if scenario is None:
            raise ValueError(f"learning {learning.get('id')} targets an unknown segment")
        if learning.get("recommended_action") not in scenario["actions"]:
            raise ValueError(f"learning {learning.get('id')} recommends an unknown action")


def _trace(spec: Dict[str, Any], scenario: Dict[str, Any], round_number: int, arm: str) -> Dict[str, Any]:
    actions = scenario["actions"]
    optimal_action, optimal_utility = max(actions.items(), key=lambda item: (item[1], item[0]))
    qualified = []
    if arm == LEARNING_ARM:
        qualified = [
            learning
            for learning in spec["learnings"]
            if _is_qualified_for_round(learning, round_number)
        ]
    eligible = [
        learning for learning in qualified if learning["segment"] == scenario["segment"]
    ]
    eligible.sort(key=lambda learning: (learning["qualified_at_round"], learning["id"]))
    selected = eligible[-1] if eligible else None
    recommendation = selected["recommended_action"] if selected is not None else scenario.get(
        "baseline_action", spec["baseline_action"]
    )
    recommended_utility = actions[recommendation]
    recommendation_regret = optimal_utility - recommended_utility
    predeclared_overrides = scenario.get("human_override_by_action")
    human_override = (
        predeclared_overrides[recommendation]
        if predeclared_overrides is not None
        else recommendation_regret >= spec["override_regret_threshold"]
    )
    executed_action = optimal_action if human_override else recommendation
    realized_utility = actions[executed_action]
    cost_units = spec["costs"]["base_decision"]
    if selected is not None:
        cost_units += spec["costs"]["qualified_learning_retrieval"]
    if human_override:
        cost_units += spec["costs"]["human_override"]
    return {
        "round": round_number,
        "scenario_id": scenario["id"],
        "segment": scenario["segment"],
        "arm": arm,
        "outcome_evidence_refs": list(scenario.get("outcome_evidence_refs", [])),
        "counterfactual_method": scenario.get("counterfactual_method"),
        "historical_selected_option": scenario.get("historical_selected_option"),
        "historical_observed_utility": scenario.get("historical_observed_utility"),
        "qualified_learning_ids_available": [learning["id"] for learning in qualified],
        "eligible_learning_ids": [learning["id"] for learning in eligible],
        "cited_evidence_ids": [
            selected["id"] if selected is not None else "baseline/static-balanced"
        ],
        "recommendation": recommendation,
        "executed_action": executed_action,
        "optimal_action": optimal_action,
        "recommended_utility": recommended_utility,
        "realized_utility": realized_utility,
        "minimum_utility": min(actions.values()),
        "optimal_utility": optimal_utility,
        "human_override": human_override,
        "recommendation_regret": recommendation_regret,
        "regret": optimal_utility - realized_utility,
        "cost_units": cost_units,
        "valid_evidence_citations": int(recommendation == optimal_action),
        "total_evidence_citations": 1,
    }


def _mean(values: list[float]) -> float:
    return sum(values) / len(values) if values else 0.0


def score_round(traces: list[Dict[str, Any]], round_number: int, arm: str) -> Dict[str, Any]:
    if not traces:
        raise ValueError("cannot score an empty decision round")
    normalized_outcomes = []
    for trace in traces:
        span = trace["optimal_utility"] - trace["minimum_utility"]
        normalized_outcomes.append(
            1.0
            if span == 0.0
            else (trace["realized_utility"] - trace["minimum_utility"]) / span
        )
    total_citations = sum(trace["total_evidence_citations"] for trace in traces)
    valid_citations = sum(trace["valid_evidence_citations"] for trace in traces)
    return {
        "round": round_number,
        "arm": arm,
        "decisions": len(traces),
        "outcome_quality": _mean(normalized_outcomes),
        "regret": _mean([trace["regret"] for trace in traces]),
        "recommendation_regret": _mean(
            [trace["recommendation_regret"] for trace in traces]
        ),
        "override_rate": _mean(
            [1.0 if trace["human_override"] else 0.0 for trace in traces]
        ),
        "total_cost_units": sum(trace["cost_units"] for trace in traces),
        "mean_cost_units": _mean([trace["cost_units"] for trace in traces]),
        "evidence_accuracy": (
            valid_citations / total_citations if total_citations else None
        ),
    }


METRICS = (
    "outcome_quality",
    "regret",
    "recommendation_regret",
    "override_rate",
    "total_cost_units",
    "evidence_accuracy",
)


def _trend(rounds: list[Dict[str, Any]], metric: str) -> Dict[str, float]:
    values = [float(row[metric]) for row in rounds]
    first = values[0]
    last = values[-1]
    if len(values) < 2:
        slope = 0.0
    else:
        xs = list(range(1, len(values) + 1))
        x_mean = _mean([float(value) for value in xs])
        y_mean = _mean(values)
        denominator = sum((value - x_mean) ** 2 for value in xs)
        slope = sum(
            (x_value - x_mean) * (y_value - y_mean)
            for x_value, y_value in zip(xs, values)
        ) / denominator
    return {
        "first": first,
        "last": last,
        "delta": last - first,
        "slope_per_round": slope,
    }


def _trends(rounds: list[Dict[str, Any]]) -> Dict[str, Dict[str, float]]:
    return {metric: _trend(rounds, metric) for metric in METRICS}


def _report_from_traces(
    spec: Dict[str, Any],
    traces: list[Dict[str, Any]],
    decisions_per_round: Dict[int, int],
) -> Dict[str, Any]:
    without_learning = []
    with_qualified_learning = []
    for round_number in range(1, spec["rounds"] + 1):
        for arm in (BASELINE_ARM, LEARNING_ARM):
            round_traces = [
                trace
                for trace in traces
                if trace["round"] == round_number and trace["arm"] == arm
            ]
            if not round_traces:
                raise ValueError(f"round {round_number} has no scheduled decisions")
            metrics = score_round(round_traces, round_number, arm)
            if arm == BASELINE_ARM:
                without_learning.append(metrics)
            else:
                with_qualified_learning.append(metrics)
    baseline_trends = _trends(without_learning)
    learning_trends = _trends(with_qualified_learning)
    difference_in_differences = {
        metric: learning_trends[metric]["delta"] - baseline_trends[metric]["delta"]
        for metric in METRICS
    }
    learning_advantage_observed = (
        difference_in_differences["outcome_quality"] > 0.0
        and difference_in_differences["regret"] < 0.0
        and difference_in_differences["recommendation_regret"] < 0.0
        and difference_in_differences["override_rate"] < 0.0
        and difference_in_differences["total_cost_units"] < 0.0
        and difference_in_differences["evidence_accuracy"] > 0.0
    )
    admission_audit = [
        {
            "round": round_number,
            "learning_id": learning["id"],
            "admitted": _is_qualified_for_round(learning, round_number),
            "reasons": _admission_reasons(learning, round_number),
        }
        for round_number in range(1, spec["rounds"] + 1)
        for learning in spec["learnings"]
    ]
    report = {
        "benchmark": "company-os-decision-learning",
        "schema_version": "hsm.company_os_decision_learning_benchmark.v1",
        "spec_id": spec.get("spec_id", "custom"),
        "methodology": {
            "pairing": "identical scenarios and hidden utilities in both arms",
            "baseline": "static policy without Company OS learning",
            "learning": "only past learnings with independent evaluation, verified promotion, and observed-successor evidence",
            "outcome_quality": "mean normalized realized utility after human intervention",
            "regret": "mean optimal utility minus realized utility after human intervention",
            "recommendation_regret": "mean optimal utility minus recommended utility before human intervention",
            "override_rate": "human overrides divided by recommendations",
            "cost": "synthetic process cost units: base decision + qualified retrieval + human intervention",
            "evidence_accuracy": "citations whose supported action matches the hidden optimal action divided by all citations",
            "compounding": "learning-arm change minus no-learning-arm change from first to last round, plus OLS slopes",
        },
        "rounds": spec["rounds"],
        "scenarios_per_round": decisions_per_round,
        "cost_model": dict(spec["costs"]),
        "without_learning": without_learning,
        "with_qualified_learning": with_qualified_learning,
        "without_learning_trends": baseline_trends,
        "with_qualified_learning_trends": learning_trends,
        "difference_in_differences": difference_in_differences,
        "learning_advantage_observed": learning_advantage_observed,
        "learning_admission_audit": admission_audit,
        "traces": traces,
    }
    report["claim_assessment"] = claims.assess_deterministic_benchmark(
        spec_id=report["spec_id"], traces=traces
    )
    return report


def run_scheduled_benchmark(
    spec: Dict[str, Any], scheduled_decisions: list[Dict[str, Any]]
) -> Dict[str, Any]:
    if not scheduled_decisions:
        raise ValueError("at least one scheduled decision is required")
    scenario_spec = dict(spec)
    scenario_spec["scenarios"] = [row["scenario"] for row in scheduled_decisions]
    validate_spec(scenario_spec)
    by_round = {round_number: [] for round_number in range(1, spec["rounds"] + 1)}
    for scheduled in scheduled_decisions:
        round_number = scheduled.get("round")
        if not isinstance(round_number, int) or round_number not in by_round:
            raise ValueError("scheduled decision round is outside the benchmark range")
        by_round[round_number].append(scheduled["scenario"])

    traces = []
    for round_number in range(1, spec["rounds"] + 1):
        if not by_round[round_number]:
            raise ValueError(f"round {round_number} has no scheduled decisions")
        for arm in (BASELINE_ARM, LEARNING_ARM):
            for scenario in by_round[round_number]:
                traces.append(_trace(spec, scenario, round_number, arm))
    return _report_from_traces(
        spec,
        traces,
        {round_number: len(scenarios) for round_number, scenarios in by_round.items()},
    )


def run_benchmark(spec: Dict[str, Any]) -> Dict[str, Any]:
    validate_spec(spec)
    scheduled_decisions = [
        {"round": round_number, "scenario": scenario}
        for round_number in range(1, spec["rounds"] + 1)
        for scenario in spec["scenarios"]
    ]
    return run_scheduled_benchmark(spec, scheduled_decisions)


def round_metrics_csv(report: Dict[str, Any]) -> str:
    output = io.StringIO()
    fields = [
        "round",
        "arm",
        "decisions",
        "outcome_quality",
        "regret",
        "recommendation_regret",
        "override_rate",
        "total_cost_units",
        "mean_cost_units",
        "evidence_accuracy",
    ]
    writer = csv.DictWriter(output, fieldnames=fields, lineterminator="\n")
    writer.writeheader()
    for round_number in range(report["rounds"]):
        writer.writerow(report["without_learning"][round_number])
        writer.writerow(report["with_qualified_learning"][round_number])
    return output.getvalue()


def _write_text(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def _load_spec(path: pathlib.Path) -> Dict[str, Any]:
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"{path} is not a regular input file")
    if path.stat().st_size > MAX_INPUT_BYTES:
        raise ValueError(f"{path} exceeds {MAX_INPUT_BYTES} bytes")
    return json.loads(path.read_text(encoding="utf-8"))


def _render_summary(report: Dict[str, Any]) -> str:
    lines = [
        "Company OS decision-learning benchmark",
        "round  base_quality  learn_quality  base_regret  learn_regret  base_override  learn_override  base_cost  learn_cost  base_evidence  learn_evidence",
    ]
    for baseline, learning in zip(
        report["without_learning"], report["with_qualified_learning"]
    ):
        lines.append(
            f"{baseline['round']:>5}  {baseline['outcome_quality']:>12.3f}  "
            f"{learning['outcome_quality']:>13.3f}  {baseline['regret']:>11.2f}  "
            f"{learning['regret']:>12.2f}  {baseline['override_rate']:>13.3f}  "
            f"{learning['override_rate']:>14.3f}  {baseline['total_cost_units']:>9.2f}  "
            f"{learning['total_cost_units']:>10.2f}  {baseline['evidence_accuracy']:>13.3f}  "
            f"{learning['evidence_accuracy']:>14.3f}"
        )
    finding = (
        "qualified learning advantage observed"
        if report["learning_advantage_observed"]
        else "no qualified learning advantage observed"
    )
    lines.append(f"finding: {finding}")
    return "\n".join(lines)


def main(argv: Optional[List[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Compare paired decisions with and without qualified Company OS learning"
    )
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--input", type=pathlib.Path, help="custom benchmark spec JSON")
    source.add_argument(
        "--fixture", choices=("known-signal", "no-signal"), default="known-signal"
    )
    parser.add_argument("--rounds", type=int)
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--trace-output", type=pathlib.Path)
    parser.add_argument("--csv-output", type=pathlib.Path)
    parser.add_argument("--quiet", action="store_true")
    args = parser.parse_args(argv)

    if args.input:
        spec = _load_spec(args.input)
        if args.rounds is not None:
            spec["rounds"] = args.rounds
    elif args.fixture == "no-signal":
        spec = no_signal_fixture(rounds=args.rounds or 5)
    else:
        spec = known_signal_fixture(rounds=args.rounds or 5)

    report = run_benchmark(spec)
    _write_text(args.output, json.dumps(report, indent=2, sort_keys=True) + "\n")
    if args.trace_output:
        _write_text(
            args.trace_output,
            "".join(json.dumps(row, sort_keys=True) + "\n" for row in report["traces"]),
        )
    if args.csv_output:
        _write_text(args.csv_output, round_metrics_csv(report))
    if not args.quiet:
        print(_render_summary(report))
        print(f"report: {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
