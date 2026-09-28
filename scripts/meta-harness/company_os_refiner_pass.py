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
import re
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


def _has_weak_kpi(row: dict[str, Any]) -> bool:
    return any(
        isinstance(item, dict)
        and isinstance(item.get("score"), (int, float))
        and not isinstance(item.get("score"), bool)
        and item["score"] < 1.0
        for item in _as_list(row.get("kpi_evidence"))
    )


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
    tool_sequence: list[str] = []
    tool_errors: list[dict[str, str]] = []
    seen_call_ids: set[str] = set()
    for line in lines:
        if line.get("type") not in ("runtime", "runtime_raw"):
            continue
        payload = line.get("payload") if isinstance(line.get("payload"), dict) else {}
        if payload.get("event_type") == "tool_error":
            tool_errors.append({
                "tool": str(payload.get("tool_name") or "unknown_tool")[:160],
                "error": str(payload.get("error") or payload.get("message") or "tool_error")[:240],
            })
        if payload.get("event_type") != "tool_start":
            continue
        call_id = str(payload.get("call_id") or payload.get("callId") or "").strip()
        if call_id and call_id in seen_call_ids:
            continue
        if call_id:
            seen_call_ids.add(call_id)
        tool_name = str(payload.get("tool_name") or "").strip()
        if tool_name:
            tool_sequence.append(tool_name)
    if not tool_sequence:
        for line in reversed(lines):
            if line.get("type") != "harness_observation":
                continue
            reply = line.get("reply")
            if isinstance(reply, str):
                import re
                match = re.search(r"\*Hermes:\s*\d+\s*tool\s*calls?\s*\(([^)]+)\)", reply)
                if match:
                    tool_sequence = [part.strip() for part in match.group(1).split(",") if part.strip()]
                    break
    response = _done_reply(lines)
    trace_id = next(
        (str(line.get("trace_id")) for line in lines if isinstance(line.get("trace_id"), str) and line.get("trace_id")),
        None,
    )
    run_id = next(
        (str(line.get("run_id")) for line in lines if isinstance(line.get("run_id"), str) and line.get("run_id")),
        None,
    )
    return {
        "turn_id": label,
        "persona": str(result.get("persona") or ""),
        "company_id": str(result.get("company_id") or ""),
        "prompt": str(result.get("prompt") or ""),
        "source_trace_id": trace_id,
        "source_run_id": run_id,
        "score": _as_float(result.get("score")),
        "finalized": _as_bool(result.get("finalized")),
        "error": _as_bool(result.get("error")) or bool(raw_errors),
        "tool_calls": _as_int(result.get("tool_calls")),
        "tool_sequence": tool_sequence,
        "tool_errors": tool_errors,
        "kpi_evidence": _as_list(result.get("kpi_evidence")),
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

    failed_tool_counts: Counter[str] = Counter()
    weak_kpi_counts: Counter[str] = Counter()
    for row in window:
        for item in _as_list(row.get("tool_errors")):
            if isinstance(item, dict):
                failed_tool_counts[str(item.get("tool") or "unknown_tool")] += 1
        for item in _as_list(row.get("kpi_evidence")):
            if isinstance(item, dict) and isinstance(item.get("score"), (int, float)) and item.get("score") < 1.0:
                weak_kpi_counts[str(item.get("name") or "unnamed_check")] += 1
    for tool_name, count in failed_tool_counts.most_common():
        sigs.append(f"tool_error:tool={tool_name}:count={count}")
    for check_name, count in weak_kpi_counts.most_common():
        sigs.append(f"kpi_failure:check={check_name}:count={count}")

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
            "tool_sequence": row.get("tool_sequence", []),
            "kpi_evidence": row.get("kpi_evidence", []),
        }
        for row in window
        if row.get("error") or not row.get("finalized") or _as_float(row.get("score")) < 0.5 or _has_weak_kpi(row)
    ]
    root_prefixes = (
        "tool_error:", "kpi_failure:", "not_finalized:", "tool_fault:",
        "error_message:", "loop:", "stall:", "low_quality:",
    )

    def failure_count(signature: str) -> int:
        match = re.search(r"(?:count|rows)=([0-9]+)", signature)
        return int(match.group(1)) if match else 1

    root_signatures = [signature for signature in signatures if signature.startswith(root_prefixes)]
    raw_primary_signature = max(
        root_signatures,
        key=lambda signature: (failure_count(signature), -root_prefixes.index(next(prefix for prefix in root_prefixes if signature.startswith(prefix)))),
        default=None,
    )
    primary_signature = (
        "runtime_error"
        if isinstance(raw_primary_signature, str) and raw_primary_signature.startswith("error_message:")
        else raw_primary_signature
    )
    if not primary_signature:
        primary_target = None
        primary_surface = None
        primary_hypothesis = "No failure signature was detected; no code change is proposed."
    elif isinstance(primary_signature, str) and primary_signature.startswith("not_finalized:"):
        primary_target = "web/company-console/app/lib/operator-chat-timeouts.ts"
        primary_surface = "runtime_guard"
        primary_hypothesis = "The run did not reach a verified terminal response."
    elif isinstance(primary_signature, str) and primary_signature.startswith(("tool_fault:", "tool_error:")):
        primary_target = "web/company-console/app/lib/agent-chat-detectors.ts"
        primary_surface = "tool_routing"
        primary_hypothesis = "The task failed at tool selection, invocation, or tool evidence collection."
    elif isinstance(primary_signature, str) and primary_signature.startswith(("loop:", "stall:")):
        primary_target = "web/company-console/app/lib/operator-chat-timeouts.ts"
        primary_surface = "runtime_guard"
        primary_hypothesis = "The run repeated a phase without observable progress."
    elif primary_signature == "runtime_error":
        primary_target = "Company OS runtime integration for the recorded failure class"
        primary_surface = "runtime_integration"
        primary_hypothesis = "A repeated runtime error is the dominant failure signal."
    else:
        primary_target = "Company OS agent-chat prompt policy"
        primary_surface = "prompt_policy"
        primary_hypothesis = "The agent completed the turn but missed its quality target."

    def matches_primary(row: dict[str, Any]) -> bool:
        if isinstance(primary_signature, str) and primary_signature.startswith("tool_error:"):
            tool = primary_signature.split("tool=", 1)[-1].split(":count=", 1)[0]
            return any(isinstance(error, dict) and error.get("tool") == tool for error in _as_list(row.get("tool_errors")))
        if isinstance(primary_signature, str) and primary_signature.startswith("kpi_failure:"):
            check = primary_signature.split("check=", 1)[-1].split(":count=", 1)[0]
            return any(isinstance(item, dict) and item.get("name") == check and isinstance(item.get("score"), (int, float)) and item.get("score", 1) < 1.0 for item in _as_list(row.get("kpi_evidence")))
        if isinstance(primary_signature, str) and primary_signature.startswith("not_finalized:"):
            return not row.get("finalized")
        if isinstance(primary_signature, str) and primary_signature.startswith("tool_fault:no_tool"):
            return _as_int(row.get("tool_calls")) == 0
        if isinstance(primary_signature, str) and primary_signature.startswith("tool_fault:"):
            return bool(row.get("error")) or bool(_as_list(row.get("tool_errors")))
        return bool(row.get("error")) or not row.get("finalized") or _as_float(row.get("score")) < 0.5 or _has_weak_kpi(row)

    source_turn = next((row for row in window if matches_primary(row)), None)
    scenario = None
    if primary_signature and source_turn and source_turn.get("prompt") and source_turn.get("company_id"):
        scenario = {
            "schema": "hsm.company_os.sdk_eval_experiment.v1",
            "status": "draft_requires_review",
            "name": f"trace-regression-{source_turn['turn_id']}",
            "agentRef": str(source_turn.get("persona") or "operator"),
            "companyId": source_turn["company_id"],
            "metrics": ["goal_success", "trajectory_completeness", "tool_selection_accuracy"],
            "cases": [
                {
                    "id": f"regression-{source_turn['turn_id']}",
                    "prompt": source_turn["prompt"],
                    "metadata": {
                        "source_trace_id": source_turn.get("source_trace_id"),
                        "source_run_id": source_turn.get("source_run_id"),
                        "failure_signature": primary_signature,
                        "observed_tool_sequence": source_turn.get("tool_sequence", []),
                        "observed_tool_errors": source_turn.get("tool_errors", []),
                        "observed_kpi_evidence": source_turn.get("kpi_evidence", []),
                        "judge_rubric": "Grade whether the agent completes the request, uses Company OS tools and evidence correctly, and reports the resulting state honestly.",
                    },
                }
            ],
            "generatedFrom": {
                "source": "company_os_failed_turn",
                "trace_id": source_turn.get("source_trace_id"),
                "run_id": source_turn.get("source_run_id"),
                "failure_signature": primary_signature,
            },
            "curation_required": [
                "expected user-visible end state",
                "metadata.expected_tools (use an empty array only when no tool is required)",
                "at least one deterministic KPI supported by trace or source-task evidence",
            ],
        }

    deferred = {
        "op": "defer",
        "target": None,
        "summary": "Not selected for this single-cause candidate.",
        "text": None,
    }
    supported_surfaces = {"prompt_policy", "tool_routing", "runtime_guard"}
    can_propose = bool(primary_signature and primary_surface in supported_surfaces)
    selected_change = {
        "op": "suggest" if can_propose else "no_action",
        "target": primary_target if can_propose else None,
        "surface": primary_surface if can_propose else None,
        "summary": primary_hypothesis if can_propose else (
            "Failure observed; no allowlisted change surface can be attributed safely."
            if primary_signature
            else primary_hypothesis
        ),
        "text": None,
    }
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
        "primary_failure_signature": primary_signature,
        "weak_turns": weak_turns,
        "proposed_change": selected_change,
        "scenario_proposal": scenario,
        "prompt_policy_patch": selected_change if primary_surface == "prompt_policy" else deferred,
        "skill_dispatch_patch": selected_change if primary_surface == "tool_routing" else deferred,
        "runtime_guard_patch": selected_change if primary_surface == "runtime_guard" else deferred,
        "memory_policy_patch": deferred,
        "sub_agent_patch": deferred,
        "notes": "One root cause and one proposed change per candidate. Scenario proposals remain drafts until expected-state/KPI evidence is curated; promotion still requires paired runtime regression and explicit human approval.",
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
