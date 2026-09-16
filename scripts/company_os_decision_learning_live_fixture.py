#!/usr/bin/env python3
"""Run a disposable end-to-end Decision Learning lineage fixture.

This is intentionally a *controlled synthetic mechanism proof*.  It creates a
fixture company through the live HTTP API, records a mature source Decision
Episode, seeds the canonical evaluator/promotion/successor ledgers only in the
caller-supplied disposable database, binds that evidence through public HTTP
routes, and records two later comparable Decision Episodes that cite the
qualified Improvement Episode.  The script then uses the stable Decision Story
export and paired replay adapters already in this repository.

It never writes plaintext tokens to an artifact.  The caller supplies the
fixture lane's local administrator URL through
``HSM_DECISION_LEARNING_FIXTURE_SEED_DATABASE_URL`` only for the synthetic
canonical-ledger seed.  The operating ``hsm_company_os`` database is rejected
explicitly.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import subprocess
import sys
import time
import uuid
from datetime import datetime, timedelta, timezone
from typing import Any
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen


ROOT = pathlib.Path(__file__).resolve().parents[1]
PSQL_DEFAULT = "/opt/homebrew/opt/postgresql@16/bin/psql"


class FixtureError(RuntimeError):
    """The live fixture cannot establish its required evidence contract."""


def stage(message: str) -> None:
    """Emit a secret-free progress marker for a potentially slow live proof."""
    print(f"[decision-learning-fixture] {message}", file=sys.stderr, flush=True)


def digest(character: str) -> str:
    return "sha256:" + character * 64


def stamp(value: datetime) -> str:
    return value.astimezone(timezone.utc).isoformat(timespec="milliseconds").replace(
        "+00:00", "Z"
    )


def redact(value: Any) -> Any:
    if isinstance(value, dict):
        return {
            key: "<redacted>" if key in {"token", "principal_token"} else redact(item)
            for key, item in value.items()
        }
    if isinstance(value, list):
        return [redact(item) for item in value]
    return value


class Api:
    def __init__(self, base_url: str, transport_bearer: str, transcript: list[dict[str, Any]]):
        self.base_url = base_url.rstrip("/")
        self.transport_bearer = transport_bearer
        self.transcript = transcript

    def request(
        self,
        method: str,
        path: str,
        *,
        principal: str | None = None,
        body: dict[str, Any] | None = None,
        idempotency_key: str | None = None,
    ) -> dict[str, Any]:
        headers = {
            "Accept": "application/json",
            "Authorization": f"Bearer {self.transport_bearer}",
        }
        if principal:
            headers["x-hsm-principal-token"] = principal
        if idempotency_key:
            headers["Idempotency-Key"] = idempotency_key
        data = None
        if body is not None:
            headers["Content-Type"] = "application/json"
            data = json.dumps(body, separators=(",", ":")).encode("utf-8")
        request = Request(self.base_url + path, method=method, headers=headers, data=data)
        try:
            with urlopen(request, timeout=30) as response:
                status = response.status
                raw = response.read()
        except HTTPError as error:
            status = error.code
            raw = error.read()
        try:
            payload = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            preview = raw.decode("utf-8", errors="replace")[:500]
            raise FixtureError(
                f"{method} {path} returned non-JSON HTTP {status}: {preview!r}"
            ) from error
        self.transcript.append(
            {"method": method, "path": path, "status": status, "response": redact(payload)}
        )
        if not 200 <= status < 300:
            raise FixtureError(f"{method} {path} returned HTTP {status}: {payload}")
        if not isinstance(payload, dict):
            raise FixtureError(f"{method} {path} returned a non-object JSON payload")
        return payload


def decision_open(
    company_id: str, episode_id: str, opened_at: datetime, horizon_at: datetime, question: str
) -> dict[str, Any]:
    return {
        "decision_key": f"synthetic-capacity-{episode_id}",
        "open": {
            "episode_id": episode_id,
            "company_id": company_id,
            "task_id": None,
            "goal_id": None,
            "dri_ref": "owner",
            "opened_by": "owner",
            "question": question,
            "objective": "Maximize declared synthetic allocation utility.",
            "expected_outcomes": [
                {
                    "metric": "allocation_utility",
                    "direction": "increase",
                    "target": None,
                    "evaluation_note": "Controlled fixture utility; not customer evidence.",
                }
            ],
            "alternatives": [
                {"key": "priority", "label": "Prioritize high-value allocation"},
                {"key": "balanced", "label": "Keep balanced allocation"},
                {"key": "defer", "label": "Defer allocation"},
            ],
            "context_digest": digest("1"),
            "policy_version": "capacity.synthetic.v1",
            "policy_digest": digest("2"),
            "outcome_horizon_at": stamp(horizon_at),
            "opened_at": stamp(opened_at),
        },
    }


def recommendation(option: str, recommended_at: datetime, evidence_ref: str) -> dict[str, Any]:
    return {
        "command": "record_recommendation",
        "body": {
            "option_key": option,
            "rationale": "Controlled fixture recommendation with explicit evidence lineage.",
            "confidence": 0.86,
            "evidence_refs": [evidence_ref],
            "recommended_at": stamp(recommended_at),
        },
    }


def resolution(option: str, decided_at: datetime) -> dict[str, Any]:
    # Automated resolution is the contract-compliant way to accept this exact
    # recommendation without manufacturing a human intervention event.
    return {
        "command": "resolve",
        "body": {
            "option_key": option,
            "mode": "automated",
            "decided_by": "owner",
            "authority_ref": "fixture:reviewed-automated-resolution",
            "decided_at": stamp(decided_at),
        },
    }


def mature_outcome(
    observation_id: str, utility: int, observed_at: datetime, evidence_ref: str
) -> dict[str, Any]:
    return {
        "command": "observe_outcome",
        "body": {
            "observation_id": observation_id,
            "status": "mature",
            "summary": f"Controlled synthetic fixture observed allocation utility {utility}.",
            "measures": [
                {
                    "metric": "allocation_utility",
                    "value": {
                        "state": "known",
                        "canonical_value": str(utility),
                        "unit": "synthetic_utility",
                        "currency": None,
                        "provenance": "operator_supplied",
                    },
                }
            ],
            "comparison": {
                "kind": "baseline",
                "baseline_ref": "fixture:declared-utility-table-v1",
            },
            "evidence_refs": [evidence_ref],
            "observed_at": stamp(observed_at),
            "as_of": stamp(observed_at),
        },
    }


def append_command(
    api: Api,
    company_id: str,
    episode_id: str,
    principal: str,
    command: dict[str, Any],
    suffix: str,
    influences: list[str] | None = None,
) -> dict[str, Any]:
    request: dict[str, Any] = {"command": command}
    if influences:
        request["learning_influence_episode_ids"] = influences
    return api.request(
        "POST",
        f"/api/company/companies/{company_id}/decision-episodes/{episode_id}/commands",
        principal=principal,
        body=request,
        idempotency_key=f"decision-learning-fixture-{episode_id}-{suffix}",
    )


def ensure_fixture_database(seed_database_url: str) -> None:
    parsed = urlparse(seed_database_url)
    database_name = parsed.path.lstrip("/")
    if parsed.scheme not in {"postgres", "postgresql"} or not database_name:
        raise FixtureError("HSM_COMPANY_OS_MIGRATION_DATABASE_URL must be a PostgreSQL URL")
    if database_name == "hsm_company_os":
        raise FixtureError("refusing to seed the operating hsm_company_os database")


def seed_canonical_lineage(
    seed_database_url: str,
    psql: str,
    company_id: str,
    proposal_id: str,
    ids: dict[str, str],
) -> dict[str, Any]:
    receipt_ids = [str(uuid.uuid4()) for _ in range(6)]
    source_trace_id, exposure_trace_id, failure_id, ratchet_id = (
        str(uuid.uuid4()) for _ in range(4)
    )
    receipts = ",\n".join(
        "('{receipt}','{company}','fixture','synthetic_lineage','observed_si_cycle','{cycle}:{index}','{{}}')".format(
            receipt=receipt_id, company=company_id, cycle=ids["cycle_id"], index=index
        )
        for index, receipt_id in enumerate(receipt_ids)
    )
    sql = f"""
