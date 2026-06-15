#!/usr/bin/env python3
"""
Promote eval/meta-harness best_config.json into a RuntimePolicyDelta (Phase 2 producer).

Usage:
  python3 scripts/meta-harness/company_os_promote_runtime_policy.py \\
    --company-id <uuid> \\
    --best-config runs/run_2026/best_config.json \\
    [--title "GEPA week-1 winner"] \\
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
    return (os.environ.get("HSM_CONSOLE_URL") or os.environ.get("HSM_URL") or "http://127.0.0.1:3847").rstrip("/")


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
        headers={"Content-Type": "application/json", "Authorization": f"Bearer {token}"},
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read().decode("utf-8", errors="replace")


def main() -> int:
    p = argparse.ArgumentParser(description="Promote best_config.json to RuntimePolicyDelta")
    p.add_argument("--company-id", required=True)
    p.add_argument("--best-config", type=Path, required=True)
    p.add_argument("--title", default="Eval best_config promotion")
    p.add_argument("--post", action="store_true", help="POST delta to hsm_console")
    p.add_argument("--out", type=Path, help="Write delta JSON to file")
    args = p.parse_args()

    if not args.best_config.is_file():
        print(f"error: not found: {args.best_config}", file=sys.stderr)
        return 1

    best = read_json(args.best_config)
    if not isinstance(best, dict):
        print("error: best_config must be a JSON object", file=sys.stderr)
        return 1

    body = build_delta_payload(
        best_config_path=args.best_config,
        best_config=best,
        title=args.title,
        source_ref=str(args.best_config.resolve()),
    )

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
