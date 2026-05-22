"""
run_local.py — local optimization path via HSM-II OptimizationSession (Rust + Ollama)

Calls `hsm_gepa` binary (for DSPy signatures) or invokes the HTTP optimize endpoint
when `hsm_console` is running. Falls back to a pure-Python Ollama loop if neither is
available — the same algorithm as OptimizationSession.run() but without Cargo.

Emits progress JSON to stdout line-by-line:
  {"iter": N, "best": 0.87, "improved": true, "feedback": "..."}
  {"status": "done", "iterations": 10, "best": 0.91, "winner_id": "artifact_..."}
"""

from __future__ import annotations

import json
import os
import sys
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

REPO_ROOT = Path(__file__).resolve().parents[3]
HSM_CONSOLE_URL = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847")
OLLAMA_BASE = os.environ.get(
    "OLLAMA_HOST", os.environ.get("HSM_OLLAMA_EMBED_URL", "http://127.0.0.1:11434")
).rstrip("/")
DEFAULT_MODEL = os.environ.get("HSM_OPTIMIZE_MODEL", "qwen2.5:7b")


# ── data types (mirrors Rust types) ──────────────────────────────────────────

@dataclass
class ASI:
    text: list[str] = field(default_factory=list)
    scores: dict[str, float] = field(default_factory=dict)

    def log(self, msg: str) -> "ASI":
        self.text.append(msg)
        return self

    def last_feedback(self) -> str:
        return self.text[-1] if self.text else "Improve quality and specificity."


@dataclass
class Candidate:
    content: str
    score: float
    asi: ASI
    generation: int
    artifact_id: str = field(default_factory=lambda: f"artifact_{uuid.uuid4().hex[:8]}")
    parents: list[str] = field(default_factory=list)


# ── Ollama helpers ────────────────────────────────────────────────────────────

