#!/usr/bin/env python3
"""Deterministic final-answer verifier for final-answer-only APEX tasks.

The Mercor task package normally routes this task through an external LLM judge.
That makes a benchmark result indistinguishable from an infrastructure failure
when the judge proxy is unavailable (Harbor then writes ``verifier_results: []``).
This module is copied into a writable task fixture and performs the same
final-answer check locally, with no network or model credentials.

The normalizer is intentionally shared by both benchmark arms.  The agent may
answer in euros (the exact calculation) or in the requested millions format;
the recorded answer is always the canonical ``EUR X.X`` string.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from dataclasses import dataclass
from decimal import Decimal, InvalidOperation, ROUND_HALF_UP
from pathlib import Path
from typing import Any


SCHEMA = "hsm.apex.deterministic_verifier.v1"
EUR_PATTERN = re.compile(
    r"(?<![A-Za-z])EUR\s*([-+]?(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?)",
    re.IGNORECASE,
)
EXPECTED_PATTERN = re.compile(
    r"(?<![A-Za-z])EUR\s*([-+]?(?:\d{1,3}(?:,\d{3})+|\d+)(?:\.\d+)?)",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Answer:
    raw_text: str
    raw_value: Decimal
    normalized: str
    source: str


def _text(value: Any) -> str:
    if value is None:
        return ""
    if isinstance(value, str):
        return value
    if isinstance(value, list):
        return " ".join(_text(item.get("text", "") if isinstance(item, dict) else item) for item in value)
    return str(value)


def _last_agent_message(document: Any) -> str | None:
    if not isinstance(document, dict):
        return None
    steps = document.get("steps")
    if isinstance(steps, list):
        for step in reversed(steps):
            if isinstance(step, dict) and step.get("source") == "agent":
                message = _text(step.get("message")).strip()
                if message and not message.startswith("Executed "):
                    return message
    events = document.get("events")
    if isinstance(events, list):
        for event in reversed(events):
            if not isinstance(event, dict) or event.get("type") != "item.completed":
                continue
            item = event.get("item")
            if isinstance(item, dict) and item.get("type") in {"agent_message", "assistant_message"}:
                message = _text(item.get("text", item.get("content"))).strip()
                if message:
                    return message
    return None


def extract_final_text(path: Path) -> tuple[str | None, str]:
    """Return the final agent text and how it was obtained.

    Some older host artifacts were redacted after collection and are no longer
    valid JSON.  The verifier therefore uses the structured trajectory first,
    then a bounded raw-text fallback that selects the last numeric EUR answer.
    """

    raw = path.read_text(encoding="utf-8", errors="replace")
    try:
        document = json.loads(raw)
    except json.JSONDecodeError:
        document = None
    if document is not None:
        message = _last_agent_message(document)
        if message:
            return message, "structured_trajectory"

    matches = list(EUR_PATTERN.finditer(raw))
    if matches:
        match = matches[-1]
        return match.group(0).strip(), "raw_trajectory_fallback"
    return None, "none"


def _decimal(value: str) -> Decimal:
    return Decimal(value.replace(",", "").strip())


def normalize_eur(text: str, *, scale_threshold: Decimal = Decimal("100000")) -> Answer | None:
    """Normalize a final response to exactly ``EUR X.X``.

    The workbook calculation is in euros (``392967484.8``), while the task
    requests millions (``393.0``).  Values at or above the threshold are
    interpreted as euros and scaled to millions; smaller values are already in
    millions.  Decimal arithmetic avoids binary rounding surprises.
    """

    matches = list(EUR_PATTERN.finditer(text))
    if not matches:
        return None
    match = matches[-1]
    try:
        raw_value = _decimal(match.group(1))
    except InvalidOperation:
        return None
    value = raw_value / Decimal("1000000") if abs(raw_value) >= scale_threshold else raw_value
    rounded = value.quantize(Decimal("0.1"), rounding=ROUND_HALF_UP)
    return Answer(
        raw_text=match.group(0).strip(),
        raw_value=raw_value,
        normalized=f"EUR {rounded:.1f}",
        source="final_text",
    )


def expected_answer_from_task(task_root: Path) -> str:
    """Read the canonical answer from the task's shipped golden reference."""

    candidates = [
        task_root / "tests" / "golden_reference.txt",
        task_root / "solution" / "answer.txt",
    ]
    for path in candidates:
        if not path.exists():
            continue
        matches = EXPECTED_PATTERN.findall(path.read_text(encoding="utf-8", errors="replace"))
        if matches:
            value = _decimal(matches[-1])
            return f"EUR {value.quantize(Decimal('0.1'), rounding=ROUND_HALF_UP):.1f}"
    raise ValueError("task has no numeric EUR golden answer")


