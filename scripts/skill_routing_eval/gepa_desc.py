"""GEPA on one skill's description, scored by routing, with the agent's
reasoning summaries as side information.

    PY=<venv with gepa==0.1.4, Python 3.12>
    $PY gepa_desc.py split --out runs/gepa-dataviz/split.json
    $PY gepa_desc.py train --run-dir runs/gepa-dataviz --budget 160
    $PY gepa_desc.py eval  --run-dir runs/gepa-dataviz [--seeds 2]

The skill here is dataviz, built into Claude Code: the eval shadows it with a
project skill of the same name holding each candidate description (checked:
the agent then reads the project copy). Train and validation come from
prompts.jsonl; the test is heldout_dataviz.jsonl, written before any
optimization, plus negatives GEPA never saw. Three arms on the test: the
built-in description as shipped (seed), a hand-written control written from
the layer-2 diagnosis, and GEPA's best.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import subprocess
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from common import HERE, WS_ROOT, build_workspace, run_one

SKILL = "dataviz"

TEMPLATE = """You are improving the `description` of one skill, `dataviz`, in the skill list of Claude Code, an AI coding agent. The agent sees about a hundred skills, each as a name and its description, and decides from the description alone whether to load a skill. A skill should load as the agent's FIRST action, before it reads files or writes code. The dataviz skill holds a method for charts: choosing the chart form, a validated colour palette, mark and label rules.

It should load for any request to create, redo or fix the look of a chart, graph, plot, dashboard of charts, heatmap, treemap, sparkline, histogram, KPI or stat tiles, or to choose chart colours, in any language. It should NOT load for: system, flow or sequence diagrams; plain tables or CSV; SQL or data processing without a chart; slide decks; explaining a statistic in words; or UI work on a page that happens to be called a dashboard.

Current description:
```
<curr_param>
```

