#!/usr/bin/env python3
"""
Continual Harness–style offline refiner gate on hsm-eval / meta-harness turns_hsm.jsonl.

This is not a full implementation of https://arxiv.org/pdf/2605.09998. It implements
the W/F trace gate shape plus deterministic failure signatures, then writes a placeholder
HarnessDelta for review. It does not run an LLM Refiner, apply online harness edits,
or train model weights.

Reads JSONL lines matching TurnMetrics (see src/eval/metrics.rs). Every F lines after a
W-line warm-up, writes harness_delta_<n>.json with failure signatures + stub HarnessDelta.

Spec: docs/EVAL_AND_META_HARNESS.md (arXiv:2605.09998).
No LLM calls — deterministic predicates only; merge patches manually or wire a Refiner model.

Tests: python3 scripts/test_refiner_jsonl_pass.py
Live LLM + hsm-eval + refiner: bash scripts/refiner-hsm-eval-smoke.sh
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from collections import Counter
from pathlib import Path
from typing import Any

TOOL_RE = re.compile(r'"tool"\s*:\s*"([^"\\]+)"')


def extract_tool_name(response: str) -> str | None:
    """Best-effort match to eval parse_tool_json (tool + parameters)."""
    if not response or not response.strip():
        return None
    text = response.strip()
    for candidate in (text,):
        try:
            v = json.loads(candidate)
        except json.JSONDecodeError:
            continue
        if isinstance(v, dict) and isinstance(v.get("tool"), str):
            return v["tool"]
    # Markdown fenced JSON
    if "```" in text:
        start = text.find("```")
        after = text[start + 3 :]
        after = after.removeprefix("json").strip()
        end = after.find("```")
        if end != -1:
            inner = after[:end].strip()
            try:
                v = json.loads(inner)
                if isinstance(v, dict) and isinstance(v.get("tool"), str):
                    return v["tool"]
            except json.JSONDecodeError:
                pass
    # Last {...} block
    open_b = text.rfind("{")
    close_b = text.rfind("}")
    if open_b != -1 and close_b > open_b:
        try:
            v = json.loads(text[open_b : close_b + 1])
            if isinstance(v, dict) and isinstance(v.get("tool"), str):
                return v["tool"]
        except json.JSONDecodeError:
            pass
    m = TOOL_RE.search(text)
    if m:
        return m.group(1)
    return None


def rubric_score(row: dict[str, Any]) -> float | None:
    if "rubric_composite" in row:
        try:
            return float(row["rubric_composite"])
        except (TypeError, ValueError):
            return None
    return None


def failure_signatures(window: list[dict[str, Any]], f: int) -> list[str]:
    sigs: list[str] = []
    if not window:
        return sigs

    # Loop: same tool name or same error substring >= 3
    tool_counts: Counter[str] = Counter()
    err_counts: Counter[str] = Counter()
    for row in window:
        resp = str(row.get("response") or "")
        t = extract_tool_name(resp)
        tool_counts[t or "__no_tool__"] += 1
        err = row.get("error")
        if err:
            err_counts[str(err)[:200]] += 1
    for name, c in tool_counts.items():
        if c >= 3 and name != "__no_tool__":
            sigs.append(f"loop:tool={name}:count={c}")
        if name == "__no_tool__" and c >= 3:
            sigs.append(f"loop:no_tool_call:count={c}")
    for err, c in err_counts.items():
        if c >= 3:
            sigs.append(f"loop:error_repeat:count={c}")

    # Tool fault (aggregate)
    err_lines = sum(1 for row in window if row.get("error"))
    tool_fail_lines = sum(
        1
        for row in window
        if row.get("tool_check_applicable") and row.get("tool_pass") is False
    )
    if err_lines:
        sigs.append(f"tool_fault:error_rows={err_lines}")
    if tool_fail_lines:
        sigs.append(f"tool_fault:tool_pass_false_rows={tool_fail_lines}")

    # Stall: same response text for >= half of F
    half = max(1, (f + 1) // 2)
    resp_counts = Counter(str(row.get("response") or "").strip() for row in window)
    top_r, top_c = resp_counts.most_common(1)[0]
    if top_r and top_c >= half:
        sigs.append(f"stall:repeated_response:count={top_c}")

    # Progress stall: same (task_id, turn_index) for >= half of window
    phase_counts = Counter(
        f"{row.get('task_id')!s}:{row.get('turn_index')!s}" for row in window
    )
    top_p, top_pc = phase_counts.most_common(1)[0]
    if top_pc >= half:
        sigs.append(f"stall:same_task_turn:phase={top_p}:count={top_pc}")

    # Low quality: mean rubric_composite when present
    scores = [r for row in window if (r := rubric_score(row)) is not None]
    if scores:
        mean = sum(scores) / len(scores)
        if mean < 0.5:
            sigs.append(f"low_quality:mean_rubric_composite={mean:.4f}")
    else:
        # Proxy: 8 consecutive lines with no tool in response
        run = 0
        max_run = 0
        for row in window:
            resp = str(row.get("response") or "")
            if extract_tool_name(resp) is None and not row.get("error"):
                run += 1
                max_run = max(max_run, run)
            else:
                run = 0
        if max_run >= 8:
            sigs.append(f"low_quality:no_tool_run_length={max_run}")

    # Dedup preserve order
    seen: set[str] = set()
    out: list[str] = []
    for s in sigs:
        if s not in seen:
            seen.add(s)
            out.append(s)
    return out


def stub_delta(
    *,
    n: int,
    w: int,
    f: int,
    source: Path,
    signatures: list[str],
) -> dict[str, Any]:
    return {
        "schema": "hsm.harness_delta.v1",
        "arxiv": "2605.09998",
        "refiner_tick_line": n,
        "warmup_w": w,
        "period_f": f,
        "source_file": str(source.resolve()),
        "failure_signatures": signatures,
        "prompt_patch": {
            "op": "update",
            "summary": "Stub — fill after human or LLM Refiner reviews signatures.",
            "text": None,
        },
        "agent_crud": [],
        "skill_crud": [],
        "memory_policy_crud": [],
        "notes": "Deterministic pass only. Safe apply: re-run hsm-eval on a small --limit before promote.",
    }


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("jsonl", type=Path, help="Path to turns_hsm.jsonl")
    p.add_argument(
        "--out-dir",
        type=Path,
        default=None,
        help="Directory for harness_delta_<n>.json (default: jsonl parent)",
    )
    p.add_argument("--W", type=int, default=10, help="Warm-up lines (no refiner)")
    p.add_argument("--F", type=int, default=50, help="Refiner every F lines after warm-up")
    p.add_argument(
        "--tau-max",
        type=int,
        default=256,
        help="Ring buffer max lines for context (>= F)",
    )
    p.add_argument(
        "--dry-run",
        action="store_true",
        help="Print when refiner would fire; do not write files",
    )
    args = p.parse_args()
    path: Path = args.jsonl
    if not path.is_file():
        print(f"error: not a file: {path}", file=sys.stderr)
        return 2

    out_dir = args.out_dir if args.out_dir is not None else path.parent
    out_dir.mkdir(parents=True, exist_ok=True)

    w, f = args.W, args.F
    tau_max = max(args.tau_max, f)
    ring: list[dict[str, Any]] = []
    n = 0

    with path.open(encoding="utf-8") as fh:
        for line in fh:
            line = line.strip()
            if not line:
                continue
            try:
                row = json.loads(line)
            except json.JSONDecodeError as e:
                print(f"error: line {n + 1}: {e}", file=sys.stderr)
                return 1
            if not isinstance(row, dict):
                print(f"error: line {n + 1}: expected JSON object", file=sys.stderr)
                return 1

            n += 1
            ring.append(row)
            if len(ring) > tau_max:
                ring.pop(0)

            if n <= w:
                continue
            if (n - w) % f != 0:
                continue

            window = ring[-f:] if len(ring) >= f else ring[:]
            sigs = failure_signatures(window, f)
            delta = stub_delta(n=n, w=w, f=f, source=path, signatures=sigs)
            out_path = out_dir / f"harness_delta_{n}.json"
            if args.dry_run:
                print(f"dry-run: would write {out_path} signatures={sigs}")
            else:
                out_path.write_text(
                    json.dumps(delta, indent=2, ensure_ascii=False) + "\n",
                    encoding="utf-8",
                )
                print(f"wrote {out_path} signatures={len(sigs)}")

    if n == 0:
        print("warning: no JSONL rows read", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
