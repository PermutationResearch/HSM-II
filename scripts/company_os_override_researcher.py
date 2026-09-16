#!/usr/bin/env python3
"""Mine exported Decision Stories for repeated, reviewable human overrides.

This is deliberately a read-only research step.  It receives a stable
Decision Story export plus a policy-owner-declared scope, identifies repeated
*enacted* overrides with mature outcome evidence, and writes inert learning
proposal drafts.  It never calls a Company OS mutation route, evaluates a
policy, promotes a proposal, or claims that an observed outcome was caused by
the override.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib.util
import json
import os
import pathlib
import tempfile
import uuid
from datetime import datetime, timezone
from typing import Any, Dict, Iterable, List, Optional, Sequence, Tuple


ROOT = pathlib.Path(__file__).resolve().parents[1]
CLAIMS_PATH = ROOT / "scripts" / "company_os_decision_learning_claims.py"
CLAIMS_SPEC = importlib.util.spec_from_file_location(
    "company_os_decision_learning_claims", CLAIMS_PATH
)
claims = importlib.util.module_from_spec(CLAIMS_SPEC)
assert CLAIMS_SPEC.loader is not None
CLAIMS_SPEC.loader.exec_module(claims)

EXPORT_BUNDLE_SCHEMA = "hsm.company_os.decision_story_export_bundle.v1"
EXPORT_SCHEMA = "hsm.company_os.decision_story_export.v1"
DECISION_STORY_SCHEMA = "hsm.company_os.decision_story.v1"
SCOPE_SCHEMA = "hsm.company_os.override_research_scope.v1"
REPORT_SCHEMA = "hsm.company_os.override_research_report.v1"
EVIDENCE_CLASS = "stable_decision_story_export_research_candidate_not_learning_evidence"
MAX_INPUT_BYTES = 16 * 1024 * 1024
MAX_CANDIDATES = 100


class OverrideResearchError(ValueError):
    """The supplied export or research scope is unsuitable for safe mining."""


def _canonical_json(value: Any) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def canonical_digest(value: Any) -> str:
    return "sha256:" + hashlib.sha256(_canonical_json(value).encode("utf-8")).hexdigest()


def _require_text(value: Any, field: str) -> str:
    if not isinstance(value, str) or not value.strip():
        raise OverrideResearchError(f"{field} must be a non-empty string")
    return value.strip()


def _require_object(value: Any, field: str) -> Dict[str, Any]:
    if not isinstance(value, dict):
        raise OverrideResearchError(f"{field} must be an object")
    return value


def _require_list(value: Any, field: str) -> List[Any]:
    if not isinstance(value, list):
        raise OverrideResearchError(f"{field} must be a list")
    return value


def _parse_timestamp(value: Any, field: str) -> datetime:
    rendered = _require_text(value, field)
    try:
        parsed = datetime.fromisoformat(rendered.replace("Z", "+00:00"))
    except ValueError as error:
        raise OverrideResearchError(f"{field} must be an RFC3339 timestamp") from error
    if parsed.tzinfo is None:
        raise OverrideResearchError(f"{field} must include a timezone")
    return parsed.astimezone(timezone.utc)


def _render_timestamp(value: datetime) -> str:
    return value.astimezone(timezone.utc).isoformat().replace("+00:00", "Z")


def _unique_text(values: Iterable[Any]) -> List[str]:
    return sorted({_require_text(value, "reference") for value in values})


def _validate_scope(value: Any) -> Dict[str, Any]:
    scope = _require_object(value, "research scope")
    unexpected = sorted(
        set(scope).difference(
            {
                "schema",
                "decision_family_ref",
                "decision_key_prefix",
                "target_policy_ref",
                "policy_owner_ref",
                "minimum_supporting_overrides",
                "max_candidates",
            }
        )
    )
    if unexpected:
        raise OverrideResearchError(
            "research scope has unsupported fields: " + ", ".join(unexpected)
        )
    if scope.get("schema") != SCOPE_SCHEMA:
        raise OverrideResearchError(f"research scope.schema must equal {SCOPE_SCHEMA}")
    minimum = scope.get("minimum_supporting_overrides")
    if isinstance(minimum, bool) or not isinstance(minimum, int) or minimum < 2:
        raise OverrideResearchError("minimum_supporting_overrides must be an integer of at least 2")
    max_candidates = scope.get("max_candidates")
    if (
        isinstance(max_candidates, bool)
        or not isinstance(max_candidates, int)
        or not 1 <= max_candidates <= MAX_CANDIDATES
    ):
        raise OverrideResearchError(
            f"max_candidates must be an integer from 1 through {MAX_CANDIDATES}"
        )
    return {
        "schema": SCOPE_SCHEMA,
        "decision_family_ref": _require_text(
            scope.get("decision_family_ref"), "decision_family_ref"
        ),
        "decision_key_prefix": _require_text(
            scope.get("decision_key_prefix"), "decision_key_prefix"
        ),
        "target_policy_ref": _require_text(
            scope.get("target_policy_ref"), "target_policy_ref"
        ),
        "policy_owner_ref": _require_text(
            scope.get("policy_owner_ref"), "policy_owner_ref"
        ),
        "minimum_supporting_overrides": minimum,
        "max_candidates": max_candidates,
    }


def _validate_export_bundle(value: Any) -> Tuple[Dict[str, Any], str, str]:
    bundle = _require_object(value, "Decision Story export bundle")
    if bundle.get("schema") != EXPORT_BUNDLE_SCHEMA:
        raise OverrideResearchError(f"bundle.schema must equal {EXPORT_BUNDLE_SCHEMA}")
    export = _require_object(bundle.get("export"), "bundle.export")
    digest = _require_text(bundle.get("export_digest"), "bundle.export_digest")
    if digest != canonical_digest(export):
        raise OverrideResearchError("Decision Story export digest does not match its export")
    if export.get("schema") != EXPORT_SCHEMA:
        raise OverrideResearchError(f"bundle.export.schema must equal {EXPORT_SCHEMA}")
    source = _require_object(export.get("source"), "bundle.export.source")
    company_id = _require_text(source.get("company_id"), "bundle.export.source.company_id")
    _parse_timestamp(source.get("exported_at"), "bundle.export.source.exported_at")
    if source.get("stable_read_window") is not True:
        raise OverrideResearchError("Decision Story export must have a stable_read_window")
    _require_list(export.get("episodes"), "bundle.export.episodes")
    return export, digest, company_id


def _references(value: Any, field: str) -> List[str]:
    raw = _require_list(value, field)
    return _unique_text(raw)


def _latest_recommendation_before(
    recommendations: List[Any], intervention_at: datetime, episode_id: str
) -> Optional[Dict[str, Any]]:
    eligible = []
    for index, raw in enumerate(recommendations):
        recommendation = _require_object(raw, f"episode {episode_id}.recommendations[{index}]")
        recommended_at = _parse_timestamp(
            recommendation.get("recommended_at"),
            f"episode {episode_id}.recommendations[{index}].recommended_at",
        )
        if recommended_at <= intervention_at:
            eligible.append((recommended_at, index, recommendation))
    if not eligible:
        return None
    return max(eligible, key=lambda item: (item[0], item[1]))[2]


def _mature_outcomes_after_resolution(
    outcomes: List[Any], resolved_at: datetime, episode_id: str
) -> List[Dict[str, Any]]:
    mature = []
    for index, raw in enumerate(outcomes):
        outcome = _require_object(raw, f"episode {episode_id}.outcomes[{index}]")
        if outcome.get("status") != "mature":
            continue
        observed_at = _parse_timestamp(
            outcome.get("observed_at"), f"episode {episode_id}.outcomes[{index}].observed_at"
        )
        if observed_at < resolved_at:
            continue
        evidence_refs = _references(
            outcome.get("evidence_refs"), f"episode {episode_id}.outcomes[{index}].evidence_refs"
        )
        if not evidence_refs:
            continue
        mature.append(
            {
                "observation_id": _require_text(
                    outcome.get("observation_id"),
                    f"episode {episode_id}.outcomes[{index}].observation_id",
                ),
                "observed_at": _render_timestamp(observed_at),
                "summary": _require_text(
                    outcome.get("summary"), f"episode {episode_id}.outcomes[{index}].summary"
                ),
                "evidence_refs": evidence_refs,
                "measures": outcome.get("measures", []),
                "comparison": outcome.get("comparison"),
            }
        )
    return mature


def _missing_context(intervention: Dict[str, Any], episode_id: str, index: int) -> List[Dict[str, Any]]:
    raw_context = _require_list(
        intervention.get("missing_context", []),
        f"episode {episode_id}.interventions[{index}].missing_context",
    )
    normalized = []
    for context_index, raw in enumerate(raw_context):
        context = _require_object(
            raw,
            f"episode {episode_id}.interventions[{index}].missing_context[{context_index}]",
        )
        normalized.append(
            {
                "key": _require_text(
                    context.get("key"),
                    f"episode {episode_id}.interventions[{index}].missing_context[{context_index}].key",
                ),
                "detail": _require_text(
                    context.get("detail"),
                    f"episode {episode_id}.interventions[{index}].missing_context[{context_index}].detail",
                ),
                "evidence_ref": context.get("evidence_ref"),
            }
        )
    return normalized


def _extract_override_evidence(
    export: Dict[str, Any], company_id: str, scope: Dict[str, Any]
) -> Tuple[List[Dict[str, Any]], List[Dict[str, str]]]:
    included_ids = _require_list(
        _require_object(export.get("selection"), "bundle.export.selection").get(
            "included_episode_ids"
        ),
        "bundle.export.selection.included_episode_ids",
    )
    included_ids = _unique_text(included_ids)
    extracted = []
    excluded = []
    seen_episode_ids = set()
    for record_index, raw in enumerate(export["episodes"]):
        record = _require_object(raw, f"bundle.export.episodes[{record_index}]")
        episode_id = _require_text(record.get("episode_id"), f"bundle.export.episodes[{record_index}].episode_id")
        if episode_id in seen_episode_ids:
            raise OverrideResearchError(f"Decision Story export repeats episode {episode_id}")
        seen_episode_ids.add(episode_id)
        if episode_id not in included_ids:
            raise OverrideResearchError(f"Decision Story export record {episode_id} is outside selection")
        episode = _require_object(record.get("episode"), f"episode {episode_id}.episode")
        decision_key = _require_text(episode.get("decision_key"), f"episode {episode_id}.decision_key")
        if not decision_key.startswith(scope["decision_key_prefix"]):
            excluded.append({"episode_id": episode_id, "reason": "decision_key_outside_scope"})
            continue
        story = _require_object(record.get("story"), f"episode {episode_id}.story")
        if story.get("schema") != DECISION_STORY_SCHEMA:
            raise OverrideResearchError(f"episode {episode_id} has an unsupported Decision Story schema")
        if story.get("has_execution_authority") is not False:
            raise OverrideResearchError(f"episode {episode_id} unexpectedly claims execution authority")
        open_document = _require_object(story.get("open"), f"episode {episode_id}.story.open")
        if _require_text(open_document.get("episode_id"), f"episode {episode_id}.story.open.episode_id") != episode_id:
            raise OverrideResearchError(f"episode {episode_id} story identity does not match its record")
        if _require_text(open_document.get("company_id"), f"episode {episode_id}.story.open.company_id") != company_id:
            raise OverrideResearchError(f"episode {episode_id} belongs to a different company")
        policy_version = _require_text(
            open_document.get("policy_version"), f"episode {episode_id}.story.open.policy_version"
        )
        recommendations = _require_list(story.get("recommendations"), f"episode {episode_id}.recommendations")
        interventions = _require_list(story.get("interventions"), f"episode {episode_id}.interventions")
        outcomes = _require_list(story.get("outcomes"), f"episode {episode_id}.outcomes")
        resolution = _require_object(story.get("resolution"), f"episode {episode_id}.resolution")
        resolved_at = _parse_timestamp(resolution.get("decided_at"), f"episode {episode_id}.resolution.decided_at")
        matching_override_found = False
        for intervention_index, raw_intervention in enumerate(interventions):
            intervention = _require_object(
                raw_intervention, f"episode {episode_id}.interventions[{intervention_index}]"
            )
            if intervention.get("kind") != "override":
                continue
            matching_override_found = True
            intervened_at = _parse_timestamp(
                intervention.get("intervened_at"),
                f"episode {episode_id}.interventions[{intervention_index}].intervened_at",
            )
            recommendation = _latest_recommendation_before(
                recommendations, intervened_at, episode_id
            )
            if recommendation is None:
                excluded.append({"episode_id": episode_id, "reason": "override_without_prior_recommendation"})
                continue
            selected_option = _require_text(
                intervention.get("selected_option_key"),
                f"episode {episode_id}.interventions[{intervention_index}].selected_option_key",
            )
            recommended_option = _require_text(
                recommendation.get("option_key"),
                f"episode {episode_id}.recommendations.option_key",
            )
            if selected_option == recommended_option:
                excluded.append({"episode_id": episode_id, "reason": "override_did_not_change_recommendation"})
                continue
            if resolution.get("option_key") != selected_option or resolution.get("mode") not in {
                "human",
                "hybrid",
            }:
                excluded.append({"episode_id": episode_id, "reason": "override_not_enacted_by_resolution"})
                continue
            mature_outcomes = _mature_outcomes_after_resolution(outcomes, resolved_at, episode_id)
            if not mature_outcomes:
                excluded.append({"episode_id": episode_id, "reason": "no_mature_outcome_evidence"})
                continue
            reason_codes = _unique_text(
                _require_list(
                    intervention.get("reason_codes"),
                    f"episode {episode_id}.interventions[{intervention_index}].reason_codes",
                )
            )
            if not reason_codes:
                raise OverrideResearchError(
                    f"episode {episode_id}.interventions[{intervention_index}] needs reason codes"
                )
            context = _missing_context(intervention, episode_id, intervention_index)
            extracted.append(
                {
                    "episode_id": episode_id,
                    "decision_key": decision_key,
                    "policy_version": policy_version,
                    "recommended_option": recommended_option,
                    "selected_option": selected_option,
                    "reason_codes": reason_codes,
                    "missing_context": context,
                    "intervened_at": _render_timestamp(intervened_at),
                    "intervention_evidence_refs": _references(
                        intervention.get("evidence_refs"),
                        f"episode {episode_id}.interventions[{intervention_index}].evidence_refs",
                    ),
                    "mature_outcomes": mature_outcomes,
                }
            )
        if not matching_override_found:
            excluded.append({"episode_id": episode_id, "reason": "no_override_intervention"})
    if set(included_ids) != seen_episode_ids:
        missing = sorted(set(included_ids).difference(seen_episode_ids))
        raise OverrideResearchError(
            "Decision Story export selection lacks records for: " + ", ".join(missing)
        )
    return extracted, _deduplicate_exclusions(excluded)


def _deduplicate_exclusions(rows: List[Dict[str, str]]) -> List[Dict[str, str]]:
    return [
        {"episode_id": episode_id, "reason": reason}
        for episode_id, reason in sorted({(row["episode_id"], row["reason"]) for row in rows})
    ]


def _signature(evidence: Dict[str, Any]) -> Dict[str, Any]:
    return {
        "policy_version": evidence["policy_version"],
        "recommended_option": evidence["recommended_option"],
        "selected_option": evidence["selected_option"],
        "reason_codes": evidence["reason_codes"],
        "missing_context_keys": sorted(
            {context["key"] for context in evidence["missing_context"]}
        ),
    }


def _candidate(
    signature: Dict[str, Any],
    supporting: List[Dict[str, Any]],
    scope: Dict[str, Any],
    export_digest: str,
    generated_at: datetime,
) -> Dict[str, Any]:
    supporting = sorted(supporting, key=lambda row: (row["intervened_at"], row["episode_id"]))
    signature_digest = canonical_digest(signature)
    candidate_id = "override-pattern:" + signature_digest.removeprefix("sha256:")
    proposal_id = str(uuid.uuid5(uuid.NAMESPACE_URL, f"{export_digest}:{candidate_id}"))
    evidence_refs = []
    for row in supporting:
        evidence_refs.append(f"decision-episode:{row['episode_id']}")
        evidence_refs.extend(row["intervention_evidence_refs"])
        for outcome in row["mature_outcomes"]:
            evidence_refs.extend(outcome["evidence_refs"])
    evidence_refs = _unique_text(evidence_refs)
    conditions = list(signature["reason_codes"])
    if signature["missing_context_keys"]:
        conditions.append("missing context: " + ", ".join(signature["missing_context_keys"]))
    condition_text = "; ".join(conditions)
    hypothesis = (
        f"Across {len(supporting)} enacted overrides, operators changed "
        f"{signature['recommended_option']} to {signature['selected_option']} when {condition_text}. "
        "Every supporting episode has mature outcome evidence; independent evaluation is still "
        "required before inferring a causal policy improvement."
    )
    change_summary = (
        f"Evaluate a bounded change to {scope['target_policy_ref']} that captures or checks "
        f"{condition_text} before recommending {signature['recommended_option']}, then compares "
        f"{signature['selected_option']} against the existing policy on fresh cases."
    )
    proposed_at = _render_timestamp(generated_at)
    anchor_episode_id = supporting[0]["episode_id"]
    return {
        "candidate_id": candidate_id,
        "status": "research_candidate_needs_independent_evaluation",
        "decision_family_ref": scope["decision_family_ref"],
        "target_policy_ref": scope["target_policy_ref"],
        "policy_owner_ref": scope["policy_owner_ref"],
        "pattern": signature,
        "supporting_episode_ids": [row["episode_id"] for row in supporting],
        "supporting_overrides": supporting,
        "hypothesis": hypothesis,
        "proposed_change_summary": change_summary,
        "has_policy_authority": False,
        "has_execution_authority": False,
        "inert_learning_proposal_draft": {
            "submission_required": True,
            "anchor_episode_id": anchor_episode_id,
            "submission_note": (
                "An accountable operator must explicitly submit this inert proposal and route it "
                "to independent evaluation. This report never submits it."
            ),
            "command": {
                "command": "propose_learning",
                "body": {
                    "proposal_id": proposal_id,
                    "target_policy_ref": scope["target_policy_ref"],
                    "hypothesis": hypothesis,
                    "change_summary": change_summary,
                    "evidence_refs": evidence_refs,
                    "proposed_at": proposed_at,
                },
            },
        },
    }


def build_report(
    bundle: Dict[str, Any],
    scope: Dict[str, Any],
    *,
    generated_at: Optional[datetime] = None,
) -> Dict[str, Any]:
    """Build a bounded, read-only override-research report from stable evidence."""
    normalized_scope = _validate_scope(scope)
    export, export_digest, company_id = _validate_export_bundle(bundle)
    timestamp = (generated_at or datetime.now(timezone.utc)).astimezone(timezone.utc)
    extracted, excluded = _extract_override_evidence(export, company_id, normalized_scope)
    groups: Dict[str, Tuple[Dict[str, Any], List[Dict[str, Any]]]] = {}
    for evidence in extracted:
        signature = _signature(evidence)
        key = _canonical_json(signature)
        groups.setdefault(key, (signature, []))[1].append(evidence)
    candidates = []
    suppression_reasons = []
    for _, (signature, supporting) in sorted(groups.items()):
        distinct_support = {}
        for evidence in supporting:
            existing = distinct_support.get(evidence["episode_id"])
            if existing is None or evidence["intervened_at"] > existing["intervened_at"]:
                distinct_support[evidence["episode_id"]] = evidence
        supporting = list(distinct_support.values())
        if len(supporting) < normalized_scope["minimum_supporting_overrides"]:
            suppression_reasons.append("insufficient_distinct_episode_support")
            suppression_reasons.append("insufficient_repeated_support")
            continue
        candidates.append(
            _candidate(signature, supporting, normalized_scope, export_digest, timestamp)
        )
    if not extracted:
        suppression_reasons.append("no_eligible_enacted_overrides_with_mature_outcome")
    if len(candidates) > normalized_scope["max_candidates"]:
        candidates = candidates[: normalized_scope["max_candidates"]]
        suppression_reasons.append("candidate_limit_reached")
    assessment = claims.assess_override_research(
        company_id=company_id,
        export_digest=export_digest,
        candidate_count=len(candidates),
    )
    report = {
        "schema": REPORT_SCHEMA,
        "evidence_class": EVIDENCE_CLASS,
        "generated_at": _render_timestamp(timestamp),
        "source": {
            "company_id": company_id,
            "decision_story_export_digest": export_digest,
            "stable_read_window": True,
            "included_episode_ids": export["selection"]["included_episode_ids"],
        },
        "research_scope": normalized_scope,
        "researcher_assertions": {
            "read_only": True,
            "automatic_policy_promotion": False,
            "automatic_execution": False,
            "outcome_causality_established": False,
        },
        "candidates": candidates,
        "excluded_episodes": excluded,
        "candidate_suppression_reasons": sorted(set(suppression_reasons)),
        "claim_assessment": assessment,
    }
    report["report_digest"] = canonical_digest(report)
    return report


def _read_json(path: pathlib.Path, field: str) -> Dict[str, Any]:
    try:
        raw = path.read_bytes()
    except OSError as error:
        raise OverrideResearchError(f"cannot read {field}: {error}") from error
    if len(raw) > MAX_INPUT_BYTES:
        raise OverrideResearchError(f"{field} exceeds {MAX_INPUT_BYTES} bytes")
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise OverrideResearchError(f"{field} is not valid UTF-8 JSON") from error
    return _require_object(value, field)


def _write_json(path: pathlib.Path, value: Dict[str, Any]) -> None:
    if path.exists() and path.is_symlink():
        raise OverrideResearchError(f"refusing to write through symlink {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    descriptor, temporary_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent, text=True)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            handle.write(json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary_name, path)
    except Exception:
        try:
            os.unlink(temporary_name)
        except FileNotFoundError:
            pass
        raise


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Mine stable Company OS Decision Stories for repeated override research candidates"
    )
    parser.add_argument("--input", type=pathlib.Path, required=True, help="Decision Story export bundle")
    parser.add_argument("--scope", type=pathlib.Path, required=True, help="Policy-owner-declared research scope")
    parser.add_argument("--output", type=pathlib.Path, required=True)
    parser.add_argument("--generated-at", help="RFC3339 timestamp; useful for deterministic review")
    args = parser.parse_args(argv)
    try:
        report = build_report(
            _read_json(args.input, "--input"),
            _read_json(args.scope, "--scope"),
            generated_at=(
                _parse_timestamp(args.generated_at, "--generated-at")
                if args.generated_at
                else None
            ),
        )
        _write_json(args.output, report)
    except OverrideResearchError as error:
        parser.error(str(error))
    print(f"report: {args.output}")
    print(f"report_digest: {report['report_digest']}")
    print(f"research_candidates: {len(report['candidates'])}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