Recent runs with this description (the person's message, whether dataviz should have loaded, what the agent loaded first, its first actions, and a summary of its reasoning):
```
<side_info>
```

Write an improved description. Use the reasoning summaries to see why the agent did not consider the skill or decided against it, and fix the cause; do not overfit to these exact messages. Keep it under 1024 characters, written as a skill description (what it is for, when to load it), with no markdown headings.

Return only the description inside a single ``` block."""


class ClaudeReflector:
    """GEPA LanguageModel: prompt -> text through `claude -p` with no tools."""

    def __init__(self, model: str, log_path: Path):
        self.model = model
        self.log_path = log_path
        self.lock = threading.Lock()

    def __call__(self, prompt) -> str:
        if not isinstance(prompt, str):
            prompt = "\n\n".join(str(m.get("content", "")) for m in prompt)
        cmd = ["claude", "-p", "--model", self.model, "--output-format", "json", "--tools", "",
               "--setting-sources", "project", "--strict-mcp-config", "--disable-slash-commands",
               "--no-session-persistence"]
        proc = subprocess.run(cmd, input=prompt, capture_output=True, text=True, timeout=600, cwd=WS_ROOT)
        try:
            text = json.loads(proc.stdout).get("result", "")
        except json.JSONDecodeError:
            text = proc.stdout
        with self.lock, self.log_path.open("a") as log:
            log.write(json.dumps({"prompt_chars": len(prompt), "response": text, "rc": proc.returncode}) + "\n")
        return text


def load(path: Path) -> list[dict]:
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()]


def cmd_split(args) -> None:
    rows = load(HERE / "prompts.jsonl")
    should = [r for r in rows if r["group"] == SKILL and r["kind"] == "should"]
    near = [r for r in rows if r["group"] == SKILL and r["kind"] == "near"]
    unrelated = [r for r in rows if r["kind"] == "unrelated"]
    ep = [r for r in rows if r["group"] == "epicerie" and r["kind"] == "should"]
    br = [r for r in rows if r["group"] == "br-coordinate" and r["kind"] == "should"]
    split = {
        "train": should[:8] + near[:6] + unrelated[:2] + ep[:2] + br[:2],
        "val": should[8:] + near[6:] + unrelated[2:4] + ep[2:3] + br[2:3],
        "test": load(HERE / "heldout_dataviz.jsonl") + unrelated[4:10] + ep[3:5] + br[3:5],
    }
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(split, ensure_ascii=False, indent=1))
    print({k: len(v) for k, v in split.items()})


_built: dict[str, Path] = {}
_lock = threading.Lock()

# The instruction-file arm: the shipped description, plus one CLAUDE.md line.
CLAUDE_MD_LINE = ("For any request to create, redo or restyle a chart, graph, plot or dashboard, "
                  "load the dataviz skill before anything else.")
# The line as adopted in this repo's CLAUDE.md: "dashboard" narrowed after one false trigger.
CLAUDE_MD_NARROW = ("For any request to create, redo or restyle a chart, graph, plot or a dashboard of charts, "
                    "load the dataviz skill before anything else.")


def workspace(description: str, claude_md: str | None = None) -> Path:
    key = hashlib.sha256((description + "\0" + (claude_md or "")).encode()).hexdigest()[:10]
    with _lock:
        if key not in _built:
            ws = WS_ROOT / f"gepa-{key}"
            build_workspace(ws, {SKILL: description}, claude_md)
            _built[key] = ws
        return _built[key]


def run_example(description: str, example: dict, log: Path, arm: str, seed: int = 0,
                claude_md: str | None = None) -> tuple[float, dict]:
    r = run_one(workspace(description, claude_md), example["prompt"])
    should = SKILL in example["expect"]
    loaded = SKILL in r["first"]
    score = float(should == loaded)
    calls = [f"{c['name']}({c.get('skill') or ''})" if c["name"] == "Skill" else c["name"] for c in r["calls"][:4]]
    info = {
        "message": example["prompt"],
        "should_load_dataviz": should,
        "loaded_first": r["first"] or "nothing",
        "first_actions": calls or "answered without tools",
        "reasoning_summary": " ".join(r["thinking"])[:900] or "(none)",
        "verdict": "right" if score else ("missed: did not load dataviz first" if should else "false trigger: loaded dataviz"),
    }
    with _lock, log.open("a") as f:
        f.write(json.dumps({"arm": arm, "seed": seed, "id": example["id"], "score": score,
                            "description_sha": hashlib.sha256(description.encode()).hexdigest()[:10]} | info,
                           ensure_ascii=False) + "\n")
    return score, info


def cmd_train(args) -> None:
    from gepa.optimize_anything import EngineConfig, GEPAConfig, ReflectionConfig, optimize_anything

    run_dir = Path(args.run_dir)
    split = json.loads((run_dir / "split.json").read_text())
    seed_description = (HERE / "seeds" / f"{SKILL}.txt").read_text().strip()
    log = run_dir / "train_rollouts.jsonl"

    def evaluator(candidate, example):
        return run_example(candidate["description"], example, log, "train")

    config = GEPAConfig(
        engine=EngineConfig(max_metric_calls=args.budget, run_dir=str(run_dir / "gepa"), seed=42,
                            parallel=True, max_workers=args.workers, cache_evaluation=True,
                            candidate_selection_strategy="pareto"),
        reflection=ReflectionConfig(
            reflection_lm=ClaudeReflector(args.reflection_model, run_dir / "reflections.jsonl"),
            reflection_minibatch_size=4, skip_perfect_score=True, perfect_score=1.0,
            reflection_prompt_template=TEMPLATE),
    )
    result = optimize_anything(seed_candidate={"description": seed_description}, evaluator=evaluator,
                               dataset=split["train"], valset=split["val"], config=config)
    summary = {
        "best_idx": result.best_idx,
        "best": result.best_candidate["description"],
        "val_aggregate_scores": list(result.val_aggregate_scores),
        "candidates": [c["description"] for c in result.candidates],
        "total_metric_calls": getattr(result, "total_metric_calls", None),
    }
    (run_dir / "train_result.json").write_text(json.dumps(summary, indent=1, ensure_ascii=False))
    (run_dir / "best.txt").write_text(summary["best"])
    print(json.dumps({k: v for k, v in summary.items() if k != "candidates"}, indent=1, ensure_ascii=False)[:3000])


def cmd_eval(args) -> None:
    run_dir = Path(args.run_dir)
    split = json.loads((run_dir / "split.json").read_text())
    seed_description = (HERE / "seeds" / f"{SKILL}.txt").read_text().strip()
    arms = {
        "seed": (seed_description, None),
        "control": ((HERE / "seeds" / f"{SKILL}_control.txt").read_text().strip(), None),
        "gepa": ((run_dir / "best.txt").read_text().strip(), None),
        "claude_md": (seed_description, CLAUDE_MD_LINE),
        "claude_md_narrow": (seed_description, CLAUDE_MD_NARROW),
    }
    if args.arms:
        arms = {k: v for k, v in arms.items() if k in args.arms.split(",")}
    log = run_dir / "test_rollouts.jsonl"
    done = {(r["arm"], r["id"], r["seed"]) for r in load(log)} if log.exists() else set()
    jobs = [(arm, ex, s) for arm in arms for ex in split["test"] for s in range(args.seeds)
            if (arm, ex["id"], s) not in done]
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(lambda j: run_example(arms[j[0]][0], j[1], log, j[0], j[2], arms[j[0]][1]), jobs))
    report(log, split)


def report(log: Path, split: dict) -> None:
    rows = load(log)
    print(f"{'arm':16s} {'right':>8s} {'recall':>8s} {'false trig.':>12s}")
    for arm in ("seed", "control", "gepa", "claude_md", "claude_md_narrow"):
        sel = [r for r in rows if r["arm"] == arm]
        if not sel:
            continue
        pos = [r for r in sel if r["should_load_dataviz"]]
        neg = [r for r in sel if not r["should_load_dataviz"]]
        print(f"{arm:16s} {sum(r['score'] for r in sel):4.0f}/{len(sel):<3d} "
              f"{sum(r['score'] for r in pos) / len(pos):8.2f} {sum(1 - r['score'] for r in neg):6.0f}/{len(neg)}")


def main() -> None:
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("split")
    s.add_argument("--out", required=True)
    t = sub.add_parser("train")
    t.add_argument("--run-dir", required=True)
    t.add_argument("--budget", type=int, default=160)
    t.add_argument("--workers", type=int, default=4)
    t.add_argument("--reflection-model", default="sonnet")
    e = sub.add_parser("eval")
    e.add_argument("--run-dir", required=True)
    e.add_argument("--seeds", type=int, default=2)
    e.add_argument("--workers", type=int, default=4)
    e.add_argument("--arms", help="comma-separated subset: seed,control,gepa,claude_md,claude_md_narrow")
    a = ap.parse_args()
    {"split": cmd_split, "train": cmd_train, "eval": cmd_eval}[a.cmd](a)


if __name__ == "__main__":
    main()
