"""improvement_memory.py: what the harness proposer has tried, and what happened.

A Self-Improvement Memory (SIM, arXiv:2611.18856) attached to the optimizer, not to the
agent. It keeps the reason for each harness change, so that after a change of model the
proposer can tell which changes were made for the old one.

One append-only JSONL file, two kinds of line:

- `attempt`, written when a change is applied and before it is evaluated: its root cause,
  the change, why, the predicted effect on the mean score, and where it was tried (model,
  eval pack, company, generation, git commit).
- `outcome`, written after the evaluation: the mean score before and after, on the tasks
  the loop optimizes on. Regressions are kept: they are half of what the memory is for.

Only those scores go in. The proposer reads this file, and a proposer that sees held-out
or release scores can fit them; they stay in the governed research record
(runtime_policy_research.py), where a person reviews them.
"""

from __future__ import annotations

import json
import math
import sys
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Optional


@dataclass(frozen=True)
class Entry:
    """One change: its attempt line, and its outcome line once measured."""

    attempt: dict[str, Any]
    outcome: Optional[dict[str, Any]]

    @property
    def observed_delta(self) -> Optional[float]:
        if self.outcome is None:
            return None
        return round(self.outcome["score_after"] - self.outcome["score_before"], 3)


def _now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def _score(name: str, value: Any) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ValueError(f"{name} must be a finite number")
    return float(value)


def _append(path: Path, line: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("a", encoding="utf-8") as handle:
        handle.write(json.dumps(line, sort_keys=True, ensure_ascii=False) + "\n")


def load(path: Path) -> list[Entry]:
    """Every attempt in the order made, each with its outcome when one was recorded."""
    if not path.exists():
        return []
    attempts: dict[str, dict[str, Any]] = {}
    outcomes: dict[str, dict[str, Any]] = {}
    for number, raw in enumerate(path.read_text(encoding="utf-8").splitlines(), start=1):
        if not raw.strip():
            continue
        try:
            line = json.loads(raw)
        except json.JSONDecodeError:
            # A run killed mid-write leaves a torn last line; the lines before it still hold.
            print(f"[memory] {path}:{number}: unreadable line skipped", file=sys.stderr)
            continue
        target = attempts if line.get("kind") == "attempt" else outcomes if line.get("kind") == "outcome" else None
        if target is None or not isinstance(line.get("attempt_id"), str):
            print(f"[memory] {path}:{number}: unknown line skipped", file=sys.stderr)
            continue
        target.setdefault(line["attempt_id"], line)
    return [Entry(attempt, outcomes.get(attempt_id)) for attempt_id, attempt in attempts.items()]


def record_attempt(
    path: Path,
    *,
    attempt_id: str,
    root_cause: str,
    change: str,
    rationale: str,
    predicted_delta: Optional[float],
    provenance: dict[str, Any],
) -> None:
    """Record a change before it is evaluated, so its prediction cannot be fitted to the result."""
    if not attempt_id.strip():
        raise ValueError("attempt_id must not be blank")
    if any(entry.attempt["attempt_id"] == attempt_id for entry in load(path)):
        raise ValueError(f"attempt {attempt_id} is already recorded")
    _append(path, {
        "kind": "attempt",
        "attempt_id": attempt_id,
        "root_cause": root_cause.strip() or "UNKNOWN",
        "change": change,
        "rationale": rationale,
        "predicted_delta": None if predicted_delta is None else _score("predicted_delta", predicted_delta),
        "provenance": provenance,
        "recorded_at": _now(),
    })


def record_outcome(path: Path, *, attempt_id: str, score_before: float, score_after: float) -> None:
    """Record what an attempt did to the mean score, whichever way it went."""
    entry = next((entry for entry in load(path) if entry.attempt["attempt_id"] == attempt_id), None)
    if entry is None:
        raise ValueError(f"attempt {attempt_id} has no prediction recorded: record the attempt first")
    if entry.outcome is not None:
        raise ValueError(f"attempt {attempt_id} already has an outcome")
    _append(path, {
        "kind": "outcome",
        "attempt_id": attempt_id,
        "score_before": _score("score_before", score_before),
        "score_after": _score("score_after", score_after),
        "recorded_at": _now(),
    })


def _signed(value: Optional[float]) -> str:
    return "none given" if value is None else f"{value:+.3f}"


def render(entries: list[Entry], *, model: Optional[str]) -> str:
    """The whole memory as prompt text, grouped by root cause, nothing dropped."""
    if not entries:
        return ""
    by_cause: dict[str, list[Entry]] = {}
    for entry in entries:
        by_cause.setdefault(entry.attempt["root_cause"], []).append(entry)

    lines = [
        f"## Improvement memory ({len(entries)} changes tried so far, regressions included)",
        "",
        "Each change below was applied to the harness and measured on the tasks this loop optimizes on.",
        "A change measured on another model may not hold on this one: keep it only if its reason still applies.",
    ]
    for cause, group in by_cause.items():
        lines += ["", f"### Root cause: {cause}"]
        for entry in group:
            attempt, where = entry.attempt, entry.attempt.get("provenance", {})
            tried_on = where.get("model")
            if not tried_on:
                scope = "model unknown"
            elif model and tried_on != model:
                scope = f"measured on another model: {tried_on}"
            else:
                scope = f"model {tried_on}"
            if entry.outcome is None:
                result = "not measured"
            else:
                result = (
                    f"observed {_signed(entry.observed_delta)} "
                    f"({entry.outcome['score_before']:.3f} -> {entry.outcome['score_after']:.3f})"
                )
            lines.append(
                f"- [{scope}; pack {where.get('pack') or 'unknown'}; generation {where.get('generation', '?')}] "
                f"{attempt['change']} Why: {attempt['rationale']} "
                f"Predicted {_signed(attempt.get('predicted_delta'))}, {result}."
            )
    return "\n".join(lines)
