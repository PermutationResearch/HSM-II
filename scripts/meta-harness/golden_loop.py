"""
golden_loop.py — Close the golden-trajectory loop: score live rollouts, propose one
bounded prompt-policy rule, A/B it on every golden task, and emit review-only
promotion inputs.

    discover   baseline rollouts, tasks x seeds        -> scorecard
    propose    most frequent first deviation           -> one rule (filled delta)
    evaluate   fresh baseline vs candidate, interleaved -> verdict
    emit       filled delta, before/after metrics, and (with --baseline-policy)
               baseline + candidate RuntimePolicy

The outputs feed company_os_promote_delta.py as they are. Nothing here posts,
approves, or activates policy; Company OS governance owns that.

The evaluation arm is fresh. Comparing the candidate against the same baseline
runs the rule was mined from would favour it by selection alone.

Candidate injection: during evaluation the rule rides along as a task note
(evaluate_turn.py --extra-notes), not as a RuntimePolicy experiment layer. The
verdict records this as `injection: task_note`; the paired runtime release
gate checks the real policy placement before promotion.

Rollout layout under --out-dir:
    <arm>/<task label>/seed<k>.ndjson     arm = discovery | baseline | candidate

A rollout is invalid (an infrastructure failure, not an agent deviation) when
its file is missing, empty, or unparseable, or when it has an error line and no
tool calls. The gate refuses any arm with an invalid rollout.

Usage:
    python3 scripts/meta-harness/golden_loop.py score --pack PACK --rollouts DIR
    python3 scripts/meta-harness/golden_loop.py run --pack PACK --company-id UUID \\
        --out-dir DIR [--seeds 3] [--baseline-policy POLICY.json] [--discovery DIR] \\
        [--runner-arg=--host-model-binding-file --runner-arg=binding.json]

Exit codes: 0 candidate accepted, 1 candidate rejected, 2 nothing to propose or bad input.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from collections import Counter
from pathlib import Path
from typing import Callable

from company_os_harness_candidate_policy import build_runtime_policy_candidate
from evaluate_turn import score_turn
from golden_trajectory import check_trajectory, parse_trajectory
from harness_delta_filled import FILLED_SCHEMA, validate_filled_delta
from kpi_verifier import _extract_tool_calls
from pack_loader import load_pack

HERE = Path(__file__).resolve().parent
PROMPT_TARGET = "web/company-console/app/lib/agent-chat-prompt-policy.mjs"
RULE_ACTOR = "golden_loop_candidate"
DEFERRED = {"op": "defer", "target": None, "summary": "Not selected for this single-cause candidate.", "text": None}

# (task, extra notes, output path) -> writes one NDJSON rollout
Runner = Callable[[dict, list, Path], None]


# ── Scoring ──────────────────────────────────────────────────────────────────

def golden_tasks(pack: dict) -> list[dict]:
    tasks = [t for t in pack["tasks"] if isinstance((t.get("kpis") or {}).get("tool_trajectory"), dict)]
    if not tasks:
        raise ValueError("pack has no kpis.tool_trajectory tasks")
    for t in tasks:
        parse_trajectory(t["kpis"]["tool_trajectory"])
    return tasks


def score_rollout(path: Path, spec: dict) -> dict:
    if not path.is_file():
        return {"rollout": path.name, "valid": False, "reason": "missing"}
    lines = []
    for raw in path.read_text().splitlines():
        if raw.strip():
            try:
                line = json.loads(raw)
            except json.JSONDecodeError:
                return {"rollout": path.name, "valid": False, "reason": "unparseable NDJSON"}
            if isinstance(line, dict):
                lines.append(line)
    if not lines:
        return {"rollout": path.name, "valid": False, "reason": "empty"}
    tools = _extract_tool_calls(lines)
    if not tools and any(line.get("type") == "error" for line in lines):
        return {"rollout": path.name, "valid": False, "reason": "error before any tool call"}
    result = check_trajectory(tools, spec)
    return {
        "rollout": path.name,
        "valid": True,
        "passed": result["passed"],
        "finalized": bool(score_turn(lines, 0.0).get("finalized")),
        "tool_calls": tools,
        "first_deviation": result["first_deviation"],
        "source_trace_id": _first_str(lines, "trace_id"),
        "source_run_id": _first_str(lines, "run_id"),
    }


def _first_str(lines: list[dict], key: str) -> str | None:
    """Same provenance lookup as company_os_refiner_pass.py: a top-level string field."""
    return next((line[key] for line in lines if isinstance(line.get(key), str) and line[key]), None)


def _rollout_paths(arm_dir: Path, label: str) -> list[Path]:
    flat = arm_dir / f"{label}.ndjson"  # meta_harness.py results/ layout: one run per task
    if flat.is_file():
        return [flat]
    return sorted((arm_dir / label).glob("*.ndjson"))


def scorecard(pack: dict, arm_dir: Path) -> dict:
    tasks: dict[str, dict] = {}
    for task in golden_tasks(pack):
        runs = [score_rollout(p, task["kpis"]["tool_trajectory"]) for p in _rollout_paths(arm_dir, task["label"])]
        valid = [r for r in runs if r["valid"]]
        tasks[task["label"]] = {
            "runs": len(runs),
            "valid": len(valid),
            "passed": sum(r["passed"] for r in valid),
            "finalized": sum(r["finalized"] for r in valid),
            "rollouts": runs,
        }
    return {"arm_dir": str(arm_dir), "tasks": tasks}


def arm_metrics(card: dict, arm: str) -> dict:
    """Metrics in the shape company_os_promote_delta.py validates (n, finalize_rate)."""
    tasks = card["tasks"].values()
    n = sum(t["valid"] for t in tasks)
    return {
        "arm": arm,
        "source": "golden_loop",
        "n": n,
        "finalize_rate": round(sum(t["finalized"] for t in tasks) / n, 4) if n else 0.0,
        "golden_pass_rate": round(sum(t["passed"] for t in tasks) / n, 4) if n else 0.0,
        "per_task": {
            label: {k: t[k] for k in ("runs", "valid", "passed", "finalized")}
            for label, t in card["tasks"].items()
        },
    }


# ── Proposal ─────────────────────────────────────────────────────────────────

def _condition(task: dict) -> str:
    tags = [str(t) for t in task.get("slice_tags") or []]
    return " / ".join(tags) if tags else task["label"].replace("_", " ")


def rule_for(task: dict, deviation: dict) -> tuple[str, list[str]]:
    """One prompt rule built from the golden DAG edge, never from the task prompt.

    Also returns the tools the rule tells the agent to call, which must exist
    on the surface under test.
    """
    spec = parse_trajectory(task["kpis"]["tool_trajectory"])
    steps = {s["id"]: s for s in spec["steps"]}
    kind, tool = deviation["kind"], deviation["tool"]
    if kind == "forbidden":
        return f"For {_condition(task)} requests, never call {', '.join(spec['forbidden'])}.", []
    preds = [steps[p]["tool"] for p in steps[deviation["step"]]["after"]]
    if kind == "out_of_order":
        return f"Call {' and '.join(preds)} before calling {tool}.", preds
    if preds:
        return f"After {' and '.join(preds)}, call {tool} before you answer.", [*preds, tool]
    return f"For {_condition(task)} requests, start by calling {tool}.", [tool]


def propose(pack: dict, card: dict, existing_text: str = "") -> tuple[dict | None, list[str]]:
    """Pick the most frequent first deviation whose rule is new and callable.

    A rule may only ask for tools some valid rollout called. A golden step whose
    tool the surface under test never exposes cannot be fixed by prompting, and
    a rule naming it would teach the agent to call a tool it does not have.
    Returns (proposal or None, reasons for each skipped deviation).
    """
    by_label = {t["label"]: t for t in golden_tasks(pack)}
    order = list(by_label)
    counts: Counter = Counter()
    sources: dict[tuple, list[dict]] = {}
    observed: set[str] = set()
    for label, entry in card["tasks"].items():
        for run in entry["rollouts"]:
            if not run["valid"]:
                continue
            observed.update(run["tool_calls"])
            dev = run["first_deviation"]
            if dev:
                key = (label, dev["kind"], dev["step"], dev["tool"])
                counts[key] += 1
                sources.setdefault(key, []).append(
                    {k: run[k] for k in ("rollout", "source_trace_id", "source_run_id")}
                )
    skipped: list[str] = []
    ranked = sorted(counts.items(), key=lambda kv: (-kv[1], order.index(kv[0][0]), kv[0][1:]))
    for key, count in ranked:
        label, kind, step, tool = key
        dev = {"kind": kind, "step": step, "tool": tool}
        rule, needs = rule_for(by_label[label], dev)
        unseen = sorted(set(needs) - observed)
        if unseen:
            skipped.append(f"{label}/{step or tool} {kind}: no rollout ever called {', '.join(unseen)}")
        elif rule in existing_text:
            skipped.append(f"{label}/{step or tool} {kind}: baseline policy already says {rule!r}")
        else:
            return {"label": label, "deviation": dev, "count": count, "rule": rule, "sources": sources[key]}, skipped
    return None, skipped


def filled_delta(proposal: dict, candidate_dir: Path, pack_sha256: str) -> dict:
    dev = proposal["deviation"]
    change = {
        "op": "suggest",
        "target": PROMPT_TARGET,
        "surface": "prompt_policy",
        "summary": (
            f"Golden task {proposal['label']}: first deviation {dev['kind']} at "
            f"{dev['step'] or dev['tool']} in {proposal['count']} discovery run(s)."
        ),
        "text": proposal["rule"],
    }
    delta = {
        "schema": FILLED_SCHEMA,
        "apply_policy": "review_only",
        "scope": "company_os_agent_chat",
        "source": "golden_loop",
        "candidate_dir": str(candidate_dir.resolve()),
        "primary_failure_signature": f"golden:{dev['kind']}:{proposal['label']}/{dev['step'] or dev['tool']}",
        "proposed_change": change,
        "prompt_policy_patch": change,
        "skill_dispatch_patch": dict(DEFERRED),
        "runtime_guard_patch": dict(DEFERRED),
        "memory_policy_patch": dict(DEFERRED),
        "sub_agent_patch": dict(DEFERRED),
        "golden_evidence": {**proposal, "pack_sha256": pack_sha256},
        # Provenance for company_os_promote_delta.py: the first failing run that carried ids.
        **{
            key: next((s[key] for s in proposal["sources"] if s[key]), None)
            for key in ("source_trace_id", "source_run_id")
        },
        "risk_notes": [
            "Evaluated as a task note, not as a RuntimePolicy experiment layer; placement can change the effect.",
            "Golden packs are small; a pass-count gain on a few seeds is weak evidence.",
        ],
        "verification_plan": [
            "Re-run golden_loop.py run with more seeds before promotion.",
            "Run the paired runtime release gate with the candidate RuntimePolicy deployed.",
        ],
    }
    errors = validate_filled_delta(delta)
    if errors:
        raise ValueError("golden_loop built an invalid filled delta: " + "; ".join(errors))
    return delta


# ── Evaluation ───────────────────────────────────────────────────────────────

def rollout_arm(tasks: list[dict], arm_dir: Path, seeds: int, notes: list, runner: Runner) -> None:
    for seed in range(seeds):
        for task in tasks:
            runner(task, notes, arm_dir / task["label"] / f"seed{seed}.ndjson")


def judge(base: dict, cand: dict, target: str, seeds: int) -> dict:
    checks = {}
    short = [
        f"{arm}:{label} {t['valid']}/{seeds}"
        for arm, card in (("baseline", base), ("candidate", cand))
        for label, t in card["tasks"].items()
        if t["valid"] != seeds
    ]
    checks["all_rollouts_valid"] = {"ok": not short, "detail": short}
    b, c = base["tasks"][target]["passed"], cand["tasks"][target]["passed"]
    checks["target_improves"] = {"ok": c > b, "detail": f"{target}: {b} -> {c} of {seeds}"}
    regressed = [
        f"{label}: {t['passed']} -> {cand['tasks'][label]['passed']}"
        for label, t in base["tasks"].items()
        if cand["tasks"][label]["passed"] < t["passed"]
    ]
    checks["no_regression"] = {"ok": not regressed, "detail": regressed}
    fb, fc = arm_metrics(base, "baseline")["finalize_rate"], arm_metrics(cand, "candidate")["finalize_rate"]
    checks["finalize_not_lower"] = {"ok": fc >= fb, "detail": f"{fb} -> {fc}"}
    return {"accepted": all(v["ok"] for v in checks.values()), "checks": checks}


def evaluate_turn_runner(company_id: str, extra_args: list[str]) -> Runner:
    def run(task: dict, notes: list, out: Path) -> None:
        out.parent.mkdir(parents=True, exist_ok=True)
        cmd = [
            sys.executable, str(HERE / "evaluate_turn.py"),
            "--company-id", company_id, "--persona", task["persona"],
            "--prompt", task["prompt"], "--out", str(out), *extra_args,
        ]
        if notes:
            cmd += ["--extra-notes", json.dumps(notes)]
        subprocess.run(cmd, check=False)  # a failed turn leaves no file and scores invalid
    return run


def _sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def _git_head() -> str:
    proc = subprocess.run(["git", "-C", str(HERE), "rev-parse", "HEAD"], capture_output=True, text=True)
    return proc.stdout.strip() if proc.returncode == 0 else ""


def _write_json(path: Path, value: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")


def run_loop(
    pack_path: Path, out_dir: Path, runner: Runner, seeds: int,
    discovery_dir: Path | None = None, baseline_policy: Path | None = None,
) -> int:
    if out_dir.exists() and any(out_dir.iterdir()):
        raise ValueError(f"--out-dir {out_dir} is not empty; stale rollouts would be scored")
    pack = load_pack(pack_path)
    tasks = golden_tasks(pack)
    pack_sha = _sha256(pack_path)
    policy = json.loads(baseline_policy.read_text()) if baseline_policy else None
    existing = json.dumps(policy, ensure_ascii=False) if policy else ""

    if discovery_dir is None:
        discovery_dir = out_dir / "discovery"
        rollout_arm(tasks, discovery_dir, seeds, [], runner)
    discovery = scorecard(pack, discovery_dir)
    _write_json(out_dir / "discovery_scorecard.json", discovery)

    proposal, skipped = propose(pack, discovery, existing)
    for reason in skipped:
        print(f"skipped  {reason}")
    if proposal is None:
        print("golden_loop: nothing to propose; every valid discovery run conforms or each deviation was skipped")
        return 2

    digest = hashlib.sha256(f"{pack_sha}\n{proposal['rule']}".encode()).hexdigest()
    cand_dir = out_dir / f"golden-{digest[:12]}"
    delta = filled_delta(proposal, cand_dir, pack_sha)
    _write_json(cand_dir / "golden_delta.filled.json", delta)

    note = [{"actor": RULE_ACTOR, "text": proposal["rule"]}]
    for seed in range(seeds):  # interleave arms so drift hits both equally
        for task in tasks:
            name = task["label"]
            runner(task, [], cand_dir / "baseline" / name / f"seed{seed}.ndjson")
            runner(task, note, cand_dir / "candidate" / name / f"seed{seed}.ndjson")
    base = scorecard(pack, cand_dir / "baseline")
    cand = scorecard(pack, cand_dir / "candidate")
    _write_json(cand_dir / "before_metrics.json", arm_metrics(base, "baseline"))
    _write_json(cand_dir / "after_metrics.json", arm_metrics(cand, "candidate"))

    verdict = {
        "schema": "hsm.company_os.golden_loop_verdict.v1",
        "candidate_dir": str(cand_dir.resolve()),
        "candidate_digest": f"sha256:{digest}",
        "rule": proposal["rule"],
        "target_task": proposal["label"],
        "seeds": seeds,
        "injection": "task_note",
        "pack": str(pack_path.resolve()),
        "pack_sha256": pack_sha,
        "golden_loop_sha256": _sha256(Path(__file__)),
        "git_head": _git_head(),
        **judge(base, cand, proposal["label"], seeds),
        "activation": "none_review_only",
    }
    if verdict["accepted"] and policy is not None:
        shutil.copyfile(baseline_policy, cand_dir / "baseline_policy.json")
        _write_json(cand_dir / "candidate_policy.json", build_runtime_policy_candidate(policy, delta))
    _write_json(cand_dir / "verdict.json", verdict)
    _write_json(cand_dir / "baseline_scorecard.json", base)
    _write_json(cand_dir / "candidate_scorecard.json", cand)

    for name, check in verdict["checks"].items():
        print(f"{'PASS' if check['ok'] else 'FAIL'}  {name}: {check['detail']}")
    print(f"golden_loop: {'ACCEPTED' if verdict['accepted'] else 'REJECTED'} {cand_dir}")
    if verdict["accepted"]:
        print("next: python3 scripts/meta-harness/company_os_promote_delta.py "
              f"--filled-delta {cand_dir}/golden_delta.filled.json "
              f"--before-metrics {cand_dir}/before_metrics.json --after-metrics {cand_dir}/after_metrics.json "
              f"--baseline-policy {cand_dir}/baseline_policy.json --policy-path {cand_dir}/candidate_policy.json"
              + ("" if policy is not None else "  (rerun with --baseline-policy to write both policies)")
              + ("" if delta["source_run_id"] or delta["source_trace_id"]
                 else "  (no run_id/trace_id in the failing rollouts: pass --source-run-id)"))
    return 0 if verdict["accepted"] else 1


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    sc = sub.add_parser("score", help="score existing rollouts against a golden pack")
    sc.add_argument("--pack", type=Path, required=True)
    sc.add_argument("--rollouts", type=Path, required=True)
    rn = sub.add_parser("run", help="discover, propose, evaluate, and emit promotion inputs")
    rn.add_argument("--pack", type=Path, required=True)
    rn.add_argument("--company-id", required=True)
    rn.add_argument("--out-dir", type=Path, required=True)
    rn.add_argument("--seeds", type=int, default=3)
    rn.add_argument("--discovery", type=Path, help="reuse these rollouts instead of a discovery arm")
    rn.add_argument("--baseline-policy", type=Path, help="exact active RuntimePolicy JSON")
    rn.add_argument("--runner-arg", action="append", default=[], help="extra evaluate_turn.py argument")
    args = ap.parse_args(argv)
    try:
        if args.cmd == "score":
            card = scorecard(load_pack(args.pack), args.rollouts)
            print(json.dumps({**card, "metrics": arm_metrics(card, "scored")}, indent=2))
            return 0
        if args.seeds < 1:
            raise ValueError("--seeds must be at least 1")
        runner = evaluate_turn_runner(args.company_id, args.runner_arg)
        return run_loop(args.pack, args.out_dir, runner, args.seeds, args.discovery, args.baseline_policy)
    except (OSError, ValueError, json.JSONDecodeError) as e:
        print(f"golden_loop: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
