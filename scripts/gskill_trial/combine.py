#!/usr/bin/env python3
"""Combine single-bug tasks into multi-bug tasks (SWE-smith "Combine Bugs").

Single bugs are first split into disjoint test/val/train pools so no bug appears
in more than one split. Each combined task applies --k bugs from different files
of one pool. A combination is kept only if every component bug still makes at
least one of its own tests fail. The bug report shows the total failing count
and one excerpt, so the agent has to find the other bugs itself.

    python combine.py --tasks tasks.json --base BASE --venv VENV --out-dir RUN
"""

from __future__ import annotations

import argparse
import json
import random
import shutil
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from common import copy_workspace, failure_excerpt, passing, run_suite
from gen_tasks import problem_statement

POOLS = {"test": (40, 35), "val": (20, 15), "train": (30, 40)}  # name: (single bugs, combos)


def draw_combos(pool: list[dict], count: int, k: int, rng: random.Random) -> list[list[dict]]:
    combos, seen, attempts = [], set(), 0
    while len(combos) < count * 2 and attempts < 5000:
        attempts += 1
        picked = rng.sample(pool, k)
        if len({bug["file"] for bug in picked}) < k:
            continue
        key = frozenset(bug["instance_id"] for bug in picked)
        if key in seen:
            continue
        seen.add(key)
        combos.append(picked)
    return combos  # twice the target, since some will not keep every bug visible


def build(bugs: list[dict], base: Path, venv: Path, scratch: Path, base_pass: set[str], index: int) -> dict | None:
    workspace = scratch / f"combo-{index}"
    copy_workspace(base, workspace, venv)
    mutated_files = {}
    for bug in bugs:
        original = (base / bug["file"]).read_text()
        mutated_files[bug["file"]] = bug["mutated_source"]
        assert original != bug["mutated_source"]
        (workspace / bug["file"]).write_text(bug["mutated_source"])
    outcomes, output = run_suite(workspace)
    f2p = sorted(base_pass - passing(outcomes))
    shown = None
    if outcomes and all(set(bug["FAIL_TO_PASS"]) & set(f2p) for bug in bugs):
        first = bugs[0]["FAIL_TO_PASS"]
        shown = {
            "instance_id": "combo-" + "+".join(bug["instance_id"].split("-")[1] for bug in bugs),
            "components": [bug["instance_id"] for bug in bugs],
            "mutated_files": mutated_files,
            "FAIL_TO_PASS": f2p,
            "problem_statement": problem_statement(len(f2p), failure_excerpt(output, workspace, first)),
        }
    shutil.rmtree(workspace, ignore_errors=True)
    return shown


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--tasks", type=Path, required=True)
    parser.add_argument("--base", type=Path, required=True)
    parser.add_argument("--venv", type=Path, required=True)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--k", type=int, default=3)
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()

    data = json.loads(args.tasks.read_text())
    base_pass = set(data["base_pass"])
    singles = list(data["tasks"])
    rng = random.Random(args.seed)
    rng.shuffle(singles)
    args.out_dir.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="gskill-combine-", dir=args.out_dir))

    split, start = {"base_pass": sorted(base_pass)}, 0
    for name, (pool_size, target) in POOLS.items():
        pool = singles[start : start + pool_size]
        start += pool_size
        candidates = draw_combos(pool, target, args.k, rng)
        with ThreadPoolExecutor(max_workers=args.workers) as executor:
            built = list(executor.map(
                lambda pair: build(pair[1], args.base, args.venv, scratch, base_pass, f"{name}-{pair[0]}"),
                enumerate(candidates),
            ))
        kept = [task for task in built if task][:target]
        split[name] = kept
        print(f"{name}: pool {len(pool)} singles, {len(candidates)} drawn, {len(kept)} kept")
    shutil.rmtree(scratch, ignore_errors=True)
    (args.out_dir / "split.json").write_text(json.dumps(split))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
