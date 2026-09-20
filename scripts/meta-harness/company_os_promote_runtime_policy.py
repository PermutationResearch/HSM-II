#!/usr/bin/env python3
"""
Promote an eval winner or eligible runtime-research record to RuntimePolicyDelta.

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

Requires HSM_CONSOLE_URL and HSM_COMPANY_API_BEARER for --post.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from runtime_policy_research import RECORD_SCHEMA_VERSION, artifact_digest

MAX_JSON_BYTES = 4 * 1024 * 1024


def read_json(path: Path) -> Any:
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


def build_delta_payload(
    *,
    best_config_path: Path,
    best_config: dict[str, Any],
    title: str,
    source_ref: str,
) -> dict[str, Any]:
    prompt_bits = []
    if isinstance(best_config.get("prompt_addendum"), str):
        prompt_bits.append(best_config["prompt_addendum"])
    memory_on = best_config.get("memory_injection_enabled")
    if memory_on is not None:
        prompt_bits.append(f"memory_injection_enabled={memory_on}")

    delta = {
        "prompt_addendum": "\n".join(prompt_bits) if prompt_bits else None,
        "hsm_runner_config": best_config,
        "changes": [
            f"Promoted from eval artifact: {source_ref}",
        ],
    }
    evidence = {
        "source": "meta_harness",
        "source_ref": source_ref,
        "gate_passed": True,
        "best_config_keys": sorted(best_config.keys())[:32],
    }
    return {
        "source": "meta_harness",
        "source_ref": source_ref,
        "title": title,
        "rationale": f"Eval/meta-harness promotion from {best_config_path.name}",
        "delta": {k: v for k, v in delta.items() if v is not None},
        "evidence": evidence,
        "proposed_by": "meta_harness",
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
        "proposed_by": "meta_harness_runtime_research",
    }


def post_delta(company_id: str, body: dict[str, Any]) -> tuple[int, str]:
    token = bearer()
    if not token:
        raise RuntimeError("HSM_COMPANY_API_BEARER required for --post")
    url = f"{console_base()}/api/company/companies/{company_id}/runtime-policy/deltas"
    data = json.dumps(body).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=data,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read().decode("utf-8", errors="replace")


def main() -> int:
    p = argparse.ArgumentParser(
        description="Promote an eligible artifact to RuntimePolicyDelta"
    )
    p.add_argument("--company-id", required=True)
    source = p.add_mutually_exclusive_group(required=True)
    source.add_argument("--best-config", type=Path)
    source.add_argument(
        "--research-record",
        type=Path,
        help="Eligible hsm.runtime_policy_research_candidate.v1 artifact",
    )
    p.add_argument("--title", default="Eval best_config promotion")
    p.add_argument("--post", action="store_true", help="POST delta to hsm_console")
    p.add_argument("--out", type=Path, help="Write delta JSON to file")
    args = p.parse_args()

    artifact_path = args.research_record or args.best_config
    assert artifact_path is not None
    if not artifact_path.is_file():
        print(f"error: not found: {artifact_path}", file=sys.stderr)
        return 1

    artifact = read_json(artifact_path)
    if not isinstance(artifact, dict):
        print("error: input artifact must be a JSON object", file=sys.stderr)
        return 1
    try:
        if args.research_record:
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
    except ValueError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1

    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(body, indent=2) + "\n", encoding="utf-8")
        print(f"wrote {args.out}")

    print(json.dumps(body, indent=2))

    if args.post:
        status, text = post_delta(args.company_id, body)
        print(f"POST status={status}")
        print(text)
        if status >= 400:
            return 1
    else:
        print("\n(dry-run — pass --post to create RuntimePolicyDelta)", file=sys.stderr)

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
