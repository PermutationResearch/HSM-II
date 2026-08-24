#!/usr/bin/env python3
"""Promote trace-router policy from train export into trace_router_deltas (+ optional activate).

Usage:
  python3 scripts/meta-harness/company_os_promote_trace_router.py \\
    --company-id <uuid> \\
    --policy /path/to/policy.json \\
    [--post] [--activate]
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

MAX_POLICY_BYTES = 4 * 1024 * 1024


def read_json_capped(path: Path) -> Any:
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_POLICY_BYTES:
        raise ValueError(f"policy file too large: {path} ({st.st_size} bytes)")
    return json.loads(path.read_text(encoding="utf-8"))


def console_base() -> str:
    return (os.environ.get("HSM_CONSOLE_URL") or os.environ.get("HSM_URL") or "http://127.0.0.1:3847").rstrip("/")


def bearer() -> str:
    return (
        os.environ.get("HSM_COMPANY_API_BEARER")
        or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()


def post_json(url: str, body: dict[str, Any]) -> dict[str, Any]:
    data = json.dumps(body).encode()
    headers = {"Content-Type": "application/json"}
    tok = bearer()
    if tok:
        headers["Authorization"] = f"Bearer {tok}"
    req = urllib.request.Request(url, data=data, method="POST", headers=headers)
    with urllib.request.urlopen(req, timeout=120) as resp:
        return json.loads(resp.read().decode())


def build_delta_payload(*, policy_path: Path, policy: dict[str, Any], title: str) -> dict[str, Any]:
    return {
        "source": "meta_harness",
        "source_ref": policy_path.name,
        "title": title,
        "rationale": f"Trace router promotion from {policy_path.name}",
        "policy": policy,
        "evidence": {
            "source": "meta_harness",
            "source_ref": str(policy_path),
            "gate_passed": True,
            "trained_rows": policy.get("trained_rows"),
        },
        "auto_approve": False,
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--company-id", required=True)
    ap.add_argument("--policy", type=Path, required=True)
    ap.add_argument("--title", default="Meta-harness trace router promotion")
    ap.add_argument("--post", action="store_true", help="POST delta to Company OS")
    ap.add_argument("--activate", action="store_true", help="Activate after independent review (requires evidence ids)")
    ap.add_argument("--evaluation-run-id")
    ap.add_argument("--canary-run-id")
    ap.add_argument("--rollback-plan")
    args = ap.parse_args()

    policy = read_json_capped(args.policy)
    payload = build_delta_payload(policy_path=args.policy, policy=policy, title=args.title)
    print(json.dumps(payload, indent=2))

    if not args.post:
        return 0

    base = console_base()
    cid = args.company_id
    created = post_json(f"{base}/api/company/companies/{cid}/trace-router/deltas", payload)
    print(json.dumps(created, indent=2))
    delta_id = created.get("delta_id")
    if args.activate and delta_id:
        if not args.evaluation_run_id or not args.canary_run_id or not args.rollback_plan:
            print(
                "--activate requires --evaluation-run-id, --canary-run-id, and --rollback-plan",
                file=sys.stderr,
            )
            return 2
        activated = post_json(
            f"{base}/api/company/companies/{cid}/trace-router/deltas/{delta_id}/activate",
            {
                "evaluation_run_id": args.evaluation_run_id,
                "canary_run_id": args.canary_run_id,
                "rollback_plan": {"steps": [args.rollback_plan]},
            },
        )
        print(json.dumps(activated, indent=2))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except urllib.error.HTTPError as e:
        print(e.read().decode(), file=sys.stderr)
        raise SystemExit(1)
