"""
failure_taxonomy.py — Classify WHY a KPI scored below target.

Given evaluation metrics from evaluate_turn.py + kpi_verifier.py, this module
produces a structured FailureClassification that routes to the correct
intervention type (prompt fix, tool config, context injection, infra fix).

Taxonomy (ordered by frequency in production):

  TOOL_INACTION        — Agent never called any tools (tools=0). Most common.
                         Root cause: prompt doesn't trigger tool use, or
                         worker dispatch failed silently.

  TOOL_SELECTION       — Agent called tools but picked the wrong ones.
                         E.g. used memory_search when task_create was needed.

  TOOL_PARAM_HALLUC   — Agent called the right tool but hallucinated params.
                         E.g. invented a tool_key not in the company catalog.

  CONTEXT_LOSS         — Agent had correct tool calls but final answer doesn't
                         reflect the retrieved context (grounding failure).

  REASONING_FAILURE    — Agent called tools, got data, but drew wrong conclusion
                         or produced insufficient output (answer too short/wrong).

  TIMEOUT_INFRA        — Latency exceeded threshold without completion. Infra
                         issue — not an agent intelligence problem.

  NETWORK_ERROR        — HTTP/connection failure during eval run itself.

  PARTIAL_SUCCESS      — Some KPI checks passed, others didn't. Agent is
                         partially capable — needs targeted refinement.

Usage:
    from failure_taxonomy import classify_failure, FailureClassification

    classification = classify_failure(
        metrics=turn_metrics,          # from evaluate_turn.score_turn()
        kpi_score=0.14,                # from kpi_verifier.verify_kpis()
        scorer="task_state",           # which scorer was used
        kpis={"task_created": True},   # the KPI spec
        ndjson_lines=lines,            # raw NDJSON trace
        threshold=0.7,                 # minimum acceptable score
    )

    print(classification.failure_type)   # "TOOL_INACTION"
    print(classification.intervention)   # "prompt_engineering"
    print(classification.evidence)       # {"tools_called": 0, ...}
    print(classification.suggestion)     # human-readable fix suggestion
"""

from __future__ import annotations

import json
from dataclasses import dataclass, field, asdict
from enum import Enum
from typing import Any, Optional


class FailureType(str, Enum):
    TOOL_INACTION = "TOOL_INACTION"
    TOOL_SELECTION = "TOOL_SELECTION"
    TOOL_PARAM_HALLUC = "TOOL_PARAM_HALLUC"
    CONTEXT_LOSS = "CONTEXT_LOSS"
    REASONING_FAILURE = "REASONING_FAILURE"
    TIMEOUT_INFRA = "TIMEOUT_INFRA"
    NETWORK_ERROR = "NETWORK_ERROR"
    PARTIAL_SUCCESS = "PARTIAL_SUCCESS"
    PASS = "PASS"


class InterventionType(str, Enum):
    """What kind of fix this failure routes to."""
    PROMPT_ENGINEERING = "prompt_engineering"
    TOOL_CONFIG = "tool_config"
    CONTEXT_INJECTION = "context_injection"
    INFRA_FIX = "infra_fix"
    PARAM_GUARDRAIL = "param_guardrail"
    NONE = "none"


# Mapping: failure type -> default intervention
_INTERVENTION_MAP: dict[FailureType, InterventionType] = {
    FailureType.TOOL_INACTION: InterventionType.PROMPT_ENGINEERING,
    FailureType.TOOL_SELECTION: InterventionType.TOOL_CONFIG,
    FailureType.TOOL_PARAM_HALLUC: InterventionType.PARAM_GUARDRAIL,
    FailureType.CONTEXT_LOSS: InterventionType.CONTEXT_INJECTION,
    FailureType.REASONING_FAILURE: InterventionType.PROMPT_ENGINEERING,
    FailureType.TIMEOUT_INFRA: InterventionType.INFRA_FIX,
    FailureType.NETWORK_ERROR: InterventionType.INFRA_FIX,
    FailureType.PARTIAL_SUCCESS: InterventionType.PROMPT_ENGINEERING,
    FailureType.PASS: InterventionType.NONE,
}