BEGIN;
SELECT set_config('app.current_company_id','{company_id}',true);
INSERT INTO self_improvement_proposals (id,company_id,target_surface,patch_kind)
VALUES ('{proposal_id}','{company_id}','policy:capacity.synthetic','instruction_patch');
INSERT INTO si_eval_runs (id,company_id,proposal_id,stage,result,passed)
VALUES ('{ids['eval_id']}','{company_id}','{proposal_id}','candidate_effect','{{}}',true);
INSERT INTO agent_run_traces (id,company_id,actor,prompt_hash,outcome)
VALUES ('{source_trace_id}','{company_id}','synthetic-worker','fixture-source-trace','success'),
       ('{exposure_trace_id}','{company_id}','synthetic-worker','fixture-exposure-trace','success');
INSERT INTO company_skills (id,company_id,slug,name,description,body,skill_path,source)
VALUES ('{ids['skill_id']}','{company_id}','capacity-synthetic-policy-delta','Capacity synthetic policy delta',
        'Qualified synthetic policy delta','Apply high-value allocation context',
        'skills/capacity-synthetic-policy-delta/SKILL.md','fixture');
INSERT INTO trace_skill_promotions
       (id,company_id,trace_id,proposed_skill_slug,proposed_body,self_improvement_proposal_id,
        status,verifier,verified_at,promoted_skill_id)