def grade_trajectory(
    trajectory_path: Path,
    *,
    task_id: str,
    expected: str,
) -> dict[str, Any]:
    final_text, extraction = extract_final_text(trajectory_path)
    normalized = normalize_eur(final_text) if final_text else None
    passed = normalized is not None and normalized.normalized == expected
    if final_text is None:
        rationale = "No numeric EUR final answer was found in the agent trajectory."
    elif normalized is None:
        rationale = "The final response did not contain a parseable EUR amount."
    elif passed:
        rationale = f"Normalized {normalized.raw_text!r} to the expected {expected}."
    else:
        rationale = f"Normalized {normalized.raw_text!r} to {normalized.normalized}; expected {expected}."
    verifier_id = "deterministic_final_answer"
    return {
        "schema": SCHEMA,
        "task_id": task_id,
        "verifier_id": verifier_id,
        "verifier_version": 1,
        "score": 1.0 if passed else 0.0,
        "is_criteria_true": passed,
        "expected_answer": expected,
        "raw_final_text": final_text,
        "normalized_answer": normalized.normalized if normalized else None,
        "raw_value": str(normalized.raw_value) if normalized else None,
        "extraction": extraction,
        "rationale": rationale,
    }


def write_result(
    *,
    trajectory_path: Path,
    output_dir: Path,
    task_id: str,
    expected: str,
) -> dict[str, Any]:
    result = grade_trajectory(trajectory_path, task_id=task_id, expected=expected)
    output_dir.mkdir(parents=True, exist_ok=True)
    score = float(result["score"])
    reward = {"reward": score, result["verifier_id"]: score}
    details = {
        "grading_run_id": f"deterministic_{task_id}",
        "grading_run_status": "success",
        "verifier_results": [result],
        "scoring_results": {
            "final_score": score,
            "scoring_method_result_values": {"deterministic": True},
        },
        "normalization": {
            "schema": SCHEMA,
            "expected_answer": expected,
            "raw_final_text": result["raw_final_text"],
            "normalized_answer": result["normalized_answer"],
        },
    }
    (output_dir / "reward.json").write_text(json.dumps(reward) + "\n", encoding="utf-8")
    (output_dir / "reward.txt").write_text(f"{score}\n", encoding="utf-8")
    (output_dir / "grade_details.json").write_text(json.dumps(details, indent=2) + "\n", encoding="utf-8")
    return details


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--trajectory", type=Path, default=Path("/logs/agent/trajectory.json"))
    parser.add_argument("--output-dir", type=Path, default=Path("/logs/verifier"))
    parser.add_argument("--task-root", type=Path, default=Path("/tests").parent)
    parser.add_argument("--task-id", default="task_unknown")
    parser.add_argument("--expected", default=None)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if not args.trajectory.exists():
        print(f"deterministic verifier: missing trajectory {args.trajectory}", file=sys.stderr)
        return 2
    expected = args.expected or expected_answer_from_task(args.task_root)
    details = write_result(
        trajectory_path=args.trajectory,
        output_dir=args.output_dir,
        task_id=args.task_id,
        expected=expected,
    )
    print(json.dumps(details["verifier_results"][0], sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