@dataclass
class FailureClassification:
    failure_type: FailureType
    intervention: InterventionType
    confidence: float  # 0.0-1.0 how sure we are of this classification
    evidence: dict[str, Any] = field(default_factory=dict)
    suggestion: str = ""
    sub_failures: list[FailureClassification] = field(default_factory=list)

    def to_dict(self) -> dict:
        d = {
            "failure_type": self.failure_type.value,
            "intervention": self.intervention.value,
            "confidence": round(self.confidence, 2),
            "evidence": self.evidence,
            "suggestion": self.suggestion,
        }
        if self.sub_failures:
            d["sub_failures"] = [sf.to_dict() for sf in self.sub_failures]
        return d

    def to_json(self) -> str:
        return json.dumps(self.to_dict(), indent=2)


# ── Classification Logic ─────────────────────────────────────────────────────


def _extract_tool_names(ndjson_lines: list[dict]) -> list[str]:
    """Extract ordered tool names from trace."""
    seen_ids: set[str] = set()
    tools: list[str] = []
    for line in ndjson_lines:
        if line.get("type") not in ("runtime", "runtime_raw"):
            continue
        payload = line.get("payload") or {}
        if (payload.get("event_type") or "") != "tool_start":
            continue
        name = payload.get("tool_name") or ""
        call_id = str(payload.get("call_id") or payload.get("callId") or "")
        if call_id and call_id in seen_ids:
            continue
        if call_id:
            seen_ids.add(call_id)
        if name:
            tools.append(name)
    return tools


def _has_network_error(ndjson_lines: list[dict]) -> bool:
    """Check if there was a network/connection error in the trace."""
    for line in ndjson_lines:
        if line.get("type") == "error":
            msg = str(line.get("message") or "").lower()
            if any(k in msg for k in ("network", "connection", "timeout", "econnrefused", "dns")):
                return True
    return False


def _has_worker_telemetry_timeout(ndjson_lines: list[dict]) -> bool:
    """Worker dispatch started but did not produce terminal observable evidence."""
    for line in ndjson_lines:
        if line.get("telemetry_timeout") is True:
            return True
        if line.get("type") not in ("error", "done", "harness_observation"):
            continue
        msg = str(line.get("message") or line.get("reply") or "").lower()
        if "did not reach terminal status within the telemetry window" in msg:
            return True
        if "no worker tool activity observed within telemetry window" in msg:
            return True
        if "worker timed out after" in msg:
            return True
        if "worker" in msg and "telemetry" in msg and "timeout" in msg:
            return True
    return False


def _extract_final_text(ndjson_lines: list[dict]) -> str:
    """Get the final answer text from the trace."""
    text = ""
    for line in ndjson_lines:
        t = line.get("type", "")
        if t == "final_answer":
            msg = (line.get("payload") or {}).get("message", "")
            if isinstance(msg, str):
                text = msg
        elif t == "done":
            reply = line.get("reply", "")
            if isinstance(reply, str) and reply.strip():
                text = reply
        elif t == "stream_event":
            ev = line.get("event") or {}
            if ev.get("type") == "content_block_delta":
                delta = ev.get("delta") or {}
                if delta.get("type") == "text_delta":
                    text += delta.get("text", "")
    return text


# ── Scorer-specific expected tools ───────────────────────────────────────────

# What tools SHOULD have been called for each scorer type
_EXPECTED_TOOLS: dict[str, list[str]] = {
    "task_state": ["company_task_create", "company_task_update"],
    "memory_grounding": ["company_memory_search", "company_memory_append"],
    "tool_sequence": ["company_tool_call"],
    "stigmergic": ["stigmergic_note_create", "company_task_update"],
    "answer_keywords": [],  # Any tool that produces text output
    "composite": [],
}


def _expected_tools_for_scorer(scorer: str, kpis: dict) -> list[str]:
    """Return tools expected given the scorer + specific KPI spec."""
    base = list(_EXPECTED_TOOLS.get(scorer, []))

    # Augment from KPI spec
    if kpis.get("tool_sequence_contains"):
        base.extend(kpis["tool_sequence_contains"])
    if kpis.get("memory_tool_called"):
        base.extend(["company_memory_search", "company_memory_append"])

    return list(set(base))


# ── Main Classifier ──────────────────────────────────────────────────────────


