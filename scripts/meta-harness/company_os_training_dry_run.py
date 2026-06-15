#!/usr/bin/env python3
"""
Dry-run training lane for Company OS shards (M5).

Validates shard JSON, reports label/heuristic distributions and rough token
budget from serialized window payloads. Does not upload data or run SFT.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import Counter
from pathlib import Path
from typing import Any

MAX_SHARD_BYTES = 16 * 1024 * 1024


def read_json_capped(path: Path) -> Any:
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_SHARD_BYTES:
        raise ValueError(f"shard too large: {path} ({st.st_size} bytes)")
    return json.loads(path.read_text(encoding="utf-8"))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shard_json", type=Path, nargs="+", help="One or more shard files")
    args = parser.parse_args()

    total_windows = 0
    tok_est = 0
    prm_hist: Counter[str] = Counter()
    teacher_hist: Counter[str] = Counter()

    try:
        for path in args.shard_json:
            p = path.resolve()
            shard = read_json_capped(p)
            if shard.get("schema") != "hsm.company_os_rollout_shard.v1":
                print(f"warn: {p.name} schema is not hsm.company_os_rollout_shard.v1", file=sys.stderr)
            wins = shard.get("windows")
            if not isinstance(wins, list):
                raise ValueError(f"{p}: missing windows[]")
            for row in wins:
                if not isinstance(row, dict):
                    continue
                total_windows += 1
                tok_est += len(json.dumps(row, ensure_ascii=False)) // 4
                hp = row.get("heuristic_prm")
                prm_hist[str(hp) if hp is not None else "none"] += 1
                tl = row.get("teacher_label")
                teacher_hist[str(tl) if tl else "none"] += 1

        report = {
            "shards": len(args.shard_json),
            "window_rows": total_windows,
            "rough_token_estimate": tok_est,
            "heuristic_prm_histogram": dict(prm_hist),
            "teacher_label_histogram": dict(teacher_hist),
        }
        print(json.dumps(report, indent=2))
    except Exception as exc:
        print(f"company_os_training_dry_run: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
