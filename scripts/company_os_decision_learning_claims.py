"""Claim-boundary assessments for Company OS decision-learning artifacts.

Producing code can attest only to the structural lineage it can inspect.  It
cannot self-award decision-effectiveness, business-effectiveness, ROI, or a
recursive-self-improvement claim; those require an independent assessment of
the broader protocol and outcomes.
"""

from __future__ import annotations

from typing import Any, Dict, Iterable, List


CLAIM_CONTRACT = "hsm.company_os.decision_learning_claim_contract.v1"
LEVEL_NONE = "none"
LEVEL_STRUCTURAL = "structural"
STRUCTURAL_PROHIBITED_CLAIMS = [
    "decision-effective",
    "business-effective",
    "customer ROI or savings",
    "recursive self-improvement",
]


def _unique(values: Iterable[str]) -> List[str]:
    return sorted({value for value in values if isinstance(value, str) and value})


def assess_deterministic_benchmark(
    *, spec_id: str, traces: List[Dict[str, Any]]
) -> Dict[str, Any]:
    """Label a hidden-utility fixture without mistaking it for live evidence."""
    reused = _unique(
        cited
        for trace in traces
        if trace.get("arm") == "with_qualified_company_os_learning"
        for cited in trace.get("cited_evidence_ids", [])
        if cited != "baseline/static-balanced"
    )
    return {
        "claim_contract": CLAIM_CONTRACT,
        "earned_claim_level": LEVEL_NONE,
        "evidence_class": "controlled_synthetic_benchmark_not_operational_evidence",
        "scope": f"deterministic hidden-utility fixture {spec_id}",
        "lineage_completeness": "unavailable_outside_fixture",
        "fixture_reused_qualified_learning_ids": reused,
        "permitted_claim": (
            "The fixture exercises the learning-consumer mechanism; it does not establish "
            "an operational Company OS learning loop or a customer outcome."
        ),
        "prohibited_claims": STRUCTURAL_PROHIBITED_CLAIMS + ["structural operational claim"],
    }


def assess_pilot_protocol(*, pilot_id: str, status: str) -> Dict[str, Any]:
    """Keep a predeclared protocol distinct from outcome evidence."""
    return {
        "claim_contract": CLAIM_CONTRACT,
        "earned_claim_level": LEVEL_NONE,
        "evidence_class": "predeclared_protocol_not_customer_outcome_evidence",
        "scope": f"predeclared pilot protocol {pilot_id}",
        "lineage_completeness": "not_applicable_before_decision_collection",
        "permitted_claim": (
            "The protocol is approved for baseline capture only."
            if status == "ready_for_baseline_capture"
            else "The protocol is a draft measurement commitment only."
        ),
        "prohibited_claims": STRUCTURAL_PROHIBITED_CLAIMS + ["structural operational claim"],
    }


def assess_override_research(
    *, company_id: str, export_digest: str, candidate_count: int
) -> Dict[str, Any]:
    """Keep repeated override patterns distinct from evaluated policy learning."""
    return {
        "claim_contract": CLAIM_CONTRACT,
        "earned_claim_level": LEVEL_NONE,
        "evidence_class": "stable_decision_story_export_research_candidate_not_learning_evidence",
        "scope": f"stable Decision Story export {export_digest} for company {company_id}",
        "lineage_completeness": "candidate evidence only; evaluation, promotion, successor, and reuse are absent",
        "candidate_count": candidate_count,
        "permitted_claim": (
            "The report identifies repeated, enacted human overrides with mature outcome evidence "
            "as research candidates for independent evaluation."
        ),
        "prohibited_claims": STRUCTURAL_PROHIBITED_CLAIMS + ["structural operational claim"],
    }


def assess_replay(
    *, evidence_class: str, provenance: Dict[str, Any], traces: List[Dict[str, Any]]
) -> Dict[str, Any]:
    """Return the highest claim level a replay can attest from its own lineage."""
    bindings = {
        binding.get("improvement_episode_id"): binding
        for binding in provenance.get("learning_bindings", [])
        if isinstance(binding, dict) and isinstance(binding.get("improvement_episode_id"), str)
    }
    citations: Dict[str, List[str]] = {learning_id: [] for learning_id in bindings}
    eligible = set()
    for trace in traces:
        if trace.get("arm") != "with_qualified_company_os_learning":
            continue
        scenario_id = trace.get("scenario_id")
        if not isinstance(scenario_id, str):
            continue
        eligible.update(
            learning_id
            for learning_id in trace.get("eligible_learning_ids", [])
            if isinstance(learning_id, str)
        )
        for learning_id in trace.get("cited_evidence_ids", []):
            if learning_id in bindings:
                citations[learning_id].append(scenario_id)
    cited_ids = _unique(
        learning_id for learning_id, episode_ids in citations.items() if episode_ids
    )
    required_binding_fields = (
        "source_decision_episode_id",
        "source_outcome_document_digest",
        "source_learning_document_digest",
        "evaluation_digest",
        "promotion_digest",
        "successor_digest",
    )
    lineage = []
    for learning_id in sorted(bindings):
        binding = bindings[learning_id]
        missing = [field for field in required_binding_fields if not binding.get(field)]
        lineage.append(
            {
                "candidate_policy_delta_id": learning_id,
                "motivating_decision_episode_id": binding.get("source_decision_episode_id"),
                "source_outcome_document_digest": binding.get("source_outcome_document_digest"),
                "candidate_policy_delta_digest": binding.get("source_learning_document_digest"),
                "independent_evaluation_digest": binding.get("evaluation_digest"),
                "promotion_version_identity": binding.get("promotion_digest"),
                "observed_successor_digest": binding.get("successor_digest"),
                "later_citation_episode_ids": _unique(citations[learning_id]),
                "missing_required_lineage_fields": missing,
            }
        )
    cited_lineages_complete = bool(cited_ids) and all(
        not row["missing_required_lineage_fields"]
        for row in lineage
        if row["candidate_policy_delta_id"] in cited_ids
    )
    earned_level = LEVEL_STRUCTURAL if cited_lineages_complete else LEVEL_NONE
    return {
        "claim_contract": CLAIM_CONTRACT,
        "earned_claim_level": earned_level,
        "evidence_class": evidence_class,
        "scope": "the immutable replay pack and its included Decision Episodes only",
        "lineage_completeness": (
            "complete_for_cited_reuse" if cited_lineages_complete else "partial_or_no_cited_reuse"
        ),
        "lineage": lineage,
        "eligible_but_uncited_learning_ids": _unique(eligible.difference(cited_ids)),
        "trajectory_coverage": {
            "rejected_candidates": "not represented by replay.v1",
            "rollbacks": "not represented by replay.v1",
            "regressions": "reported only through included replay outcomes",
            "excluded_episodes": "not represented by replay.v1",
        },
        "permitted_claim": (
            "The replay records governed learning reuse with exact cited lineage."
            if earned_level == LEVEL_STRUCTURAL
            else "The replay did not establish a complete governed-learning reuse lineage."
        ),
        "prohibited_claims": STRUCTURAL_PROHIBITED_CLAIMS,
        "next_level_requirements": [
            "independent review of held-out or temporally fresh comparable cases",
            "matched information, tools, model, token, latency, and monetary budgets",
            "treatment-blinded evaluator, leakage checks, predefined failure thresholds, and uncertainty reporting",
            "real production outcomes and total value/cost/constraint evidence for any business-effective claim",
        ],
    }