def classify_failure(
    metrics: dict[str, Any],
    kpi_score: float,
    scorer: str,
    kpis: dict[str, Any],
    ndjson_lines: list[dict],
    threshold: float = 0.7,
    latency_cap_s: float = 400.0,
) -> FailureClassification:
    """
    Classify why a KPI evaluation failed.

    Args:
        metrics: Output from evaluate_turn.score_turn()
        kpi_score: Score from kpi_verifier.verify_kpis()
        scorer: Which scorer was used (task_state, memory_grounding, etc.)
        kpis: The KPI specification dict
        ndjson_lines: Raw NDJSON trace lines
        threshold: Minimum acceptable blended score (default 0.7)
        latency_cap_s: Latency above which we flag TIMEOUT_INFRA

    Returns:
        FailureClassification with type, intervention, evidence, suggestion
    """
    blended = metrics.get("score", 0.0)
    tool_calls = metrics.get("tool_calls", 0)
    finalized = metrics.get("finalized", False)
    error = metrics.get("error", False)
    latency = metrics.get("latency_s", 0.0)
    streamed_chars = metrics.get("streamed_chars", 0)
    worker_evidence_observed = bool(metrics.get("worker_evidence_observed"))
    telemetry_timeout = bool(metrics.get("telemetry_timeout")) or _has_worker_telemetry_timeout(ndjson_lines)

    # ── PASS: Score meets threshold ──────────────────────────────────────────
    if blended >= threshold and kpi_score >= threshold:
        return FailureClassification(
            failure_type=FailureType.PASS,
            intervention=InterventionType.NONE,
            confidence=1.0,
            evidence={"blended": blended, "kpi_score": kpi_score},
            suggestion="No intervention needed.",
        )

    # ── NETWORK_ERROR ────────────────────────────────────────────────────────
    if _has_network_error(ndjson_lines):
        return FailureClassification(
            failure_type=FailureType.NETWORK_ERROR,
            intervention=InterventionType.INFRA_FIX,
            confidence=0.95,
            evidence={
                "latency_s": latency,
                "error_lines": [
                    l for l in ndjson_lines
                    if l.get("type") == "error"
                ][:3],
            },
            suggestion="Network failure during eval — retry or check connectivity to Company OS API.",
        )

    # ── WORKER TELEMETRY / COMPLETION TIMEOUT ────────────────────────────────
    if telemetry_timeout and not finalized:
        return FailureClassification(
            failure_type=FailureType.TIMEOUT_INFRA,
            intervention=InterventionType.INFRA_FIX,
            confidence=0.93,
            evidence={
                "latency_s": latency,
                "finalized": finalized,
                "tool_calls": tool_calls,
                "worker_evidence_observed": worker_evidence_observed,
                "telemetry_timeout": telemetry_timeout,
                "error_lines": [
                    l for l in ndjson_lines
                    if l.get("type") in ("error", "harness_observation")
                ][:3],
            },
            suggestion=(
                "Worker dispatch did not reach terminal observable completion. "
                "This is a worker telemetry/completion boundary issue, not prompt-only tool inaction. "
                "Check execute-worker lifecycle, task_run status transitions, and high-value tool evidence capture."
            ),
        )

    # ── TIMEOUT_INFRA ────────────────────────────────────────────────────────
    if latency >= latency_cap_s and not finalized and tool_calls == 0:
        return FailureClassification(
            failure_type=FailureType.TIMEOUT_INFRA,
            intervention=InterventionType.INFRA_FIX,
            confidence=0.85,
            evidence={
                "latency_s": latency,
                "latency_cap_s": latency_cap_s,
                "finalized": finalized,
                "tool_calls": tool_calls,
            },
            suggestion=(
                f"Agent timed out at {latency:.0f}s with zero tool execution. "
                "Likely worker dispatch failure or queue stall. "
                "Check: is the execute-worker process running? Is the task queue draining?"
            ),
        )

    # ── TOOL_INACTION: Most common — zero tools fired ────────────────────────
    if tool_calls == 0:
        expected = _expected_tools_for_scorer(scorer, kpis)
        return FailureClassification(
            failure_type=FailureType.TOOL_INACTION,
            intervention=InterventionType.PROMPT_ENGINEERING,
            confidence=0.92,
            evidence={
                "tool_calls": 0,
                "expected_tools": expected,
                "finalized": finalized,
                "latency_s": latency,
                "scorer": scorer,
                "streamed_chars": streamed_chars,
            },
            suggestion=(
                f"Agent produced no tool calls. Expected: {expected or 'any tools'}. "
                "Interventions: (1) Add explicit tool-use instruction to system prompt, "
                "(2) Verify forceWorkerDispatch is true, "
                "(3) Check that persona has tool permissions in Company OS config."
            ),
        )

    # ── From here, tools > 0: analyze what went wrong ────────────────────────
    actual_tools = _extract_tool_names(ndjson_lines)
    expected_tools = _expected_tools_for_scorer(scorer, kpis)
    final_text = _extract_final_text(ndjson_lines)

    # ── TOOL_SELECTION: Wrong tools called ───────────────────────────────────
    if expected_tools:
        actual_set = set(actual_tools)
        expected_set = set(expected_tools)
        overlap = actual_set & expected_set

        if not overlap and expected_set:
            return FailureClassification(
                failure_type=FailureType.TOOL_SELECTION,
                intervention=InterventionType.TOOL_CONFIG,
                confidence=0.85,
                evidence={
                    "actual_tools": actual_tools,
                    "expected_tools": expected_tools,
                    "overlap": list(overlap),
                    "scorer": scorer,
                },
                suggestion=(
                    f"Agent called {actual_tools} but needed {expected_tools}. "
                    "Interventions: (1) Add tool descriptions to system prompt, "
                    "(2) Provide few-shot examples of correct tool selection, "
                    "(3) Check tool catalog registration."
                ),
            )

    # ── TOOL_PARAM_HALLUC: Right tool, wrong params ──────────────────────────
    if kpis.get("no_hallucinated_tool_key") and kpi_score < threshold:
        # The kpi_verifier already checked for hallucinated keys
        return FailureClassification(
            failure_type=FailureType.TOOL_PARAM_HALLUC,
            intervention=InterventionType.PARAM_GUARDRAIL,
            confidence=0.80,
            evidence={
                "actual_tools": actual_tools,
                "kpi_score": kpi_score,
                "scorer": scorer,
            },
            suggestion=(
                "Agent called correct tools but hallucinated parameter values "
                "(e.g. tool_key not in company catalog). "
                "Interventions: (1) Inject tool catalog as context, "
                "(2) Add enum constraint to tool schema, "
                "(3) Validate params pre-execution."
            ),
        )

    # ── CONTEXT_LOSS: Tools called, data retrieved, but answer not grounded ──
    # Only applies when the scorer explicitly checks grounding (memory_grounding)
    # or when memory tools were actually called for answer_keywords
    memory_tools_used = bool(set(actual_tools) & {"company_memory_search", "company_memory_append"})
    if scorer == "memory_grounding" or (scorer == "answer_keywords" and memory_tools_used):
        if tool_calls > 0 and kpi_score < threshold and streamed_chars > 50:
            return FailureClassification(
                failure_type=FailureType.CONTEXT_LOSS,
                intervention=InterventionType.CONTEXT_INJECTION,
                confidence=0.75,
                evidence={
                    "tool_calls": tool_calls,
                    "actual_tools": actual_tools,
                    "streamed_chars": streamed_chars,
                    "kpi_score": kpi_score,
                    "answer_preview": final_text[:200] if final_text else "",
                },
                suggestion=(
                    "Agent called tools and got data but final answer doesn't reflect it. "
                    "Interventions: (1) Add 'cite your sources' instruction, "
                    "(2) Increase context window for tool results, "
                    "(3) Add grounding verification step before finalize."
                ),
            )

    # ── REASONING_FAILURE: Tools OK, context OK, but wrong conclusion ────────
    if tool_calls > 0 and kpi_score < threshold:
        # Check if it's partial
        if kpi_score > 0.0 and kpi_score < threshold:
            return FailureClassification(
                failure_type=FailureType.PARTIAL_SUCCESS,
                intervention=InterventionType.PROMPT_ENGINEERING,
                confidence=0.70,
                evidence={
                    "kpi_score": kpi_score,
                    "threshold": threshold,
                    "tool_calls": tool_calls,
                    "actual_tools": actual_tools,
                    "scorer": scorer,
                    "gap": round(threshold - kpi_score, 2),
                },
                suggestion=(
                    f"Agent achieved {kpi_score:.0%} of target ({threshold:.0%} needed). "
                    f"Gap: {threshold - kpi_score:.0%}. "
                    "Some KPI checks passed. Targeted refinement of specific failing checks needed."
                ),
            )

        return FailureClassification(
            failure_type=FailureType.REASONING_FAILURE,
            intervention=InterventionType.PROMPT_ENGINEERING,
            confidence=0.65,
            evidence={
                "tool_calls": tool_calls,
                "actual_tools": actual_tools,
                "kpi_score": kpi_score,
                "streamed_chars": streamed_chars,
                "finalized": finalized,
                "answer_preview": final_text[:200] if final_text else "",
            },
            suggestion=(
                "Agent used tools correctly but produced wrong output. "
                "Interventions: (1) Add chain-of-thought reasoning instructions, "
                "(2) Provide output format examples, "
                "(3) Add self-verification step before finalize."
            ),
        )

    # ── Fallback: general reasoning failure ──────────────────────────────────
    return FailureClassification(
        failure_type=FailureType.REASONING_FAILURE,
        intervention=InterventionType.PROMPT_ENGINEERING,
        confidence=0.50,
        evidence={
            "blended": blended,
            "kpi_score": kpi_score,
            "tool_calls": tool_calls,
            "scorer": scorer,
        },
        suggestion="General failure — review trace manually for root cause.",
    )