VALUES ('{ids['promotion_id']}','{company_id}','{source_trace_id}','capacity-synthetic-policy-delta',
        'Apply high-value allocation context','{proposal_id}','promoted','independent-promoter',
        clock_timestamp(),'{ids['skill_id']}');
INSERT INTO agent_runs_stored (id,company_id)
VALUES ('{ids['source_run_id']}','{company_id}'),('{ids['exposure_run_id']}','{company_id}');
INSERT INTO run_failure_events (id,company_id,source,failure_class,evidence)
VALUES ('{failure_id}','{company_id}','fixture','decision_quality','{{}}');
INSERT INTO company_quality_ratchet
       (id,company_id,metric,higher_is_better,bound_value,direction,established_by,dataset_content_hash)
VALUES ('{ratchet_id}','{company_id}','mean_score',true,0.8,'establish','fixture','{'3' * 64}');
INSERT INTO self_improvement_applies (id,company_id,proposal_id)
VALUES ('{ids['apply_id']}','{company_id}','{proposal_id}');
INSERT INTO governance_events_stored
       (id,company_id,actor,action,subject_type,subject_id,payload)
VALUES {receipts};
INSERT INTO company_observed_si_cycles
       (id,company_id,source_run_id,source_trace_id,failure_event_id,proposal_id,eval_run_id,
        ratchet_id,promotion_id,promoted_skill_id,exposure_run_id,exposure_trace_id,
        exposure_receipt_id,outcome_apply_id,proposal_receipt_id,eval_receipt_id,
        ratchet_receipt_id,promotion_receipt_id,outcome_receipt_id,finalization_receipt_id,
        evidence,evidence_digest)
VALUES ('{ids['cycle_id']}','{company_id}','{ids['source_run_id']}','{source_trace_id}',
        '{failure_id}','{proposal_id}','{ids['eval_id']}','{ratchet_id}','{ids['promotion_id']}',
        '{ids['skill_id']}','{ids['exposure_run_id']}','{exposure_trace_id}','{receipt_ids[0]}',
        '{ids['apply_id']}','{receipt_ids[1]}','{receipt_ids[2]}','{receipt_ids[3]}',
        '{receipt_ids[4]}','{receipt_ids[5]}','{receipt_ids[0]}','{{}}','{'f' * 64}');
