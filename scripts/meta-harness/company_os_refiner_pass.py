#!/usr/bin/env python3
"""
Company OS agent-chat refiner artifact pass.

This is the Company OS side of the Continual Harness-inspired loop:
live agent-chat meta-harness results -> normalized JSONL turns -> structured
review-only improvement candidates.

It does not mutate live prompts, skills, or model weights. Deltas are artifacts
for review, re-test, and explicit promotion.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections import Counter
from pathlib import Path
from typing import Any


def _as_bool(value: Any) -> bool:
    return bool(value) if isinstance(value, bool) else False


def _as_int(value: Any) -> int:
    if isinstance(value, bool):
        return 0
    if isinstance(value, (int, float)):
        return max(0, int(value))
    return 0


def _as_float(value: Any) -> float:
    if isinstance(value, bool):
        return 0.0
    if isinstance(value, (int, float)):
        return float(value)
    return 0.0


def _as_list(value: Any) -> list[Any]:
    return value if isinstance(value, list) else []


def read_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def read_ndjson(path: Path) -> list[dict[str, Any]]:
    if not path.is_file():
        return []
    rows: list[dict[str, Any]] = []
    with path.open(encoding="utf-8") as f:
        for line_no, raw in enumerate(f, start=1):
            line = raw.strip()
            if not line:
                continue
            try:
                obj = json.loads(line)
            except json.JSONDecodeError as exc:
                rows.append(
                    {
                        "type": "raw_parse_error",
                        "line_no": line_no,
                        "error": str(exc),
                        "text": line[:500],
                    }
                )
                continue
            if isinstance(obj, dict):
                rows.append(obj)
    return rows


def _done_reply(lines: list[dict[str, Any]]) -> str:
    for line in reversed(lines):
        if line.get("type") == "done":
            reply = line.get("reply")
            if isinstance(reply, str):
                return reply
    for line in reversed(lines):
        if line.get("type") == "harness_observation":
            reply = line.get("reply")
            if isinstance(reply, str):
                return reply
    return ""


def normalize_result(result: dict[str, Any], candidate_dir: Path) -> dict[str, Any]:
    label = str(result.get("label") or result.get("turn_id") or "turn").strip() or "turn"
    ndjson_path = candidate_dir / "results" / f"{label}.ndjson"
    lines = read_ndjson(ndjson_path)
    phase_sequence = [str(x) for x in _as_list(result.get("phase_sequence")) if str(x)]
    if not phase_sequence:
        phase_sequence = [
            str(line.get("phase"))
            for line in lines
            if line.get("type") == "phase" and line.get("phase")
        ]
    raw_errors = [
        str(line.get("message") or line.get("error") or "")
        for line in lines
        if line.get("type") in ("error", "raw_parse_error")
    ]
    response = _done_reply(lines)
    return {
        "turn_id": label,
        "persona": str(result.get("persona") or ""),
        "score": _as_float(result.get("score")),
        "finalized": _as_bool(result.get("finalized")),
        "error": _as_bool(result.get("error")) or bool(raw_errors),
        "tool_calls": _as_int(result.get("tool_calls")),
        "loop_iters": _as_int(result.get("loop_iters")),
        "latency_s": _as_float(result.get("latency_s")),
        "phase_sequence": phase_sequence,
        "streamed_chars": _as_int(result.get("streamed_chars")),
        "final_answer_len": _as_int(result.get("final_answer_len")),
        "response": response,
        "raw_error_messages": [e for e in raw_errors if e],
        "source_ndjson": str(ndjson_path) if ndjson_path.is_file() else None,
    }


def load_turns(candidate_dir: Path) -> list[dict[str, Any]]:
    results_path = candidate_dir / "results.json"
    if not results_path.is_file():
        raise FileNotFoundError(f"missing results.json under {candidate_dir}")
    raw = read_json(results_path)
    if not isinstance(raw, list):
        raise ValueError(f"expected list in {results_path}")
    turns = []
    for item in raw:
        if isinstance(item, dict):
            turns.append(normalize_result(item, candidate_dir))
    return turns


def failure_signatures(window: list[dict[str, Any]]) -> list[str]:
    sigs: list[str] = []
    if not window:
        return sigs

    not_finalized = sum(1 for row in window if not row.get("finalized"))
    errors = sum(1 for row in window if row.get("error"))
    no_tool = sum(1 for row in window if _as_int(row.get("tool_calls")) == 0)
    low_scores = [
        _as_float(row.get("score"))
        for row in window
        if _as_float(row.get("score")) < 0.5
    ]
    high_loop = [row for row in window if _as_int(row.get("loop_iters")) >= 3]

    if not_finalized:
        sigs.append(f"not_finalized:rows={not_finalized}")
    if errors:
        sigs.append(f"tool_fault:error_rows={errors}")
    if no_tool:
        sigs.append(f"tool_fault:no_tool_rows={no_tool}")
    if low_scores:
        sigs.append(f"low_quality:rows={len(low_scores)}:mean={sum(low_scores) / len(low_scores):.3f}")
    if high_loop:
        sigs.append(f"loop:loop_iters_ge_3_rows={len(high_loop)}")

    phase_counts: Counter[str] = Counter()
    for row in window:
        phases = [str(p) for p in _as_list(row.get("phase_sequence")) if str(p)]
        if phases:
            phase_counts[">".join(phases[-4:])] += 1
    for phase, count in phase_counts.items():
        if count >= 2:
            sigs.append(f"stall:repeated_phase_tail={phase}:count={count}")

    error_counts: Counter[str] = Counter()
    for row in window:
        for message in _as_list(row.get("raw_error_messages")):
            msg = str(message).strip()[:160]
            if msg:
                error_counts[msg] += 1
    for msg, count in error_counts.items():
        if count >= 1:
            sigs.append(f"error_message:{msg}:count={count}")

    out: list[str] = []
    seen: set[str] = set()
    for sig in sigs:
        if sig not in seen:
            out.append(sig)
            seen.add(sig)
    return out


def build_delta(
    *,
    candidate_dir: Path,
    turns_jsonl: Path,
    tick: int,
    w: int,
    f: int,
    signatures: list[str],
    window: list[dict[str, Any]],
) -> dict[str, Any]:
    weak_turns = [
        {
            "turn_id": row.get("turn_id"),
            "persona": row.get("persona"),
            "score": row.get("score"),
            "finalized": row.get("finalized"),
            "error": row.get("error"),
            "tool_calls": row.get("tool_calls"),
        }
        for row in window
        if row.get("error") or not row.get("finalized") or _as_float(row.get("score")) < 0.5
    ]
    return {
        "schema": "hsm.company_os_harness_delta.v1",
        "paper": "https://arxiv.org/pdf/2605.09998",
        "scope": "company_os_agent_chat",
        "apply_policy": "review_only",
        "candidate_dir": str(candidate_dir.resolve()),
        "source_file": str(turns_jsonl.resolve()),
        "refiner_tick_turn": tick,
        "warmup_w": w,
        "period_f": f,
        "failure_signatures": signatures,
        "weak_turns": weak_turns,
        "prompt_policy_patch": {
            "op": "suggest",
            "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
            "summary": "Review weak turns and adjust operator/worker prompt policy only after re-test.",
            "text": None,
        },
        "skill_dispatch_patch": {
            "op": "suggest",
            "target": "web/company-console/app/lib/agent-chat-detectors.ts",
            "summary": "If tool/no-tool signatures repeat, refine skill dispatch detection or force-worker criteria.",
            "text": None,
        },
        "runtime_guard_patch": {
            "op": "suggest",
            "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
            "summary": "If pending/finalize failures repeat, tune observation waits, completion evidence, or loop guards.",
            "text": None,
        },
        "memory_policy_patch": {
            "op": "suggest",
            "target": "GET /api/company/tasks/:task_id/llm-context",
            "summary": "If recall/synthesis turns are weak, inspect llm-context sections and memory retrieval before changing prompts.",
            "text": None,
        },
        "sub_agent_patch": {
            "op": "suggest",
            "target": "postgres:company_agents",
            "summary": "If spawn depth or persona routing is wrong, review company_agents rows and task spawn policy before live edits.",
            "text": None,
        },
        "notes": "Company OS Continual Harness slice: artifact only. Re-run meta-harness before promoting any runtime change.",
    }


def write_outputs(turns: list[dict[str, Any]], out_dir: Path, candidate_dir: Path, w: int, f: int) -> list[Path]:
    out_dir.mkdir(parents=True, exist_ok=True)
    turns_jsonl = out_dir / "company_os_turns.jsonl"
    with turns_jsonl.open("w", encoding="utf-8") as fh:
        for row in turns:
            fh.write(json.dumps(row, ensure_ascii=False) + "\n")

    written: list[Path] = [turns_jsonl]
    ring: list[dict[str, Any]] = []
    for idx, row in enumerate(turns, start=1):
        ring.append(row)
        if idx <= w:
            continue
        if (idx - w) % f != 0:
            continue
        window = ring[-f:] if len(ring) >= f else ring[:]
        signatures = failure_signatures(window)
        delta = build_delta(
            candidate_dir=candidate_dir,
            turns_jsonl=turns_jsonl,
            tick=idx,
            w=w,
            f=f,
            signatures=signatures,
            window=window,
        )
        out_path = out_dir / f"company_os_harness_delta_{idx}.json"
        out_path.write_text(json.dumps(delta, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        written.append(out_path)
    return written


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate_dir", type=Path, help="Meta-harness candidate dir containing results.json")
    parser.add_argument("--out-dir", type=Path, default=None, help="Output dir (default: candidate/refiner)")
    parser.add_argument("--W", type=int, default=0, help="Warm-up turns")
    parser.add_argument("--F", type=int, default=1, help="Refiner period in turns")
    args = parser.parse_args()

    candidate_dir = args.candidate_dir.resolve()
    try:
        turns = load_turns(candidate_dir)
        out_dir = args.out_dir.resolve() if args.out_dir else candidate_dir / "refiner"
        written = write_outputs(turns, out_dir, candidate_dir, max(0, args.W), max(1, args.F))
    except Exception as exc:
        print(f"company_os_refiner_pass: {exc}", file=sys.stderr)
        return 1

    for path in written:
        print(path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
