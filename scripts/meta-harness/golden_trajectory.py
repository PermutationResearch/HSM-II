"""
golden_trajectory.py — Partial-order (DAG) golden-trajectory check for tool traces.

A golden trajectory names the tools an agent must call, which calls must come
after which, which may be skipped, and which must never happen. Unlike
`tool_sequence_exact` it does not demand one exact sequence, so any ordering
the DAG allows passes.

Spec (the value of `kpis.tool_trajectory`):

    steps:
      - id: discover                 # optional; defaults to the tool name
        tool: company_tool_discover
      - id: call
        tool: company_tool_call
        after: [discover]            # ids of earlier steps this call must follow
      - tool: company_memory_search
        optional: true               # may be skipped; if taken, `after` still binds
    forbidden: [company_update_task] # any call to these is a deviation

Matching: steps are visited in declaration order, so every `after` entry must
name an earlier step (which also rules out cycles). Each step claims the
earliest unclaimed call of its tool that comes after every claimed predecessor
call. Repeated calls and calls to unlisted tools are allowed. A required step
that fails, or an optional step that was skipped, does not constrain the steps
after it, so one root cause yields one deviation.

Deviation kinds, ordered by trace position (the first is the offending step):
    forbidden     a forbidden tool was called
    out_of_order  the tool was called, but never after its predecessors
    missing       a required step's tool was never called (position: end of trace)
"""

from __future__ import annotations

from typing import Any


def parse_trajectory(spec: Any) -> dict:
    """Validate a `tool_trajectory` spec and return it normalized.

    Raises ValueError naming the first problem, so a malformed golden pack
    fails at load time instead of scoring every run as a deviation.
    """
    if not isinstance(spec, dict):
        raise ValueError("tool_trajectory must be a mapping with 'steps'")
    unknown = set(spec) - {"steps", "forbidden"}
    if unknown:
        raise ValueError(f"tool_trajectory has unknown keys: {', '.join(sorted(unknown))}")

    raw_steps = spec.get("steps")
    if not isinstance(raw_steps, list) or not raw_steps:
        raise ValueError("tool_trajectory.steps must be a non-empty list")

    steps: list[dict] = []
    seen: set[str] = set()
    for i, raw in enumerate(raw_steps):
        if not isinstance(raw, dict):
            raise ValueError(f"tool_trajectory.steps[{i}] must be a mapping")
        extra = set(raw) - {"id", "tool", "after", "optional"}
        if extra:
            raise ValueError(f"tool_trajectory.steps[{i}] has unknown keys: {', '.join(sorted(extra))}")
        tool = str(raw.get("tool") or "").strip()
        if not tool:
            raise ValueError(f"tool_trajectory.steps[{i}] needs a 'tool'")
        step_id = str(raw.get("id") or tool).strip()
        if step_id in seen:
            raise ValueError(
                f"tool_trajectory.steps[{i}] duplicate id '{step_id}'; give repeated tools distinct ids"
            )
        after = raw.get("after") or []
        if not isinstance(after, list):
            raise ValueError(f"tool_trajectory.steps[{i}].after must be a list of step ids")
        after = [str(a).strip() for a in after]
        for pred in after:
            if pred not in seen:
                raise ValueError(
                    f"tool_trajectory.steps[{i}] ('{step_id}') is after '{pred}', "
                    "which is not an earlier step; list steps in dependency order"
                )
        optional = raw.get("optional", False)
        if not isinstance(optional, bool):
            raise ValueError(f"tool_trajectory.steps[{i}].optional must be true or false")
        seen.add(step_id)
        steps.append({"id": step_id, "tool": tool, "after": after, "optional": optional})

    forbidden = spec.get("forbidden") or []
    if not isinstance(forbidden, list):
        raise ValueError("tool_trajectory.forbidden must be a list of tool names")
    forbidden = [str(t).strip() for t in forbidden]
    step_tools = {s["tool"] for s in steps}
    clash = sorted(step_tools.intersection(forbidden))
    if clash:
        raise ValueError(f"tool_trajectory lists {', '.join(clash)} as both a step and forbidden")

    return {"steps": steps, "forbidden": forbidden}


def check_trajectory(tool_calls: list[str], spec: Any) -> dict:
    """Check an ordered list of tool names against a golden trajectory.

    Returns:
        passed           True when there is no deviation
        trace            the tool calls that were checked
        matched          step id -> trace index it claimed (None if unmatched)
        deviations       every deviation, ordered by trace position
        first_deviation  deviations[0], or None
    """
    golden = parse_trajectory(spec)
    end = len(tool_calls)
    claimed: set[int] = set()
    matched: dict[str, int | None] = {}
    deviations: list[dict] = []

    for index, tool in enumerate(tool_calls):
        if tool in golden["forbidden"]:
            deviations.append(_deviation(
                "forbidden", None, tool, index, f"#{index} {tool}: forbidden tool was called",
            ))

    for step in golden["steps"]:
        bound, binding = -1, None
        for pred in step["after"]:
            pred_index = matched.get(pred)
            if pred_index is not None and pred_index > bound:
                bound, binding = pred_index, pred
        unclaimed = [i for i, t in enumerate(tool_calls) if t == step["tool"] and i not in claimed]
        hit = next((i for i in unclaimed if i > bound), None)
        matched[step["id"]] = hit
        if hit is not None:
            claimed.add(hit)
        elif unclaimed:
            first = unclaimed[0]
            deviations.append(_deviation(
                "out_of_order", step["id"], step["tool"], first,
                f"#{first} {step['tool']}: step '{step['id']}' must come after "
                f"'{binding}' (#{bound}) but was never called after it",
            ))
        elif not step["optional"]:
            deviations.append(_deviation(
                "missing", step["id"], step["tool"], None,
                f"end of trace: required step '{step['id']}' ({step['tool']}) was never called",
            ))

    deviations.sort(key=lambda d: end if d["index"] is None else d["index"])
    return {
        "passed": not deviations,
        "trace": list(tool_calls),
        "matched": matched,
        "deviations": deviations,
        "first_deviation": deviations[0] if deviations else None,
    }


def _deviation(kind: str, step: str | None, tool: str, index: int | None, message: str) -> dict:
    return {"kind": kind, "step": step, "tool": tool, "index": index, "message": message}