COMMIT;
"""
    result = subprocess.run(
        [psql, seed_database_url, "-X", "-q", "-v", "ON_ERROR_STOP=1"],
        input=sql,
        text=True,
        capture_output=True,
        check=False,
    )
    if result.returncode:
        raise FixtureError(f"canonical synthetic seed failed: {result.stderr.strip()}")
    return {
        "source_trace_id": source_trace_id,
        "exposure_trace_id": exposure_trace_id,
        "failure_id": failure_id,
        "ratchet_id": ratchet_id,
        "receipt_ids": receipt_ids,
    }


def psql_json(seed_database_url: str, psql: str, query: str) -> dict[str, Any]:
    result = subprocess.run(
        [psql, seed_database_url, "-X", "-q", "-A", "-t", "-v", "ON_ERROR_STOP=1", "-c", query],
        text=True,
        capture_output=True,
        check=False,
    )
    if result.returncode:
        raise FixtureError(f"qualification verification query failed: {result.stderr.strip()}")
    return json.loads(result.stdout.strip())


def replay_case(
    episode_id: str,
    opened_at: datetime,
    selected_option: str,
    observed_utility: float,
    evidence_ref: str,
    balanced_overrides: bool,
) -> dict[str, Any]:
    return {
        "episode_id": episode_id,
        "opened_at": stamp(opened_at),
        "segment": "high_value_capacity",
        "baseline_action": "balanced",
        "sealed_alternatives": ["priority", "balanced", "defer"],
        "utility_by_option": {"priority": 100.0, "balanced": 72.0, "defer": 25.0},
        "selected_option": selected_option,
        "observed_utility": observed_utility,
        "human_override_by_action": {
            "priority": False,
            "balanced": balanced_overrides,
            "defer": True,
        },
        "outcome_status": "mature",
        "outcome_metric": "allocation_utility",
        "outcome_evidence_refs": [evidence_ref],
        "counterfactual_method": "reviewed controlled synthetic utility table v1; not customer data",
    }


def run(args: argparse.Namespace) -> dict[str, Any]:
    seed_database_url = os.environ.get(
        "HSM_DECISION_LEARNING_FIXTURE_SEED_DATABASE_URL", ""
    ).strip()
    transport_bearer = os.environ.get("HSM_COMPANY_API_BEARER_TOKEN", "").strip()
    if not seed_database_url:
        raise FixtureError("HSM_DECISION_LEARNING_FIXTURE_SEED_DATABASE_URL is required")
    if not transport_bearer:
        raise FixtureError("HSM_COMPANY_API_BEARER_TOKEN is required")
    ensure_fixture_database(seed_database_url)
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if out.is_symlink():
        raise FixtureError("refusing to write artifacts through a symlink")

    transcript: list[dict[str, Any]] = []
    api = Api(args.api_url, transport_bearer, transcript)
    created = api.request(
        "POST",
        "/api/company/companies",
        body={
            "slug": f"synthetic-lineage-{uuid.uuid4().hex[:12]}",
            "display_name": "Synthetic Decision Learning Replay Fixture",
            "lifecycle": "fixture",
        },
    )
    company_id = created["company"]["id"]
    owner_token = created["bootstrap"]["governance"]["principal_token"]
    if not isinstance(owner_token, str) or not owner_token.startswith("hsmp_"):
        raise FixtureError("company bootstrap did not return a show-once owner principal token")
    stage("fixture company and owner principal created")

    source_episode_id = str(uuid.uuid4())
    source_observation_id = str(uuid.uuid4())
    proposal_id = str(uuid.uuid4())
    source_opened_at = datetime.now(timezone.utc) - timedelta(hours=3)
    source_horizon = source_opened_at + timedelta(minutes=30)
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/decision-episodes",
        principal=owner_token,
        body=decision_open(
            company_id,
            source_episode_id,
            source_opened_at,
            source_horizon,
            "Which capacity allocation should govern the source fixture?",
        ),
        idempotency_key="decision-learning-fixture-source-open",
    )
    append_command(
        api, company_id, source_episode_id, owner_token,
        recommendation("balanced", source_opened_at + timedelta(minutes=2), "fixture:source-static-policy"),
        "source-recommendation",
    )
    append_command(
        api, company_id, source_episode_id, owner_token,
        resolution("balanced", source_opened_at + timedelta(minutes=3)),
        "source-resolution",
    )
    source_outcome_at = source_opened_at + timedelta(minutes=40)
    append_command(
        api, company_id, source_episode_id, owner_token,
        mature_outcome(
            source_observation_id, 72, source_outcome_at,
            "fixture:source-outcome:allocation-utility",
        ),
        "source-outcome",
    )
    append_command(
        api, company_id, source_episode_id, owner_token,
        {
            "command": "propose_learning",
            "body": {
                "proposal_id": proposal_id,
                "target_policy_ref": "policy:capacity.synthetic.v1",
                "hypothesis": "High-value allocation context avoids balanced-policy under-allocation in this controlled segment.",
                "change_summary": "Prefer priority allocation when qualified capacity context applies.",
                "evidence_refs": ["fixture:source-outcome:allocation-utility"],
                "proposed_at": stamp(source_opened_at + timedelta(minutes=45)),
            },
        },
        "source-learning",
    )
    stage("mature source Decision Episode and learning proposal recorded through HTTP")

    seed_ids = {
        name: str(uuid.uuid4())
        for name in (
            "eval_id", "skill_id", "promotion_id", "source_run_id", "exposure_run_id",
            "apply_id", "cycle_id",
        )
    }
    seed_details = seed_canonical_lineage(
        seed_database_url, args.psql, company_id, proposal_id, seed_ids
    )
    (out / "canonical-seed-ids.json").write_text(
        json.dumps({**seed_ids, **seed_details}, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    stage("canonical synthetic evaluator, promotion, and successor evidence seeded in disposable lane")

    api.request(
        "POST",
        f"/api/company/companies/{company_id}/agents",
        principal=owner_token,
        body={
            "name": "independent-evaluator",
            "role": "reviewer",
            "title": "Independent evaluator",
            "status": "active",
        },
    )
    evaluator_credential = api.request(
        "POST",
        f"/api/company/companies/{company_id}/work-packages/principal-tokens",
        principal=owner_token,
        body={"principal": "independent-evaluator", "expiresInHours": 1, "actor": "owner"},
    )
    evaluator_token = evaluator_credential["token"]
    if not isinstance(evaluator_token, str) or not evaluator_token.startswith("hsmp_"):
        raise FixtureError("independent evaluator token was not returned")
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/work-packages/delegations",
        principal=owner_token,
        body={
            "grantor": "owner",
            "grantee": "independent-evaluator",
            "actionScope": "company_os:tasks",
            "expiresInHours": 1,
            "actor": "owner",
            "redelegable": False,
        },
    )
    stage("independent evaluator principal created through HTTP")

    improvement_id = str(uuid.uuid4())
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/improvement-episodes",
        principal=owner_token,
        idempotency_key="decision-learning-fixture-improvement-open",
        body={
            "improvement_key": "synthetic-capacity-qualified-lineage",
            "episode_id": improvement_id,
            "source_decision_episode_id": source_episode_id,
            "source_outcome_observation_id": source_observation_id,
            "learning_proposal_id": proposal_id,
            "evaluator": {
                "evaluator_ref": "eval-pack:synthetic-capacity",
                "evaluator_version": "1",
                "evaluator_digest": digest("d"),
            },
            "budget": {"max_trials": 3, "max_spend_microunits": 100000},
        },
    )
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/improvement-episodes/{improvement_id}/evaluations",
        principal=evaluator_token,
        idempotency_key="decision-learning-fixture-improvement-evaluation",
        body={"source_eval_run_id": seed_ids["eval_id"]},
    )
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/improvement-episodes/{improvement_id}/promotions",
        principal=owner_token,
        idempotency_key="decision-learning-fixture-improvement-promotion",
        body={"source_promotion_id": seed_ids["promotion_id"]},
    )
    api.request(
        "POST",
        f"/api/company/companies/{company_id}/improvement-episodes/{improvement_id}/successors",
        principal=owner_token,
        idempotency_key="decision-learning-fixture-improvement-successor",
        body={"source_cycle_id": seed_ids["cycle_id"]},
    )
    qualified = api.request(
        "GET",
        f"/api/company/companies/{company_id}/decision-learnings/qualified",
        principal=owner_token,
    )
    if qualified.get("has_policy_authority") is not False or len(qualified.get("learnings", [])) != 1:
        raise FixtureError("qualified-learning feed did not expose exactly one inert learning")
    learning = qualified["learnings"][0]
    if learning.get("improvement_episode_id") != improvement_id:
        raise FixtureError("qualified-learning feed returned the wrong Improvement Episode")
    stage("independent evaluation, promotion, successor bindings, and qualified feed verified through HTTP")

    qualification = psql_json(
        seed_database_url,
        args.psql,
        f"""
