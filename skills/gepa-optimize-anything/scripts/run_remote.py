"""
run_remote.py — remote optimization path via the GEPA Python API (gepa-ai.github.io)

Requires: pip install gepa  (or GEPA_API_KEY + requests)
Falls back gracefully to run_local.py if the package is not installed.

Usage:
  python run_remote.py skill:my-skill --objective "improve triggers"
  GEPA_API_KEY=... python run_remote.py file:prompt.txt --max-iter 50
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

GEPA_API_KEY = os.environ.get("GEPA_API_KEY", "")
DEFAULT_MODEL = os.environ.get("GEPA_REMOTE_MODEL", "claude-sonnet-4-6")


def _build_eval_fn(eval_mode: str, objective: str):
    """
    Build a GEPA-compatible eval function for the given mode.
    GEPA's optimize_anything accepts eval_fn(artifact: str) -> float.
    """
    if eval_mode == "keyword":
        # Fast heuristic: score = fraction of required keywords present
        import re
        rubric_path = (
            Path(__file__).parent.parent / "evals" / "rubrics" / "keyword_required.txt"
        )
        if rubric_path.exists():
            required = [
                line.strip() for line in rubric_path.read_text().splitlines() if line.strip()
            ]
        else:
            required = objective.lower().split()[:10]

        def keyword_eval(artifact: str) -> float:
            low = artifact.lower()
            hits = sum(1 for kw in required if kw in low)
            return hits / len(required) if required else 0.5

        return keyword_eval

    elif eval_mode.startswith("domain:"):
        domain = eval_mode[7:]
        rubric_path = Path(__file__).parent.parent / "evals" / "rubrics" / f"{domain}.md"
        rubric = rubric_path.read_text() if rubric_path.exists() else f"Domain: {domain}"

        def domain_eval(artifact: str) -> float:
            # Use local LLM judge with domain rubric
            sys.path.insert(0, str(Path(__file__).parent))
            from run_local import _evaluate, DEFAULT_MODEL as local_model
            extended_objective = f"{objective}\n\nDomain rubric:\n{rubric}"
            score, _, _ = _evaluate(artifact, extended_objective, local_model)
            return score

        return domain_eval

    else:
        # Default: LLM judge via local Ollama (cheaper than remote for scoring)
        sys.path.insert(0, str(Path(__file__).parent))
        from run_local import _evaluate, DEFAULT_MODEL as local_model

        def llm_judge_eval(artifact: str) -> float:
            score, _, _ = _evaluate(artifact, objective, local_model)
            return score

        return llm_judge_eval


def run_remote(
    artifact: str,
    objective: str,
    max_iter: int = 50,
    population: int = 8,
    mode: str = "single_task",
    eval_mode: str = "llm_judge",
    session_id: str | None = None,
) -> dict:
    """
    Run GEPA remote optimization. Falls back to run_local if gepa package unavailable.
    """
    if not GEPA_API_KEY:
        print(
            json.dumps({
                "warning": "GEPA_API_KEY not set, falling back to local path",
                "hint": "Set GEPA_API_KEY env var for the remote GEPA API",
            }),
            flush=True,
        )
        sys.path.insert(0, str(Path(__file__).parent))
        from run_local import run_local
        return run_local(
            artifact=artifact,
            objective=objective,
            max_iter=max_iter,
            population=population,
            mode=mode,
            eval_mode=eval_mode,
            session_id=session_id,
        )

    try:
        # Try the gepa Python package (pip install gepa)
        from gepa import optimize_anything, OptimizationConfig  # type: ignore
    except ImportError:
        print(
            json.dumps({
                "warning": "gepa package not installed (pip install gepa), falling back to local path",
            }),
            flush=True,
        )
        sys.path.insert(0, str(Path(__file__).parent))
        from run_local import run_local
        return run_local(
            artifact=artifact,
            objective=objective,
            max_iter=max_iter,
            population=population,
            mode=mode,
            eval_mode=eval_mode,
            session_id=session_id,
        )

    import uuid
    session_id = session_id or f"gepa_remote_{uuid.uuid4().hex[:12]}"
    eval_fn = _build_eval_fn(eval_mode, objective)

    gepa_mode_map = {
        "single_task": "single",
        "multi_task": "multi",
        "generalization": "generalization",
    }

    config = OptimizationConfig(
        api_key=GEPA_API_KEY,
        model=DEFAULT_MODEL,
        max_iterations=max_iter,
        population_size=population,
        mode=gepa_mode_map.get(mode, "single"),
        enable_reflection=True,
    )

    lineage = []

    def progress_callback(iter_n: int, best_score: float, candidate: str, feedback: str):
        event = {
            "iter": iter_n,
            "best": round(best_score, 4),
            "improved": True,
            "feedback": feedback,
        }
        print(json.dumps(event), flush=True)
        lineage.append({
            "generation": iter_n,
            "score": best_score,
            "feedback": feedback,
        })

    result = optimize_anything(
        artifact=artifact,
        objective=objective,
        eval_fn=eval_fn,
        config=config,
        progress_callback=progress_callback,
    )

    winner = result.best_artifact
    winner_score = eval_fn(winner)

    print(json.dumps({
        "status": "done",
        "iterations": result.iterations,
        "best": round(winner_score, 4),
        "winner_id": session_id,
    }), flush=True)

    seed_score = eval_fn(artifact)

    return {
        "session_id": session_id,
        "winner_content": winner,
        "winner_score": winner_score,
        "seed_score": seed_score,
        "delta": round(winner_score - seed_score, 4),
        "iterations": result.iterations,
        "lineage": lineage,
        "model": DEFAULT_MODEL,
        "mode": mode,
        "objective": objective,
        "path": "remote",
    }


if __name__ == "__main__":
    import argparse

    p = argparse.ArgumentParser(description="GEPA remote optimization")
    p.add_argument("artifact_ref")
    p.add_argument("--objective", default="")
    p.add_argument("--max-iter", type=int, default=50)
    p.add_argument("--population", type=int, default=8)
    p.add_argument("--mode", default="single_task")
    p.add_argument("--eval-mode", default="llm_judge")
    p.add_argument("--session-id", default=None)
    p.add_argument("--out-dir", default=None)
    args = p.parse_args()

    sys.path.insert(0, str(Path(__file__).parent))
    from artifact_io import resolve_artifact, detect_artifact_type, default_objective

    content, label = resolve_artifact(args.artifact_ref)
    atype = detect_artifact_type(content, label)
    objective = args.objective or default_objective(atype)

    result = run_remote(
        artifact=content,
        objective=objective,
        max_iter=args.max_iter,
        population=args.population,
        mode=args.mode,
        eval_mode=args.eval_mode,
        session_id=args.session_id,
    )

    if args.out_dir:
        out = Path(args.out_dir)
        out.mkdir(parents=True, exist_ok=True)
        (out / "best_artifact.txt").write_text(result["winner_content"])
        (out / "lineage.json").write_text(json.dumps(result["lineage"], indent=2))
        print(f"\nResults written to: {out}", file=sys.stderr)
