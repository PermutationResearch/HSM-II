#!/usr/bin/env python3
"""Offline train trace-router weights from export JSONL (logistic regression, no LLM).

Usage:
  python3 scripts/trace-router/train_router.py ~/.hsm/trace-router/exports/<company_id>/traces_*.jsonl
  python3 scripts/trace-router/train_router.py export.jsonl --activate http://127.0.0.1:3847 <company_uuid>

Output: policy JSON suitable for POST .../trace-router/activate
"""
from __future__ import annotations

import argparse
import json
import math
import sys
import urllib.request
from pathlib import Path

MAX_TRACE_ROUTER_EXPORT_BYTES = 32 * 1024 * 1024
MAX_TRACE_ROUTER_LINE_BYTES = 1 * 1024 * 1024


FEATURE_KEYS = [
    "text_len",
    "meta_question",
    "planning",
    "has_bash",
    "has_implement",
    "has_company_tool",
    "has_grep",
    "explicit_task_create",
]


def featurize(row: dict) -> dict[str, float]:
    f = row.get("features") or {}
    out: dict[str, float] = {}
    for k in FEATURE_KEYS:
        v = f.get(k, 0)
        if isinstance(v, bool):
            out[k] = 1.0 if v else 0.0
        elif isinstance(v, (int, float)):
            out[k] = float(v)
        else:
            out[k] = 0.0
    return out


def load_rows(path: Path) -> list[dict]:
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_TRACE_ROUTER_EXPORT_BYTES:
        raise ValueError(f"trace-router export too large: {path} ({st.st_size} bytes)")
    rows = []
    with path.open(encoding="utf-8") as fh:
        for line in fh:
            if len(line.encode("utf-8")) > MAX_TRACE_ROUTER_LINE_BYTES:
                raise ValueError(f"trace-router export line too large in {path}")
            line = line.strip()
            if not line:
                continue
            rows.append(json.loads(line))
    return rows


def train_binary(rows: list[dict], positive_label: str) -> dict:
    """Simple gradient steps for linear model (stdlib only)."""
    weights = {k: 0.0 for k in FEATURE_KEYS}
    bias = 0.0
    lr = 0.05
    for _ in range(200):
        for row in rows:
            label = row.get("label", "")
            y = 1.0 if label == positive_label else 0.0
            x = featurize(row)
            z = bias + sum(weights[k] * x.get(k, 0.0) for k in FEATURE_KEYS)
            p = 1.0 / (1.0 + math.exp(-max(-20, min(20, z))))
            err = p - y
            bias -= lr * err
            for k in FEATURE_KEYS:
                weights[k] -= lr * err * x.get(k, 0.0)
    return {"bias": bias, "weights": weights}


def build_policy(rows: list[dict], threshold: float = 0.72) -> dict:
    thin = train_binary(rows, "thin_local")
    sub = train_binary(rows, "substantive_rlm")
    return {
        "confidence_threshold": threshold,
        "heads": {
            "worker_path": {
                "thin_local": thin,
                "substantive_rlm": sub,
            }
        },
        "trained_rows": len(rows),
    }


def activate(base_url: str, company_id: str, policy: dict, title: str) -> dict:
    url = f"{base_url.rstrip('/')}/api/company/companies/{company_id}/trace-router/activate"
    body = json.dumps(
        {
            "policy": policy,
            "title": title,
            "activated_by": "trace_router_train",
            "evidence": {"script": "scripts/trace-router/train_router.py"},
        }
    ).encode()
    req = urllib.request.Request(url, data=body, method="POST", headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return json.loads(resp.read().decode())


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("jsonl", type=Path, help="Export JSONL from trace-router export")
    ap.add_argument("--threshold", type=float, default=0.72)
    ap.add_argument("--activate", nargs=2, metavar=("BASE_URL", "COMPANY_ID"), help="POST policy to Company OS")
    ap.add_argument("-o", "--out", type=Path, help="Write policy JSON to file")
    args = ap.parse_args()

    rows = load_rows(args.jsonl)
    if not rows:
        print("no rows", file=sys.stderr)
        return 1
    policy = build_policy(rows, args.threshold)
    text = json.dumps(policy, indent=2)
    if args.out:
        args.out.write_text(text + "\n")
        print(f"wrote {args.out}")
    else:
        print(text)
    if args.activate:
        base, cid = args.activate
        res = activate(base, cid, policy, f"Trained from {args.jsonl.name}")
        print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