SELECT json_build_object(
  'evaluation_passed', (evaluation.source_document->>'passed')::boolean,
  'evaluator_independent', evaluation.bound_by <> episode.opened_by,
  'promotion_verified', promotion.source_document->>'status' = 'promoted',
  'promoter_independent', promotion.source_document->>'verifier' <> episode.opened_by,
  'observed_successor', successor.source_cycle_id IS NOT NULL,
  'learning_loop_closed', successor.source_cycle_id IS NOT NULL,
  'qualified_at', qualified.qualified_at,
  'has_policy_authority', false
)
FROM company_improvement_episodes episode
JOIN company_improvement_evaluation_bindings evaluation
  ON evaluation.company_id=episode.company_id AND evaluation.episode_id=episode.id
JOIN company_improvement_promotion_bindings promotion
  ON promotion.company_id=episode.company_id AND promotion.episode_id=episode.id
JOIN company_improvement_successor_bindings successor
  ON successor.company_id=episode.company_id AND successor.episode_id=episode.id
JOIN company_qualified_decision_learnings qualified
  ON qualified.company_id=episode.company_id AND qualified.improvement_episode_id=episode.id
WHERE episode.company_id='{company_id}' AND episode.id='{improvement_id}';
""",
    )
    required_stages = (
        "evaluation_passed", "evaluator_independent", "promotion_verified",
        "promoter_independent", "observed_successor", "learning_loop_closed",
    )
    if not all(qualification.get(required_stage) is True for required_stage in required_stages):
        raise FixtureError(f"qualification lineage incomplete: {qualification}")
    (out / "qualification-check.json").write_text(
        json.dumps(qualification, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    stage("qualification lineage independently checked against canonical bindings")

    time.sleep(0.25)
    later_opened_at = datetime.now(timezone.utc)
    later_ids = [str(uuid.uuid4()), str(uuid.uuid4())]
    for index, episode_id in enumerate(later_ids, start=1):
        api.request(
            "POST",
            f"/api/company/companies/{company_id}/decision-episodes",
            principal=owner_token,
            body=decision_open(
                company_id,
                episode_id,
                later_opened_at,
                later_opened_at + timedelta(seconds=1),
                f"Which comparable capacity allocation should govern later fixture {index}?",
            ),
            idempotency_key=f"decision-learning-fixture-later-{index}-open",
        )
        append_command(
            api, company_id, episode_id, owner_token,
            recommendation(
                "priority", later_opened_at + timedelta(milliseconds=100 + index),
                f"improvement_episode:{improvement_id}",
            ),
            f"later-{index}-recommendation", [improvement_id],
        )
        append_command(
            api, company_id, episode_id, owner_token,
            resolution("priority", later_opened_at + timedelta(milliseconds=200 + index)),
            f"later-{index}-resolution",
        )
    time.sleep(1.25)
    for index, episode_id in enumerate(later_ids, start=1):
        append_command(
            api, company_id, episode_id, owner_token,
            mature_outcome(
                str(uuid.uuid4()), 100, datetime.now(timezone.utc),
                f"fixture:later-{index}-outcome:allocation-utility",
            ),
            f"later-{index}-outcome",
        )

    later_documents = [
        api.request(
            "GET", f"/api/company/companies/{company_id}/decision-episodes/{episode_id}",
            principal=owner_token,
        )
        for episode_id in later_ids
    ]
    for document in later_documents:
        influences = document.get("learning_influences", [])
        if len(influences) != 1 or influences[0].get("improvement_episode_id") != improvement_id:
            raise FixtureError("later recommendation does not cite the exact qualified Improvement Episode")
        if influences[0].get("successor_digest") != learning.get("successor_digest"):
            raise FixtureError("later recommendation did not retain the qualified successor digest")
    stage("two later comparable Decision Episodes cited the exact qualified learning")

    improvement_story = api.request(
        "GET",
        f"/api/company/companies/{company_id}/improvement-episodes/{improvement_id}",
        principal=owner_token,
    )
    story = improvement_story.get("story", {})
    if story.get("learning_loop_closed") is not True or story.get("has_promotion_authority") is not False:
        raise FixtureError("Improvement Story does not show a closed, inert learning loop")

    export_path = out / "decision-story-export.json"
    export_env = dict(os.environ)
    export_env.update(
        {
            "HSM_CONSOLE_URL": args.api_url,
            "HSM_COMPANY_ID": company_id,
            "HSM_PRINCIPAL_TOKEN": owner_token,
            "HSM_COMPANY_API_BEARER_TOKEN": transport_bearer,
        }
    )
    export_result = subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/company_os_decision_story_export.py"),
            "--output", str(export_path),
            *sum((["--episode-id", episode_id] for episode_id in [source_episode_id, *later_ids]), []),
        ],
        text=True,
        capture_output=True,
        env=export_env,
        check=False,
    )
    if export_result.returncode:
        raise FixtureError(f"stable Decision Story export failed: {export_result.stderr.strip()}")
    bundle = json.loads(export_path.read_text(encoding="utf-8"))
    if bundle["export"]["source"].get("stable_read_window") is not True:
        raise FixtureError("Decision Story export did not establish a stable read window")
    stage("stable read-only Decision Story export completed")

    pack = {
        "schema": "hsm.company_os.decision_learning_replay.v1",
        "source": {
            "company_id": company_id,
            "exported_at": bundle["export"]["source"]["exported_at"],
            "decision_story_export_digest": bundle["export_digest"],
            "evidence_class": "controlled_synthetic_fixture_not_customer_evidence",
        },
        "costs": {"base_decision": 0.2, "qualified_learning_retrieval": 0.05, "human_override": 1.5},
        "episodes": [
            replay_case(
                source_episode_id, source_opened_at, "balanced", 72.0,
                "fixture:source-outcome:allocation-utility", False,
            ),
            replay_case(
                later_ids[0], later_opened_at, "priority", 100.0,
                "fixture:later-1-outcome:allocation-utility", False,
            ),
            replay_case(
                later_ids[1], later_opened_at, "priority", 100.0,
                "fixture:later-2-outcome:allocation-utility", True,
            ),
        ],
        "qualified_learnings": [
            {
                "improvement_episode_id": improvement_id,
                "source_decision_episode_id": source_episode_id,
                "source_observed_at": stamp(source_outcome_at),
                "qualified_at": learning["qualified_at"],
                "segment": "high_value_capacity",
                "recommended_action": "priority",
                "evidence": {
                    "evaluation_passed": True,
                    "evaluator_independent": True,
                    "promotion_verified": True,
                    "promoter_independent": True,
                    "observed_successor": True,
                },
                "has_policy_authority": False,
                "source_outcome_document_digest": learning["source_outcome_document_digest"],
                "source_learning_document_digest": learning["source_learning_document_digest"],
                "evaluation_digest": learning["evaluation_digest"],
                "promotion_digest": learning["promotion_digest"],
                "successor_digest": learning["successor_digest"],
            }
        ],
    }
    pack_path = out / "replay-pack.json"
    pack_path.write_text(json.dumps(pack, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    report_path = out / "replay-report.json"
    replay_result = subprocess.run(
        [
            sys.executable,
            str(ROOT / "scripts/company_os_decision_learning_replay.py"),
            "--input", str(pack_path),
            "--output", str(report_path),
            "--trace-output", str(out / "replay-decisions.jsonl"),
            "--csv-output", str(out / "replay-rounds.csv"),
            "--quiet",
        ],
        text=True,
        capture_output=True,
        check=False,
    )
    if replay_result.returncode:
        raise FixtureError(f"paired replay failed: {replay_result.stderr.strip()}")
    report = json.loads(report_path.read_text(encoding="utf-8"))
    if report.get("learning_advantage_observed") is not True:
        raise FixtureError(
            "paired replay did not meet the directional mechanism criterion: "
            + json.dumps(report.get("difference_in_differences"), sort_keys=True)
        )
    cited = [
        trace
        for trace in report["traces"]
        if trace["arm"] == "with_qualified_company_os_learning"
        and trace["scenario_id"] in later_ids
    ]
    if len(cited) != 2 or any(trace["cited_evidence_ids"] != [improvement_id] for trace in cited):
        raise FixtureError("paired replay did not retain exact later-learning attribution")
    stage("paired replay completed with exact attribution")

    (out / "qualified-learning.json").write_text(
        json.dumps(qualified, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    (out / "improvement-story.json").write_text(
        json.dumps(improvement_story, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    (out / "http-transcript.json").write_text(
        json.dumps(transcript, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )
    return {
        "classification": "controlled_synthetic_fixture_not_customer_evidence",
        "company_id": company_id,
        "source_decision_episode_id": source_episode_id,
        "improvement_episode_id": improvement_id,
        "later_comparable_decision_episode_ids": later_ids,
        "stable_read_window": True,
        "export_digest": bundle["export_digest"],
        "qualified_learning_count": 1,
        "qualified_learning_has_policy_authority": False,
        "learning_loop_closed": True,
        "later_recommendations_cite_exact_improvement_episode": True,
        "later_recommendations_cite_successor_digest": learning["successor_digest"],
        "paired_replay_learning_advantage_observed": True,
        "difference_in_differences": report["difference_in_differences"],
        "limitations": [
            "Synthetic declared utilities and override behavior; no customer data or causal ROI claim.",
            "Canonical evaluator, promotion, and successor records were seeded only in a disposable fixture database.",
        ],
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Run the isolated live Company OS decision-learning fixture")
    parser.add_argument("--api-url", default=os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3948"))
    parser.add_argument(
        "--output",
        type=pathlib.Path,
        default=ROOT / "runs/company-os-decision-learning/live-qualified-replay-fixture",
    )
    parser.add_argument("--psql", default=os.environ.get("HSM_RELEASE_LANE_PSQL", PSQL_DEFAULT))
    args = parser.parse_args()
    try:
        summary = run(args)
        summary_path = args.output.resolve() / "live-qualified-replay-summary.json"
        summary_path.write_text(json.dumps(summary, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    except FixtureError as error:
        parser.error(str(error))
    print(json.dumps(summary, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