# ── Batch Classification ─────────────────────────────────────────────────────


def classify_eval_run(
    results: list[dict[str, Any]],
    threshold: float = 0.7,
) -> dict[str, Any]:
    """
    Classify all task results from a full eval run.

    Args:
        results: List of dicts, each with keys:
            - metrics: from score_turn()
            - kpi_score: float
            - scorer: str
            - kpis: dict
            - ndjson_lines: list[dict]
            - label: str (task label)

    Returns:
        Summary dict with:
            - classifications: list of per-task classifications
            - summary: aggregated failure type counts
            - dominant_failure: the most common failure type
            - intervention_priority: ordered list of interventions to try
    """
    classifications: list[dict] = []
    type_counts: dict[str, int] = {}
    intervention_counts: dict[str, int] = {}

    for result in results:
        c = classify_failure(
            metrics=result["metrics"],
            kpi_score=result.get("kpi_score", 0.0),
            scorer=result.get("scorer", ""),
            kpis=result.get("kpis", {}),
            ndjson_lines=result.get("ndjson_lines", []),
            threshold=threshold,
        )

        entry = c.to_dict()
        entry["label"] = result.get("label", "")
        entry["agent"] = result.get("persona", "")
        entry["scorer"] = result.get("scorer", "")
        classifications.append(entry)

        ft = c.failure_type.value
        type_counts[ft] = type_counts.get(ft, 0) + 1
        iv = c.intervention.value
        intervention_counts[iv] = intervention_counts.get(iv, 0) + 1

    # Sort interventions by frequency (most impactful first)
    intervention_priority = sorted(
        intervention_counts.items(),
        key=lambda x: x[1],
        reverse=True,
    )

    dominant = (
        max(type_counts, key=lambda failure_type: type_counts[failure_type])
        if type_counts
        else "PASS"
    )

    return {
        "classifications": classifications,
        "summary": {
            "total_tasks": len(results),
            "failure_type_counts": type_counts,
            "intervention_counts": intervention_counts,
        },
        "dominant_failure": dominant,
        "intervention_priority": [
            {"intervention": iv, "affected_tasks": count}
            for iv, count in intervention_priority
            if iv != "none"
        ],
    }


# ── CLI ──────────────────────────────────────────────────────────────────────

if __name__ == "__main__":
    import sys

    # Quick demo with synthetic data matching the live run we just saw
    demo_metrics = {
        "score": 0.30,
        "tool_calls": 0,
        "finalized": False,
        "error": False,
        "latency_s": 423.8,
        "streamed_chars": 0,
    }

    c = classify_failure(
        metrics=demo_metrics,
        kpi_score=0.0,
        scorer="task_state",
        kpis={"task_created": True, "assigned_to": "cto-agent"},
        ndjson_lines=[],
        threshold=0.7,
    )

    print(c.to_json())
    sys.exit(0)
