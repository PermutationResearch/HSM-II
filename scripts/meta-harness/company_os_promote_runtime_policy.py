#!/usr/bin/env python3
"""Submit an eval or harness candidate to the review-only RuntimePolicyDelta inbox.

Usage:
  python3 scripts/meta-harness/company_os_promote_runtime_policy.py \\
    --company-id <uuid> \\
    --best-config runs/run_2026/best_config.json \\
    [--title "GEPA week-1 winner"] \\
    [--post]

  python3 scripts/meta-harness/company_os_promote_runtime_policy.py \\
    --company-id <uuid> \\
    --research-record runs/runtime-research/receipt-v1.record.json \\
    [--post]

  python3 scripts/meta-harness/company_os_promote_runtime_policy.py \\
    --company-id <uuid> \\
    --harness-proposal runs/candidate/proposals/proposal_YYYYMMDD.json \\
    [--post]

Posting requires a Company OS bearer and authenticated principal token.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from runtime_policy_research import RECORD_SCHEMA_VERSION, artifact_digest
from company_os_harness_candidate_policy import runtime_policy_digest

MAX_JSON_BYTES = 4 * 1024 * 1024


def read_json(path: Path) -> Any:
    if path.is_symlink():
        raise ValueError(f"symlink JSON file is not allowed: {path}")
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_JSON_BYTES:
        raise ValueError(f"JSON file too large: {path} ({st.st_size} bytes)")
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def console_base() -> str:
    return (
        os.environ.get("HSM_CONSOLE_URL")
        or os.environ.get("HSM_URL")
        or "http://127.0.0.1:3847"
    ).rstrip("/")


def bearer() -> str:
    return (
        os.environ.get("HSM_COMPANY_API_BEARER")
        or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()


def principal_token() -> str:
    return (
        os.environ.get("HSM_COMPANY_PRINCIPAL_TOKEN")
        or os.environ.get("HSM_PRINCIPAL_TOKEN")
        or ""
    ).strip()


def build_delta_payload(
    *,
    best_config_path: Path,
    best_config: dict[str, Any],
    title: str,
    source_ref: str,
) -> dict[str, Any]:
    prompt = best_config.get("prompt_addendum")
    prompt = prompt.strip() if isinstance(prompt, str) and prompt.strip() else None
    memory_on = best_config.get("memory_injection_enabled", best_config.get("inject_memory_context"))
    memory_on = memory_on if isinstance(memory_on, bool) else None

    delta = {
        "prompt_addendum": prompt,
        "memory_injection_enabled": memory_on,
        "changes": [
            f"Proposed from eval artifact: {source_ref}",
        ],
    }
    evidence = {
        "source": "meta_harness",
        "source_ref": source_ref,
        "gate_passed": False,
        "gate_status": "pending_review_and_verification",
        "best_config_keys": sorted(best_config.keys())[:32],
        "unmapped_eval_only_keys": sorted(set(best_config) - {"prompt_addendum", "memory_injection_enabled", "inject_memory_context"})[:32],
    }
    return {
        "source": "meta_harness",
        "source_ref": source_ref,
        "title": title,
        "rationale": f"Eval/meta-harness promotion from {best_config_path.name}",
        "delta": {k: v for k, v in delta.items() if v is not None},
        "evidence": evidence,
    }


def build_research_delta_payload(
    *,
    research_record_path: Path,
    research_record: dict[str, Any],
    title: str,
    source_ref: str,
) -> dict[str, Any]:
    """Map an eligible research record into the review-only governance inbox."""
    if research_record.get("schema_version") != RECORD_SCHEMA_VERSION:
        raise ValueError("unsupported runtime-policy research record schema")
    unsigned = dict(research_record)
    declared_digest = unsigned.pop("record_sha256", None)
    if declared_digest != artifact_digest(unsigned):
        raise ValueError("runtime-policy research record digest mismatch")
    if (
        research_record.get("decision") != "eligible_for_human_review"
        or research_record.get("promotion_status") != "review_required"
        or research_record.get("activation_authorized") is not False
    ):
        raise ValueError(
            "runtime-policy research record is not eligible for human review"
        )
    delta = research_record.get("runtime_policy_delta")
    if not isinstance(delta, dict) or (
        delta.get("apply_policy") != "review_only"
        or delta.get("human_approval_required") is not True
        or delta.get("activation_authorized") is not False
    ):
        raise ValueError("runtime-policy research delta is not review-only")

    evidence_block = research_record.get("evidence", {})
    return {
        "source": "meta_harness_runtime_research",
        "source_ref": source_ref,
        "title": title,
        "rationale": f"Governed runtime-mechanism candidate from {research_record_path.name}",
        "delta": delta,
        "evidence": {
            "record_sha256": declared_digest,
            "proposal_sha256": research_record.get("proposal_sha256"),
            "research_contract_sha256": research_record.get("research_contract_sha256"),
            "search_sha256": evidence_block.get("search_sha256"),
            "held_out_sha256": evidence_block.get("held_out_sha256"),
            "release_matrix_sha256": evidence_block.get("release_matrix_sha256"),
            "lineage": research_record.get("lineage"),
            "failure_tags": research_record.get("failure_tags"),
            "rollback_evidence": research_record.get("rollback_evidence"),
            "decision": research_record.get("decision"),
            "promotion_status": research_record.get("promotion_status"),
            "activation_authorized": False,
        },
    }


def build_harness_proposal_delta_payload(
    *, proposal_path: Path, proposal: dict[str, Any], policy: dict[str, Any], title: str
) -> dict[str, Any]:
    """Carry a validated candidate into the inert RuntimePolicyDelta inbox."""
    candidate_digest = runtime_policy_digest(policy)
    if candidate_digest != proposal.get("candidate_runtime_policy_digest"):
        raise ValueError("harness proposal candidate policy digest does not match policy bytes")
    baseline_digest = proposal.get("baseline_runtime_policy_digest")
    if not isinstance(baseline_digest, str) or re.fullmatch(r"sha256:[0-9a-f]{64}", baseline_digest) is None:
        raise ValueError("harness proposal requires an exact baseline RuntimePolicy digest")
    evidence = {
        "source": "company_os_harness_proposal",
        "source_ref": str(proposal_path.resolve()),
        "proposal_sha256": artifact_digest(proposal),
        "candidate_runtime_policy_digest": candidate_digest,
        "baseline_runtime_policy_digest": baseline_digest,
        "base_policy_digest": baseline_digest,
        "paired_runtime_candidate_bundle_sha256": proposal.get("paired_runtime_candidate_bundle_sha256"),
        "paired_runtime_baseline_bundle_sha256": proposal.get("paired_runtime_baseline_bundle_sha256"),
        "review_report_sha256": proposal.get("review_report_sha256"),
        "delegated_workflow_report_sha256": proposal.get("delegated_workflow_report_sha256"),
        "gate_passed": False,
        "gate_status": "pending_independent_server_verification",
        "activation": "none",
    }
    return {
        "source": "company_os_harness_proposal",
        "source_ref": str(proposal_path.resolve()),
        "title": title,
        "rationale": "Candidate policy and evidence submitted for independent governed review",
        "delta": policy,
        "evidence": evidence,
        "expected_active_policy_digest": baseline_digest,
    }


def post_delta(company_id: str, body: dict[str, Any]) -> tuple[int, str]:
    token = bearer()
    if not token:
        raise RuntimeError("HSM_COMPANY_API_BEARER required for --post")
    principal = principal_token()
    if not principal:
        raise RuntimeError("HSM_COMPANY_PRINCIPAL_TOKEN or HSM_PRINCIPAL_TOKEN principal token required for --post")
    url = f"{console_base()}/api/company/companies/{company_id}/runtime-policy/deltas"
    data = json.dumps(body).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
            "x-hsm-principal-token": principal,
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read().decode("utf-8", errors="replace")


def main() -> int:
    p = argparse.ArgumentParser(
        description="Submit an eligible artifact to the review-only RuntimePolicyDelta inbox"
    )
    p.add_argument("--company-id", required=True)
    source = p.add_mutually_exclusive_group(required=True)
    source.add_argument("--best-config", type=Path)
    source.add_argument(
        "--research-record",
        type=Path,
        help="Eligible hsm.runtime_policy_research_candidate.v1 artifact",
    )
    source.add_argument(
        "--harness-proposal",
        type=Path,
        help="validated hsm.company_os_harness_promotion_proposal.v1 artifact",
    )
    p.add_argument("--title", default="Eval best_config promotion")
    p.add_argument("--post", action="store_true", help="POST delta to hsm_console")
    p.add_argument("--out", type=Path, help="Write delta JSON to file")
    args = p.parse_args()

    artifact_path = args.harness_proposal or args.research_record or args.best_config
    assert artifact_path is not None
    if not artifact_path.is_file():
        print(f"error: not found: {artifact_path}", file=sys.stderr)
        return 1

    try:
        artifact = read_json(artifact_path)
        if not isinstance(artifact, dict):
            raise ValueError("input artifact must be a JSON object")
        if args.harness_proposal:
            from company_os_promote_delta import validate_promotion_proposal

            cand_dir_raw = artifact.get("candidate_dir")
            if not isinstance(cand_dir_raw, str) or not cand_dir_raw.strip():
                raise ValueError("harness proposal is missing candidate_dir")
            cand_dir = Path(cand_dir_raw).resolve(strict=True)
            if args.harness_proposal.is_symlink():
                raise ValueError("harness proposal must not be a symlink")
            proposal_path = args.harness_proposal.resolve(strict=True)
            if proposal_path.parent != cand_dir / "proposals":
                raise ValueError("harness proposal must be under its candidate's proposals directory")
            errors = validate_promotion_proposal(artifact, cand_dir)
            if errors:
                raise ValueError("harness proposal failed revalidation: " + "; ".join(errors))
            policy_path = Path(artifact["policy_path"])
            policy = read_json(policy_path)
            if not isinstance(policy, dict):
                raise ValueError("harness proposal policy must be a JSON object")
            body = build_harness_proposal_delta_payload(
                proposal_path=proposal_path,
                proposal=artifact,
                policy=policy,
                title=args.title if args.title != "Eval best_config promotion" else f"Harness candidate {artifact['candidate_id']}",
            )
        elif args.research_record:
            body = build_research_delta_payload(
                research_record_path=args.research_record,
                research_record=artifact,
                title=args.title,
                source_ref=str(args.research_record.resolve()),
            )
        else:
            assert args.best_config is not None
            body = build_delta_payload(
                best_config_path=args.best_config,
                best_config=artifact,
                title=args.title,
                source_ref=str(args.best_config.resolve()),
            )
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1

    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(body, indent=2) + "\n", encoding="utf-8")
        print(f"wrote {args.out}")

    print(json.dumps(body, indent=2))

    if args.post:
        try:
            status, text = post_delta(args.company_id, body)
        except (RuntimeError, OSError, urllib.error.URLError) as error:
            print(f"error: RuntimePolicyDelta submission failed: {error}", file=sys.stderr)
            return 1
        print(f"POST status={status}")
        print(text)
        if status >= 400:
            return 1
    else:
        print("\n(dry-run — pass --post to create RuntimePolicyDelta)", file=sys.stderr)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
