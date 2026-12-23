"""Replay redacted historical process events without starting any model or services.

The cache contains structural evidence only. No prompts, responses, original
call IDs, timestamps, model names, or precomputed scores are inputs to replay.
The numbers measure the current scorer on a fixed historical run.
"""

from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import sys

from evaluate_turn import score_turn

CACHE = Path(__file__).resolve().parents[2] / ".ci/eval-cache/turns.json"
# One-based positions in meta_harness.EVAL_TASKS. The suite order is pinned
# by the compatibility test without importing the live runner and its I/O.
TASKS = (
    "eng_repo_intel",
    "eng_validate_delivery",
    "eng_review",
    "research_harness_papers",
    "coord_priorities",
    "qa_validate",
    "stigmergic_recall",
    "eng_perf",
)
PAPER_SMOKE = ("eng_repo_intel", "research_harness_papers", "stigmergic_recall")


def _unique(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate key")
    return obj


def _require(condition):
    if not condition:
        raise ValueError("invalid structural evidence")


def _event(row):
    """Accept only the closed, text-free event vocabulary of this recording."""
    _require(isinstance(row, dict))
    kind = row.get("kind")
    if kind in ("tool_start", "tool_complete", "tool_error"):
        _require(row.keys() - {"success"} == {"kind", "call", "finalizer"})
        _require(type(row["call"]) is int and 1 <= row["call"] <= 1024)
        _require(type(row["finalizer"]) is bool)
        payload = {"event_type": kind, "call_id": str(row["call"])}
        if "success" in row:
            _require(type(row["success"]) is bool)
            payload["success"] = row["success"]
        if row["finalizer"]:
            payload["tool_name"] = "finalize_response"
        return {"type": "runtime", "payload": payload}
    if kind in ("done", "harness_observation", "final_answer"):
        chars = row.get("chars")
        _require(type(chars) is int and 0 <= chars <= 16384)
        # The recorded replies were empty or nonblank. Only their lengths
        # and nonblank status enter score_turn. Never store reply content.
        text = "x" * chars
        if kind == "final_answer":
            _require(row.keys() == {"kind", "chars"} and chars > 0)
            return {"type": kind, "payload": {"message": text}}
        flags = {"ok", "finalized", "execution_verified", "worker_evidence"}
        fields = {"pending", "running"} if kind == "done" else {"tool_calls", "status"}
        _require(row.keys() == flags | fields | {"kind", "chars"})
        _require(all(type(row[key]) is bool for key in flags))
        result = {"type": kind, "reply": text, **{key: row[key] for key in flags}}
        if kind == "done":
            _require(type(row["pending"]) is bool and type(row["running"]) is bool)
            if row["pending"]:
                result["execution_mode"] = "pending"
            if row["running"]:
                result["status"] = "running"
        else:
            _require(type(row["tool_calls"]) is int and 0 <= row["tool_calls"] <= 1024)
            _require(row["status"] in ("running", "success"))
            result.update(tool_calls=row["tool_calls"], status=row["status"])
        return result
    if kind == "error":
        _require(row.keys() == {"kind", "worker_evidence", "telemetry_timeout"})
        _require(
            type(row["worker_evidence"]) is bool
            and type(row["telemetry_timeout"]) is bool
        )
        return {
            "type": "error",
            "worker_evidence": row["worker_evidence"],
            "telemetry_timeout": row["telemetry_timeout"],
        }
    # Phase names and runtime metadata unrelated to scoring are discarded.
    _require(kind in ("phase", "runtime") and row.keys() == {"kind"})
    return {"type": kind}


def load_cache(path: Path) -> dict[str, list[dict]]:
    raw = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=_unique)
    _require(isinstance(raw, dict) and raw.keys() == {"version", "turns"})
    _require(type(raw["version"]) is int and raw["version"] == 1)
    turns = raw["turns"]
    _require(isinstance(turns, list) and len(turns) == len(TASKS))
    traces = {}
    for slot, turn in enumerate(turns, 1):
        _require(isinstance(turn, dict) and turn.keys() == {"slot", "count", "events"})
        _require(type(turn["slot"]) is int and turn["slot"] == slot)
        events = turn["events"]
        _require(isinstance(events, list) and 2 <= len(events) <= 1024)
        _require(type(turn["count"]) is int and turn["count"] == len(events))
        lines = [_event(event) for event in events]
        terminal = lines[-1]
        _require(
            terminal["type"] in ("done", "error", "final_answer")
            or (
                terminal["type"] == "harness_observation"
                and terminal["status"] == "success"
            )
        )
        traces[TASKS[slot - 1]] = lines
    return traces


def replay(path: Path, paper_smoke: bool) -> dict:
    traces = load_cache(path)
    labels = PAPER_SMOKE if paper_smoke else TASKS
    results = [score_turn(traces[label], 0.0) for label in labels]
    # Match meta_harness.aggregate's three-decimal gate, including failed turns.
    n = len(results)
    return {
        "source": "historical_process_replay",
        "tasks": n,
        "mean_score": round(math.fsum(row["score"] for row in results) / n, 3),
        "finalize_rate": round(sum(row["finalized"] for row in results) / n, 3),
        "errors": sum(row["error"] for row in results),
        # Separate successful tool calls from independently delivered replies.
        "completed_finalizer_calls": sum(
            line.get("payload", {}).get("event_type") == "tool_complete"
            and line["payload"].get("success") is True
            and line["payload"].get("tool_name") == "finalize_response"
            for label in labels
            for line in traces[label]
        ),
    }


def _threshold(text):
    value = float(text)
    if not math.isfinite(value) or not 0 <= value <= 1:
        raise argparse.ArgumentTypeError("expected a finite threshold in [0, 1]")
    return value


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, default=CACHE)
    suite = parser.add_mutually_exclusive_group(required=True)
    suite.add_argument("--paper-smoke", action="store_true")
    suite.add_argument("--tasks", type=int, choices=[len(TASKS)])
    parser.add_argument("--min-mean-score", type=_threshold, required=True)
    parser.add_argument("--min-finalize-rate", type=_threshold, required=True)
    args = parser.parse_args(argv)
    try:
        report = replay(args.cache, args.paper_smoke)
    except (OSError, ValueError, RecursionError):
        print(
            "Missing or invalid historical evaluation cache. Replay stopped.",
            file=sys.stderr,
        )
        return 2
    print(json.dumps(report, sort_keys=True))
    if (
        report["mean_score"] < args.min_mean_score
        or report["finalize_rate"] < args.min_finalize_rate
    ):
        print(
            "Historical evaluation failed the requested quality gate.", file=sys.stderr
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
