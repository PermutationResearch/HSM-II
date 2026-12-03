#!/usr/bin/env python3
"""gskill trial driver: split tasks, learn a skill with GEPA, evaluate on held-out tasks.

    python trial.py split --tasks tasks.json --out-dir RUN --test 35 --val 15 --train 50
    python trial.py train --run-dir RUN --base BASE --venv VENV --budget 150
    python trial.py eval  --run-dir RUN --base BASE --venv VENV
    python trial.py report --run-dir RUN

The agent is headless Claude Code (Haiku). The reflection model is Claude Sonnet
through `claude -p` with no tools. GEPA sees only train and val; test is used once.
"""

from __future__ import annotations

import argparse
import json
import math
import random
import subprocess
import threading
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from agent import run_task

REFLECTION_TEMPLATE = """You are helping an AI coding agent learn skills for fixing bugs in one software repository: a Python codebase whose `scripts/meta-harness` directory holds evaluation tooling and a unittest/pytest suite. Each task gives the agent a short bug report (failing-test count plus one failure excerpt); the agent must fix the source without touching tests. A run passes only if the previously failing tests pass and no other test regresses.

The agent's tools: Read, Edit, Write, Glob, Grep, and a restricted Bash that allows `.venv/bin/python -m pytest ...`, ls, grep, sed -n, head, tail and wc. Other shell commands may be denied.

Current skills document (empty means no skills yet):
```
<curr_param>
```

Evaluation data from recent runs with these skills (task, agent trace, test feedback, score):
```
<side_info>
```

Write an improved skills document. Cover what helps on this repository: terminal and test-running habits, repository-specific knowledge (layout, conventions, recurring code patterns), debugging strategies, and code-editing patterns. Reinforce what led to passes and fix what led to failures or wasted steps. Generalize: these exact bugs will not recur, so do not describe individual bugs or their fixes. Do not add rules without evidence. Keep it concise, under 450 words.

Return the complete skills document inside a single ``` block."""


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
               "--no-session-persistence", "--no-chrome"]
        proc = subprocess.run(cmd, input=prompt, capture_output=True, text=True, timeout=600)
        try:
            text = json.loads(proc.stdout).get("result", "")
        except json.JSONDecodeError:
            text = proc.stdout
        with self.lock, self.log_path.open("a") as log:
            log.write(json.dumps({"prompt_chars": len(prompt), "response": text, "rc": proc.returncode}) + "\n")
        return text


def _load(path: Path):
    return json.loads(path.read_text())


def cmd_split(args) -> None:
    data = _load(args.tasks)
    tasks = list(data["tasks"])
    random.Random(args.seed).shuffle(tasks)
    need = args.test + args.val + args.train
    if len(tasks) < args.test + args.val + 10:
        raise SystemExit(f"only {len(tasks)} tasks; need at least {args.test + args.val + 10}")
    split = {
        "test": tasks[: args.test],
        "val": tasks[args.test : args.test + args.val],
        "train": tasks[args.test + args.val : need],
        "base_pass": data["base_pass"],
    }
    args.out_dir.mkdir(parents=True, exist_ok=True)
    (args.out_dir / "split.json").write_text(json.dumps(split))
    print({k: len(v) for k, v in split.items() if k != "base_pass"})


def _runner(args, split, log_name: str):
    work_root = args.run_dir / "workspaces"
    work_root.mkdir(exist_ok=True)
    base_pass = set(split["base_pass"])
    log_path = args.run_dir / log_name
    lock = threading.Lock()

    def run(task: dict, skill: str, arm: str) -> tuple[float, dict]:
        score, info = run_task(task, skill, base=args.base, venv=args.venv, base_pass=base_pass,
                               work_root=work_root, model=args.model)
        with lock, log_path.open("a") as log:
            log.write(json.dumps({"arm": arm, "task": task["instance_id"], "score": score,
                                  "skill_sha": str(hash(skill)), "info": info}) + "\n")
        return score, info

    return run


def cmd_train(args) -> None:
    from gepa.optimize_anything import EngineConfig, GEPAConfig, ReflectionConfig, optimize_anything

    split = _load(args.run_dir / "split.json")
    run = _runner(args, split, "train_rollouts.jsonl")

    def evaluator(candidate, example):
        score, info = run(example, candidate["skills"], "train")
        info = {k: v for k, v in info.items() if k != "_meta"}
        return score, info

    config = GEPAConfig(
        engine=EngineConfig(max_metric_calls=args.budget, run_dir=str(args.run_dir / "gepa"), seed=42,
                            parallel=True, max_workers=args.workers, cache_evaluation=True,
                            candidate_selection_strategy="pareto"),
        reflection=ReflectionConfig(
            reflection_lm=ClaudeReflector(args.reflection_model, args.run_dir / "reflections.jsonl"),
            reflection_minibatch_size=3, skip_perfect_score=True, perfect_score=1.0,
            reflection_prompt_template=REFLECTION_TEMPLATE),
    )
    result = optimize_anything(seed_candidate={"skills": ""}, evaluator=evaluator,
                               dataset=split["train"], valset=split["val"], config=config)
    candidates = [c["skills"] for c in result.candidates]
    summary = {
        "best_idx": result.best_idx,
        "best_skill": result.best_candidate["skills"],
        "val_aggregate_scores": list(result.val_aggregate_scores),
        "candidates": candidates,
        "total_metric_calls": getattr(result, "total_metric_calls", None),
    }
    (args.run_dir / "train_result.json").write_text(json.dumps(summary, indent=1))
    (args.run_dir / "best_skill.md").write_text(summary["best_skill"])
    print(json.dumps({k: v for k, v in summary.items() if k != "candidates"}, indent=1)[:3000])


