#!/usr/bin/env python3
"""
Heuristic PRM-style scores for rollout shards (M5).

Reads `hsm.company_os_rollout_shard.v1` JSON and writes the same structure with
`heuristic_prm` filled on each window row (0..1). Teacher labels are untouched.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any


def _score_row(row: dict[str, Any]) -> float:
    fin = 1.0 if row.get("finalized") else 0.0
    err = 1.0 if row.get("error") else 0.0
    sc = row.get("score")
    score_part = 0.5
    if isinstance(sc, (int, float)):
        score_part = max(0.0, min(1.0, float(sc)))
    # Penalize errors heavily; reward finalize + score.
    base = 0.45 * fin + 0.35 * score_part + 0.2 * (1.0 - err)
    return max(0.0, min(1.0, base))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shard_json", type=Path, nargs="+", help="Shard files to score")
    parser.add_argument(
        "--in-place",
        action="store_true",
        help="Overwrite each shard file instead of writing .scored.json sibling",
    )
    args = parser.parse_args()

    try:
        for path in args.shard_json:
            p = path.resolve()
            shard = json.loads(p.read_text(encoding="utf-8"))
            if not isinstance(shard, dict):
                raise ValueError(f"{p}: root must be object")
            wins = shard.get("windows")
            if not isinstance(wins, list):
                raise ValueError(f"{p}: windows must be array")
            for row in wins:
                if not isinstance(row, dict):
                    continue
                if "heuristic_prm" not in row or row.get("heuristic_prm") is None:
                    row["heuristic_prm"] = round(_score_row(row), 4)
            out = p if args.in_place else p.with_name(f"{p.stem}.scored{p.suffix}")
            out.write_text(json.dumps(shard, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            print(out)
    except Exception as exc:
        print(f"company_os_prm_score: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
