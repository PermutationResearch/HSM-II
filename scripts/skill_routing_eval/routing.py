"""Layer 1: run the labelled prompts and score routing per skill.

    python3 routing.py run   --prompts prompts.jsonl --out runs/base.jsonl [--model haiku] [--seeds 2] [--workers 4]
                             [--override NAME=FILE] [--ws DIR] [--ids p001,p002]
    python3 routing.py score --results runs/base.jsonl [--targets dataviz,epicerie,br-coordinate]

A prompt's `expect` lists the acceptable outcomes: skill names, or "none" for
no skill. For a target skill, a prompt is positive when the target is in
`expect`, and predicted positive when the run's first response loaded the
target (the primary signal); `--anytime` counts a load in any turn instead.
"""

from __future__ import annotations

import argparse
import json
import sys
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

from common import HERE, WS_ROOT, build_workspace, run_one

TARGETS = ["dataviz", "epicerie", "br-coordinate"]


def load_jsonl(path: Path) -> list[dict]:
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()]


def run(args: argparse.Namespace) -> None:
    prompts = load_jsonl(Path(args.prompts))
    if args.ids:
        keep = set(args.ids.split(","))
        prompts = [p for p in prompts if p["id"] in keep]
    overrides = {}
    for o in args.override or []:
        name, _, file = o.partition("=")
        overrides[name] = Path(file).read_text().strip()
    ws = Path(args.ws or WS_ROOT / Path(args.out).stem)
    n = build_workspace(ws, overrides)
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    jobs = [(p, s) for p in prompts for s in range(args.seeds)]
    print(f"{len(jobs)} runs, {n} stub skills in {ws}", file=sys.stderr)
    with ThreadPoolExecutor(max_workers=args.workers) as pool, out.open("w") as f:
        futures = {pool.submit(run_one, ws, p["prompt"], args.model, args.max_turns): (p, s) for p, s in jobs}
        for i, fut in enumerate(as_completed(futures), 1):
            p, s = futures[fut]
            r = fut.result()
            row = {"id": p["id"], "seed": s, "group": p["group"], "kind": p["kind"], "prompt": p["prompt"],
                   "expect": p["expect"], "model": args.model, "overrides": sorted(overrides)} | r
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
            f.flush()
            if i % 20 == 0 or i == len(jobs):
                print(f"  {i}/{len(jobs)}", file=sys.stderr)


def metrics(rows: list[dict], target: str, field: str = "first") -> dict:
    tp = fp = fn = tn = 0
    for r in rows:
        gold = target in r["expect"]
        pred = target in r[field]
        tp += gold and pred
        fp += (not gold) and pred
        fn += gold and not pred
        tn += (not gold) and not pred
    precision = tp / (tp + fp) if tp + fp else 1.0
    recall = tp / (tp + fn) if tp + fn else 1.0
    f1 = 2 * precision * recall / (precision + recall) if precision + recall else 0.0
    return {"tp": tp, "fp": fp, "fn": fn, "tn": tn, "precision": precision, "recall": recall, "f1": f1}


def correct(r: dict, field: str = "first") -> bool:
    """The run's routing matches the label: it loaded an expected skill, or
    loaded none when none is expected, and loaded nothing unexpected."""
    loaded = set(r[field])
    expect = set(r["expect"])
    if not loaded:
        return "none" in expect
    return loaded <= expect


def score(args: argparse.Namespace) -> None:
    rows = load_jsonl(Path(args.results))
    targets = args.targets.split(",") if args.targets else TARGETS
    field = "loaded" if args.anytime else "first"
    broken = [r for r in rows if r["result"] not in ("success", "error_max_turns")]
    print(f"{len(rows)} runs ({len(broken)} without a clean end), overall routing correct: "
          f"{sum(correct(r, field) for r in rows)}/{len(rows)} ({field})")
    for t in targets:
        m = metrics(rows, t, field)
        print(f"{t:14s} precision {m['precision']:.2f}  recall {m['recall']:.2f}  F1 {m['f1']:.2f}  "
              f"(tp {m['tp']} fp {m['fp']} fn {m['fn']} tn {m['tn']})")
    if args.errors:
        for r in rows:
            if not correct(r, field):
                print(f"  {r['id']}/{r['seed']} [{r['group']}/{r['kind']}] expect {r['expect']} loaded {r[field]} "
                      f"first calls {[c['name'] for c in r['calls'][:3]]}: {r['prompt'][:70]!r}")


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("run")
    r.add_argument("--prompts", default=str(HERE / "prompts.jsonl"))
    r.add_argument("--out", required=True)
    r.add_argument("--model", default="haiku")
    r.add_argument("--seeds", type=int, default=2)
    r.add_argument("--workers", type=int, default=4)
    r.add_argument("--max-turns", type=int, default=2)
    r.add_argument("--override", action="append")
    r.add_argument("--ws")
    r.add_argument("--ids")
    s = sub.add_parser("score")
    s.add_argument("--results", required=True)
    s.add_argument("--targets")
    s.add_argument("--errors", action="store_true")
    s.add_argument("--anytime", action="store_true")
    a = ap.parse_args()
    run(a) if a.cmd == "run" else score(a)


if __name__ == "__main__":
    main()