def _ollama_chat(messages: list[dict], model: str = DEFAULT_MODEL) -> str:
    import urllib.request
    payload = json.dumps({"model": model, "messages": messages, "stream": False}).encode()
    req = urllib.request.Request(
        f"{OLLAMA_BASE}/api/chat",
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    timeout = int(os.environ.get("HSM_OPTIMIZE_TIMEOUT_S", "120"))
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        data = json.loads(resp.read())
    return data.get("message", {}).get("content", "").strip()


def _evaluate(content: str, objective: str, model: str) -> tuple[float, Optional[str], str]:
    """Returns (score, sharpened_or_None, feedback)."""
    system = (
        "You are a strict quality judge.\n"
        "Score the artifact 0.0-1.0 on specificity, correctness, and objective alignment.\n"
        "Reply ONLY in:\n"
        "SCORE: <float>\n"
        "FEEDBACK: <one line>\n"
        "SHARPENED: <improved version or NONE>"
    )
    user = f"Objective: {objective}\n\nArtifact:\n```\n{content}\n```\n\nEvaluate."
    response = _ollama_chat(
        [{"role": "system", "content": system}, {"role": "user", "content": user}],
        model,
    )
    score, sharpened, feedback = 0.5, None, "no feedback"
    for line in response.splitlines():
        if line.startswith("SCORE:"):
            try:
                score = max(0.0, min(1.0, float(line.split(":", 1)[1].strip())))
            except ValueError:
                pass
        elif line.startswith("FEEDBACK:"):
            feedback = line.split(":", 1)[1].strip()
        elif line.startswith("SHARPENED:"):
            val = line.split(":", 1)[1].strip()
            if val and val.upper() != "NONE" and len(val) > 20:
                sharpened = val
    return score, sharpened, feedback


def _mutate(content: str, objective: str, feedback: str, model: str) -> str:
    system = (
        f"You are an expert optimizer. Task: {objective}\n"
        "Improve the artifact based on the feedback. "
        "Return ONLY the improved artifact, no preamble."
    )
    user = (
        f"Feedback: {feedback}\n\n"
        f"Current artifact:\n```\n{content}\n```\n\n"
        "Rewrite it to fix the issues. Reply with the improved artifact only."
    )
    return _ollama_chat(
        [{"role": "system", "content": system}, {"role": "user", "content": user}],
        model,
    ) or content


def _crossover(a: str, b: str, objective: str, model: str) -> str:
    user = (
        f"Merge the best parts of these two artifacts to satisfy: {objective}\n"
        f"Artifact A:\n```\n{a}\n```\n\nArtifact B:\n```\n{b}\n```\n\n"
        "Return only the merged artifact."
    )
    return _ollama_chat([{"role": "user", "content": user}], model) or a


# ── main optimization loop ────────────────────────────────────────────────────

def run_local(
    artifact: str,
    objective: str,
    max_iter: int = 10,
    population: int = 5,
    mode: str = "single_task",
    model: str = DEFAULT_MODEL,
    eval_mode: str = "llm_judge",
    session_id: Optional[str] = None,
) -> dict[str, Any]:
    """
    Run the local GEPA-inspired evolutionary loop.
    Returns the run result dict with best candidate and full lineage.
    """
    session_id = session_id or f"gepa_{uuid.uuid4().hex[:12]}"
    patience = int(os.environ.get("GEPA_PATIENCE", "3"))
    improvement_threshold = float(os.environ.get("GEPA_THRESHOLD", "0.01"))

    emit = lambda d: print(json.dumps(d), flush=True)

    # ── seed ──────────────────────────────────────────────────────────────────
    seed_score, seed_sharp, seed_fb = _evaluate(artifact, objective, model)
    seed_content = seed_sharp or artifact
    candidates: list[Candidate] = [
        Candidate(
            content=seed_content,
            score=seed_score,
            asi=ASI().log(seed_fb),
            generation=0,
        )
    ]
    best_score = seed_score
    no_improve = 0

    emit({"iter": 0, "best": round(seed_score, 4), "improved": True, "feedback": seed_fb})

    lineage: list[dict] = [
        {
            "id": candidates[0].artifact_id,
            "generation": 0,
            "score": seed_score,
            "feedback": seed_fb,
            "parents": [],
        }
    ]

    # ── evolutionary loop ─────────────────────────────────────────────────────
    for it in range(1, max_iter + 1):
        candidates.sort(key=lambda c: c.score, reverse=True)
        elite = candidates[: max(1, population // 2)]
        offspring: list[Candidate] = []

        for parent in elite:
            feedback = parent.asi.last_feedback()
            mutated = _mutate(parent.content, objective, feedback, model)
            score, sharp, fb = _evaluate(mutated, objective, model)
            final = sharp or mutated
            child = Candidate(
                content=final,
                score=score,
                asi=ASI().log(fb),
                generation=it,
                parents=[parent.artifact_id],
            )
            offspring.append(child)
            lineage.append(
                {
                    "id": child.artifact_id,
                    "generation": it,
                    "score": score,
                    "feedback": fb,
                    "parents": [parent.artifact_id],
                    "op": "mutation",
                }
            )

        if mode != "single_task" and len(elite) >= 2:
            crossed = _crossover(elite[0].content, elite[1].content, objective, model)
            score, sharp, fb = _evaluate(crossed, objective, model)
            child = Candidate(
                content=sharp or crossed,
                score=score,
                asi=ASI().log(fb),
                generation=it,
                parents=[elite[0].artifact_id, elite[1].artifact_id],
            )
            offspring.append(child)
            lineage.append(
                {
                    "id": child.artifact_id,
                    "generation": it,
                    "score": score,
                    "feedback": fb,
                    "parents": [elite[0].artifact_id, elite[1].artifact_id],
                    "op": "crossover",
                }
            )

        candidates.extend(offspring)
        candidates.sort(key=lambda c: c.score, reverse=True)
        candidates = candidates[: population * 2]

        current_best = candidates[0].score
        improved = current_best > best_score + improvement_threshold

        if improved:
            best_score = current_best
            no_improve = 0
        else:
            no_improve += 1

        fb = candidates[0].asi.last_feedback()
        emit({"iter": it, "best": round(best_score, 4), "improved": improved, "feedback": fb})

        if no_improve >= patience:
            emit(
                {
                    "iter": it,
                    "status": "early_stop",
                    "reason": f"no improvement for {patience} iters",
                    "best": round(best_score, 4),
                }
            )
            break

    winner = candidates[0]
    emit(
        {
            "status": "done",
            "iterations": it,
            "best": round(best_score, 4),
            "winner_id": winner.artifact_id,
        }
    )

    return {
        "session_id": session_id,
        "winner_content": winner.content,
        "winner_score": winner.score,
        "seed_score": seed_score,
        "delta": round(winner.score - seed_score, 4),
        "iterations": it,
        "lineage": lineage,
        "model": model,
        "mode": mode,
        "objective": objective,
    }


# ── CLI entry point ───────────────────────────────────────────────────────────

if __name__ == "__main__":
    import argparse

    p = argparse.ArgumentParser(description="GEPA local optimization loop")
    p.add_argument("artifact_ref", help="Inline text, file:/path, skill:slug, memory:id")
    p.add_argument("--objective", default="")
    p.add_argument("--max-iter", type=int, default=10)
    p.add_argument("--population", type=int, default=5)
    p.add_argument("--mode", default="single_task",
                   choices=["single_task", "multi_task", "generalization"])
    p.add_argument("--model", default=DEFAULT_MODEL)
    p.add_argument("--eval-mode", default="llm_judge")
    p.add_argument("--session-id", default=None)
    p.add_argument("--out-dir", default=None,
                   help="Directory to write best_artifact.txt + lineage.json")
    args = p.parse_args()

    # Resolve artifact
    sys.path.insert(0, str(Path(__file__).parent))
    from artifact_io import resolve_artifact, detect_artifact_type, default_objective

    content, label = resolve_artifact(args.artifact_ref)
    atype = detect_artifact_type(content, label)
    objective = args.objective or default_objective(atype)

    result = run_local(
        artifact=content,
        objective=objective,
        max_iter=args.max_iter,
        population=args.population,
        mode=args.mode,
        model=args.model,
        eval_mode=args.eval_mode,
        session_id=args.session_id,
    )

    if args.out_dir:
        out = Path(args.out_dir)
        out.mkdir(parents=True, exist_ok=True)
        (out / "best_artifact.txt").write_text(result["winner_content"])
        (out / "lineage.json").write_text(json.dumps(result["lineage"], indent=2))
        summary = (
            f"# GEPA Run Summary\n\n"
            f"**Session:** {result['session_id']}\n"
            f"**Objective:** {result['objective']}\n"
            f"**Model:** {result['model']}\n"
            f"**Mode:** {result['mode']}\n\n"
            f"## Score\n\n"
            f"Seed: {result['seed_score']:.4f} → Best: {result['winner_score']:.4f} "
            f"(+{result['delta']:.4f})\n\n"
            f"Iterations: {result['iterations']}\n\n"
            f"## Winner (preview)\n\n"
            f"```\n{result['winner_content'][:500]}{'...' if len(result['winner_content']) > 500 else ''}\n```\n"
        )
        (out / "run_summary.md").write_text(summary)
        print(f"\nResults written to: {out}", file=sys.stderr)
