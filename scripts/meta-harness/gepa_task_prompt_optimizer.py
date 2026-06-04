#!/usr/bin/env python3
"""
GEPA-style task prompt optimizer for meta-harness eval turns.

Uses failure taxonomy + NDJSON trajectories from a prior candidate run (e.g.
iter00_180220) to evolve operator-facing task prompts toward the harness
score rubric (finalize_response, tool use, concise output).

Outputs config/gepa-meta-harness-overrides.json for meta_harness.py to load.

Usage:
    python gepa_task_prompt_optimizer.py \\
        --candidate-dir ~/.hsm/meta-harness/candidates/iter00_180220 \\
        --labels eng_validate_delivery,qa_validate,eng_perf \\
        --output config/gepa-meta-harness-overrides.json

    # Deterministic template evolution (no Ollama):
    python gepa_task_prompt_optimizer.py --candidate-dir ... --no-llm

    # Optional Ollama reflect/mutate (set HSM_OPTIMIZE_MODEL to an installed local model):
    python gepa_task_prompt_optimizer.py --candidate-dir ... --max-iter 5
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parents[1]
sys.path.insert(0, str(SCRIPT_DIR))

from company_os_refiner_pass import load_turns, read_ndjson  # noqa: E402
from failure_taxonomy import FailureClassification, classify_failure  # noqa: E402
from meta_harness import EVAL_TASKS, META_HARNESS_LABEL_SKILL  # noqa: E402
from proposer import extract_trajectory_summary  # noqa: E402

DEFAULT_LABELS = ("eng_validate_delivery", "qa_validate", "eng_perf")
DEFAULT_GEPA_OVERRIDES_PATH = REPO_ROOT / "config/gepa-meta-harness-overrides.json"


def load_gepa_overrides(path: Optional[Path] = None) -> dict[str, str]:
    """Load label→prompt map from config/gepa-meta-harness-overrides.json."""
    p = (path or DEFAULT_GEPA_OVERRIDES_PATH).expanduser().resolve()
    if not p.is_file():
        return {}
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except (json.JSONDecodeError, OSError):
        return {}
    overrides = data.get("overrides")
    if not isinstance(overrides, dict):
        return {}
    return {str(k): str(v).strip() for k, v in overrides.items() if str(v).strip()}

# Task-specific tool hints aligned with evaluate_turn scoring + skill dispatch.
LABEL_TOOL_HINTS: dict[str, list[str]] = {
    "eng_validate_delivery": [
        "company_list_tasks",
        "company_memory_search",
        "company_tool_call",
        "validate-delivery",
        "finalize_response",
    ],
    "qa_validate": [
        "company_list_tasks",
        "company_tool_call",
        "validate-delivery",
        "finalize_response",
    ],
    "eng_perf": [
        "company_tool_call",
        "perf-analyzer",
        "company_memory_search",
        "finalize_response",
    ],
}

# Deterministic seed variants (GEPA generation-0 population).
TEMPLATE_VARIANTS: dict[str, list[str]] = {
    "eng_validate_delivery": [
        (
            "Call company_list_tasks with state=all once, then company_memory_search "
            "for 'ship readiness' or 'validate delivery' once. Summarize ship-ready "
            "verdict in at most 6 bullets and call finalize_response with that summary."
        ),
        (
            "Use company_tool_call with tool_key validate-delivery if available; "
            "otherwise company_list_tasks then company_memory_search once. "
            "At most 3 tool calls total, then call finalize_response with ready/not-ready."
        ),
    ],
    "qa_validate": [
        (
            "You MUST call company_list_tasks with state=all first, then "
            "company_tool_call tool_key validate-delivery. Give a one-line pass/fail "
            "verdict and call finalize_response. Do not answer without tools."
        ),
        (
            "Call company_list_tasks immediately, then company_memory_search for "
            "'validate delivery'. Reply pass or fail in one sentence and call "
            "finalize_response. At most 2 tool calls before finalize."
        ),
    ],
    "eng_perf": [
        (
            "Call company_tool_call with tool_key perf-analyzer once; if unavailable "
            "use company_memory_search for 'performance bottleneck' once. Report the "
            "top bottleneck in at most 4 bullets and call finalize_response."
        ),
        (
            "Use company_memory_search for 'perf bottleneck' once, summarize the top "
            "issue in at most 4 bullets. At most 2 tool calls, then call finalize_response."
        ),
    ],
}


@dataclass
class PromptCandidate:
    content: str
    score: float = 0.0
    feedback: str = ""
    generation: int = 0
    candidate_id: str = field(default_factory=lambda: f"prompt_{uuid.uuid4().hex[:8]}")
    parents: list[str] = field(default_factory=list)


def _eval_tasks_by_label() -> dict[str, dict[str, Any]]:
    return {str(t["label"]): dict(t) for t in EVAL_TASKS}


def _turn_for_label(candidate_dir: Path, label: str) -> tuple[dict[str, Any], list[dict]]:
    results_path = candidate_dir / "results.json"
    raw = json.loads(results_path.read_text(encoding="utf-8"))
    row = next((r for r in raw if str(r.get("label")) == label), None)
    if row is None:
        raise KeyError(f"label {label!r} not found in {results_path}")
    ndjson_path = candidate_dir / "results" / f"{label}.ndjson"
    lines = read_ndjson(ndjson_path)
    return row, lines


def _classify_turn(row: dict[str, Any], lines: list[dict]) -> FailureClassification:
    metrics = {
        "score": float(row.get("score") or 0),
        "tool_calls": int(row.get("tool_calls") or 0),
        "finalized": bool(row.get("finalized")),
        "error": bool(row.get("error")),
        "latency_s": float(row.get("latency_s") or 0),
    }
    return classify_failure(
        metrics=metrics,
        kpi_score=metrics["score"],
        scorer="harness",
        kpis={},
        ndjson_lines=lines,
        threshold=0.6,
    )


def prompt_fitness(
    prompt: str,
    *,
    label: str,
    classification: FailureClassification,
    baseline_score: float,
) -> tuple[float, str]:
    """
    Proxy fitness aligned with evaluate_turn.py composite score.
    Does not re-run the harness; guides GEPA selection toward rubric winners.
    """
    p = prompt.lower()
    score = 0.0
    notes: list[str] = []

    if "finalize_response" in p:
        score += 0.5
        notes.append("mentions finalize_response")
    else:
        notes.append("missing finalize_response — primary harness gate")

    hints = LABEL_TOOL_HINTS.get(label, [])
    matched = [h for h in hints if h.lower() in p]
    if matched:
        score += min(0.25, 0.05 * len(matched))
        notes.append(f"tool hints: {', '.join(matched)}")

    if any(x in p for x in ("at most", "max ", "once", "immediately", "must call")):
        score += 0.1
        notes.append("loop guard / urgency")

    if label.startswith(("eng_validate", "qa_validate")) and any(
        w in p for w in ("pass", "fail", "verdict", "ready", "ship")
    ):
        score += 0.1
        notes.append("verdict language")

    ft = classification.failure_type.value
    if ft == "TOOL_INACTION" and "must call" in p:
        score += 0.05
    if ft in ("TIMEOUT_INFRA", "PARTIAL_SUCCESS") and classification.evidence.get(
        "tool_calls", 0
    ):
        if "at most" in p or "once" in p:
            score += 0.05

    # Penalize skill-slug-as-tool confusion (403 in smol_code path).
    for slug in ("repo-intel", "orchestrate-review", "perf-analyzer skill"):
        if slug in p and "tool_key" not in p:
            score -= 0.15
            notes.append(f"avoid bare skill slug {slug!r} without tool_key")

    if len(prompt) > 420:
        score -= 0.05
        notes.append("prompt long — prefer concise for 4B")

    # Small lift if we beat the baseline run score (target improvement).
    if score > baseline_score + 0.3:
        score += 0.05

    score = max(0.0, min(1.0, round(score, 3)))
    feedback = "; ".join(notes) if notes else "no signals"
    return score, feedback


def _seed_population(
    label: str,
    original_prompt: str,
    classification: FailureClassification,
) -> list[PromptCandidate]:
    seeds = [original_prompt]
    seeds.extend(TEMPLATE_VARIANTS.get(label, []))
    out: list[PromptCandidate] = []
    seen: set[str] = set()
    for text in seeds:
        text = text.strip()
        if not text or text in seen:
            continue
        seen.add(text)
        out.append(PromptCandidate(content=text, generation=0))
    return out


def _mutate_template(prompt: str, classification: FailureClassification) -> str:
    """Deterministic mutation from failure type."""
    ft = classification.failure_type.value
    suffix = ""
    if "finalize_response" not in prompt.lower():
        suffix = " Call finalize_response when done."
    if ft == "TOOL_INACTION":
        prefix = "You MUST call at least one company tool before answering. "
        return prefix + prompt + suffix
    if ft in ("TIMEOUT_INFRA", "PARTIAL_SUCCESS", "REASONING_FAILURE"):
        guard = " Use at most 3 tool calls total. "
        if guard.strip().lower() not in prompt.lower():
            return guard + prompt + suffix
    return prompt + suffix


def _ollama_chat(messages: list[dict], model: str) -> str:
    import urllib.error
    import urllib.request

    base = os.environ.get(
        "OLLAMA_HOST", os.environ.get("HSM_OLLAMA_EMBED_URL", "http://127.0.0.1:11434")
    ).rstrip("/")
    payload = json.dumps({"model": model, "messages": messages, "stream": False}).encode()
    req = urllib.request.Request(
        f"{base}/api/chat",
        data=payload,
        headers={"Content-Type": "application/json"},
    )
    timeout = int(os.environ.get("HSM_OPTIMIZE_TIMEOUT_S", "120"))
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            data = json.loads(resp.read())
    except (urllib.error.URLError, TimeoutError) as exc:
        raise RuntimeError(f"Ollama unavailable at {base}: {exc}") from exc
    return str(data.get("message", {}).get("content", "")).strip()


def _ollama_mutate(
    prompt: str,
    *,
    label: str,
    trajectory: str,
    classification: FailureClassification,
    feedback: str,
    model: str,
) -> str:
    skill = META_HARNESS_LABEL_SKILL.get(label, "")
    system = (
        "You rewrite meta-harness task prompts for a local 4B agent.\n"
        "Goals: explicit tool calls, call finalize_response, concise output, "
        "no skill slug as a direct tool name.\n"
        "Return ONLY the improved task prompt text, no markdown fences."
    )
    user = (
        f"Label: {label}\n"
        f"Skill dispatch hint: {skill}\n"
        f"Failure type: {classification.failure_type.value}\n"
        f"Suggestion: {classification.suggestion}\n"
        f"Fitness feedback: {feedback}\n\n"
        f"Prior run trajectory:\n{trajectory}\n\n"
        f"Current prompt:\n{prompt}\n\n"
        "Rewrite the task prompt to fix the failure. One paragraph max."
    )
    out = _ollama_chat(
        [{"role": "system", "content": system}, {"role": "user", "content": user}],
        model,
    )
    return out or prompt


def evolve_prompt(
    *,
    label: str,
    original_prompt: str,
    classification: FailureClassification,
    trajectory: str,
    baseline_score: float,
    max_iter: int,
    population: int,
    use_llm: bool,
    model: str,
) -> PromptCandidate:
    candidates = _seed_population(label, original_prompt, classification)
    for c in candidates:
        c.score, c.feedback = prompt_fitness(
            c.content, label=label, classification=classification, baseline_score=baseline_score
        )

    best = max(candidates, key=lambda c: c.score)
    patience = 2
    stale = 0

    for gen in range(1, max_iter + 1):
        parents = sorted(candidates, key=lambda c: c.score, reverse=True)[: max(1, population // 2)]
        offspring: list[PromptCandidate] = []
        for parent in parents:
            mutated = _mutate_template(parent.content, classification)
            if use_llm:
                try:
                    mutated = _ollama_mutate(
                        mutated,
                        label=label,
                        trajectory=trajectory,
                        classification=classification,
                        feedback=parent.feedback,
                        model=model,
                    )
                except RuntimeError as exc:
                    print(f"  [{label}] Ollama mutate skipped: {exc}", file=sys.stderr)
            child = PromptCandidate(
                content=mutated.strip(),
                generation=gen,
                parents=[parent.candidate_id],
            )
            child.score, child.feedback = prompt_fitness(
                child.content,
                label=label,
                classification=classification,
                baseline_score=baseline_score,
            )
            offspring.append(child)

        candidates = sorted(candidates + offspring, key=lambda c: c.score, reverse=True)[
            : population * 2
        ]
        new_best = candidates[0]
        if new_best.score > best.score + 1e-6:
            best = new_best
            stale = 0
            print(
                json.dumps(
                    {
                        "label": label,
                        "iter": gen,
                        "best": best.score,
                        "improved": True,
                        "feedback": best.feedback,
                    }
                )
            )
        else:
            stale += 1
            if stale >= patience:
                break

    return best


def build_run_summary(
    *,
    candidate_dir: Path,
    labels: list[str],
    winners: dict[str, PromptCandidate],
    classifications: dict[str, FailureClassification],
) -> dict[str, Any]:
    return {
        "schema": "hsm.gepa_meta_harness_task_overrides.v1",
        "source_candidate": str(candidate_dir.resolve()),
        "labels": labels,
        "objective": (
            "Maximize meta-harness score on openai/gpt-oss-120b:free: explicit finalize_response, "
            "tool use, concise output, avoid tool loops/timeouts."
        ),
        "overrides": {lab: winners[lab].content for lab in labels},
        "lineage": {
            lab: {
                "winner_id": winners[lab].candidate_id,
                "fitness": winners[lab].score,
                "feedback": winners[lab].feedback,
                "failure_type": classifications[lab].failure_type.value,
                "baseline_failure": classifications[lab].suggestion,
            }
            for lab in labels
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="GEPA task prompt optimizer for meta-harness")
    parser.add_argument(
        "--candidate-dir",
        type=Path,
        required=True,
        help="Prior meta-harness candidate dir (e.g. iter00_180220)",
    )
    parser.add_argument(
        "--labels",
        default=",".join(DEFAULT_LABELS),
        help="Comma-separated task labels to optimize",
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=REPO_ROOT / "config/gepa-meta-harness-overrides.json",
        help="Output JSON path (overrides + lineage)",
    )
    parser.add_argument("--max-iter", type=int, default=5)
    parser.add_argument("--population", type=int, default=5)
    parser.add_argument("--no-llm", action="store_true", help="Template-only evolution")
    parser.add_argument(
        "--model",
        default=os.environ.get("HSM_OPTIMIZE_MODEL", os.environ.get("OLLAMA_MODEL", "openai/gpt-oss-120b:free")),
    )
    args = parser.parse_args()

    candidate_dir = args.candidate_dir.expanduser().resolve()
    if not (candidate_dir / "results.json").is_file():
        print(f"error: missing results.json under {candidate_dir}", file=sys.stderr)
        return 2

    labels = [x.strip() for x in args.labels.split(",") if x.strip()]
    tasks_by_label = _eval_tasks_by_label()
    use_llm = not args.no_llm

    winners: dict[str, PromptCandidate] = {}
    classifications: dict[str, FailureClassification] = {}

    print(f"GEPA task prompts — source {candidate_dir.name}, labels={labels}")
    for label in labels:
        if label not in tasks_by_label:
            print(f"error: unknown label {label!r}", file=sys.stderr)
            return 2
        row, lines = _turn_for_label(candidate_dir, label)
        classification = _classify_turn(row, lines)
        classifications[label] = classification
        trajectory = extract_trajectory_summary(lines)
        baseline = float(row.get("score") or 0)
        original = str(tasks_by_label[label].get("prompt") or "")

        print(
            f"  [{label}] baseline score={baseline:.2f} "
            f"failure={classification.failure_type.value} tools={row.get('tool_calls')}"
        )
        winner = evolve_prompt(
            label=label,
            original_prompt=original,
            classification=classification,
            trajectory=trajectory,
            baseline_score=baseline,
            max_iter=args.max_iter,
            population=args.population,
            use_llm=use_llm,
            model=args.model,
        )
        winners[label] = winner
        print(f"  [{label}] winner fitness={winner.score:.3f}")

    summary = build_run_summary(
        candidate_dir=candidate_dir,
        labels=labels,
        winners=winners,
        classifications=classifications,
    )

    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    print(f"Wrote {args.output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
