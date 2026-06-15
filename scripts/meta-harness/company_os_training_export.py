#!/usr/bin/env python3
"""
Export `company_os_turns.jsonl` into PRM/SFT rollout shards (M5).

Produces JSON files matching `schemas/company_os_rollout_shard.v1.json` under
`runs/company_os_training/` by default. Does not call training infrastructure.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
DEFAULT_OUT = REPO / "runs" / "company_os_training"
SHARD_SCHEMA = "hsm.company_os_rollout_shard.v1"
MAX_TURNS_JSONL_BYTES = 64 * 1024 * 1024
MAX_TURNS_JSONL_LINE_BYTES = 1 * 1024 * 1024


def read_jsonl(path: Path) -> list[dict[str, Any]]:
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_TURNS_JSONL_BYTES:
        raise ValueError(f"turns JSONL too large: {path} ({st.st_size} bytes)")
    rows: list[dict[str, Any]] = []
    with path.open(encoding="utf-8") as f:
        for line in f:
            if len(line.encode("utf-8")) > MAX_TURNS_JSONL_LINE_BYTES:
                raise ValueError(f"turns JSONL line too large in {path}")
            line = line.strip()
            if not line:
                continue
            obj = json.loads(line)
            if isinstance(obj, dict):
                rows.append(obj)
    return rows


def windows_sliding(rows: list[dict[str, Any]], size: int) -> list[list[dict[str, Any]]]:
    if size < 1:
        size = 1
    out: list[list[dict[str, Any]]] = []
    for i in range(0, len(rows), size):
        chunk = rows[i : i + size]
        if chunk:
            out.append(chunk)
    return out


def turn_to_window_row(t: dict[str, Any]) -> dict[str, Any]:
    tid = str(t.get("turn_id") or t.get("label") or "unknown")
    resp = str(t.get("response") or "")[:4000]
    return {
        "turn_id": tid,
        "response_excerpt": resp,
        "score": float(t["score"]) if isinstance(t.get("score"), (int, float)) else None,
        "finalized": bool(t.get("finalized")),
        "error": bool(t.get("error")),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("turns_jsonl", type=Path, help="company_os_turns.jsonl")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT, help="Output directory for shards")
    parser.add_argument("--window-size", type=int, default=8, help="Turns per shard window")
    parser.add_argument("--prefix", default="shard", help="Filename prefix")
    args = parser.parse_args()

    try:
        rows = read_jsonl(args.turns_jsonl.resolve())
        out_dir = args.out_dir.resolve()
        out_dir.mkdir(parents=True, exist_ok=True)
        chunks = windows_sliding(rows, args.window_size)
        written: list[Path] = []
        for idx, chunk in enumerate(chunks, start=1):
            wid = f"{args.prefix}-{idx:04d}"
            shard = {
                "schema": SHARD_SCHEMA,
                "shard_id": wid,
                "source_turns_jsonl": str(args.turns_jsonl.resolve()),
                "windows": [turn_to_window_row(t) for t in chunk],
            }
            path = out_dir / f"{wid}.json"
            path.write_text(json.dumps(shard, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            written.append(path)
    except Exception as exc:
        print(f"company_os_training_export: {exc}", file=sys.stderr)
        return 1

    for p in written:
        print(p)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