def cmd_eval(args) -> None:
    split = _load(args.run_dir / "split.json")
    skill = (args.skill_file or args.run_dir / "best_skill.md").read_text()
    if not skill.strip():
        raise SystemExit("learned skill is empty; GEPA kept the seed, nothing to compare")
    arms = {"baseline": "", "skill": skill}
    if args.control_file:
        arms = {"control": args.control_file.read_text()}
    run = _runner(args, split, "test_rollouts.jsonl")
    done = set()
    log = args.run_dir / "test_rollouts.jsonl"
    if log.exists():
        done = {(r["arm"], r["task"]) for r in map(json.loads, log.read_text().splitlines())}
    jobs = [(task, arm) for task in split["test"] for arm in arms if (arm, task["instance_id"]) not in done]
    with ThreadPoolExecutor(max_workers=args.workers) as pool:
        list(pool.map(lambda job: run(job[0], arms[job[1]], job[1]), jobs))
    cmd_report(args)


def _mcnemar_exact(b: int, c: int) -> float:
    n = b + c
    if n == 0:
        return 1.0
    k = min(b, c)
    tail = sum(math.comb(n, i) for i in range(k + 1)) / 2**n
    return min(1.0, 2 * tail)


def _arm_stats(arm_rows: list[dict]) -> dict:
    n = max(1, len(arm_rows))
    stats = {
        "passed": sum(r["score"] for r in arm_rows),
        "mean_elapsed_s": round(sum(r["info"]["_meta"]["elapsed"] for r in arm_rows) / n, 1),
        "mean_tool_calls": round(sum(r["info"]["_meta"]["n_tool_calls"] for r in arm_rows) / n, 1),
        "timeouts": sum(1 for r in arm_rows if r["info"]["_meta"]["timed_out"]),
        "statuses": {},
    }
    for r in arm_rows:
        status = r["info"]["Feedback"]["Status"]
        stats["statuses"][status] = stats["statuses"].get(status, 0) + 1
    return stats


def _paired(by: dict, a: str, b: str) -> dict:
    tasks = [v for v in by.values() if a in v and b in v]
    a_only = sorted(v[a]["task"] for v in tasks if v[a]["score"] == 1 and v[b]["score"] == 0)
    b_only = sorted(v[b]["task"] for v in tasks if v[b]["score"] == 1 and v[a]["score"] == 0)
    return {"paired_tasks": len(tasks), a: _arm_stats([v[a] for v in tasks]), b: _arm_stats([v[b] for v in tasks]),
            f"{a}_only_passes": a_only, f"{b}_only_passes": b_only,
            "mcnemar_exact_p": round(_mcnemar_exact(len(a_only), len(b_only)), 6)}


def cmd_report(args) -> None:
    rows = [json.loads(line) for line in (args.run_dir / "test_rollouts.jsonl").read_text().splitlines()]
    by: dict = {}
    for row in rows:
        by.setdefault(row["task"], {})[row["arm"]] = row
    arms = sorted({row["arm"] for row in rows})
    out = {f"{a}_vs_{b}": _paired(by, a, b) for a in arms for b in arms if a < b}
    (args.run_dir / "report.json").write_text(json.dumps(out, indent=1))
    print(json.dumps(out, indent=1))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("split")
    p.add_argument("--tasks", type=Path, required=True)
    p.add_argument("--out-dir", type=Path, required=True)
    p.add_argument("--test", type=int, default=35)
    p.add_argument("--val", type=int, default=15)
    p.add_argument("--train", type=int, default=50)
    p.add_argument("--seed", type=int, default=42)
    for name in ("train", "eval"):
        p = sub.add_parser(name)
        p.add_argument("--run-dir", type=Path, required=True)
        p.add_argument("--base", type=Path, required=True)
        p.add_argument("--venv", type=Path, required=True)
        p.add_argument("--model", default="haiku")
        p.add_argument("--workers", type=int, default=4)
        if name == "train":
            p.add_argument("--budget", type=int, default=150)
            p.add_argument("--reflection-model", default="sonnet")
        else:
            p.add_argument("--skill-file", type=Path)
            p.add_argument("--control-file", type=Path, help="run only a 'control' arm with this CLAUDE.md text")
    p = sub.add_parser("report")
    p.add_argument("--run-dir", type=Path, required=True)
    args = parser.parse_args()
    {"split": cmd_split, "train": cmd_train, "eval": cmd_eval, "report": cmd_report}[args.cmd](args)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
