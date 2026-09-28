"""
Validation for Company OS harness delta artifacts (filled / review-only).

Used by company_os_llm_refiner.py and company_os_delta_apply.py.
"""

from __future__ import annotations

from typing import Any

FILLED_SCHEMA = "hsm.company_os_harness_delta_filled.v1"

# Targets the refiner may propose edits for; anything else is rejected.
ALLOWED_PATCH_TARGETS: frozenset[str] = frozenset(
    {
        "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
        "web/company-console/app/lib/agent-chat-detectors.ts",
        "web/company-console/app/lib/operator-chat-timeouts.ts",
        "GET /api/company/tasks/:task_id/llm-context",
        "postgres:company_agents",
    }
)

PATCH_KEYS = (
    "prompt_policy_patch",
    "skill_dispatch_patch",
    "runtime_guard_patch",
    "memory_policy_patch",
    "sub_agent_patch",
)


def _as_str(v: Any) -> str | None:
    if isinstance(v, str) and v.strip():
        return v
    return None


def _as_dict(v: Any) -> dict[str, Any] | None:
    return v if isinstance(v, dict) else None


def validate_filled_delta(obj: Any) -> list[str]:
    """Return a list of human-readable validation errors (empty => ok)."""
    errors: list[str] = []
    if not isinstance(obj, dict):
        return ["root must be a JSON object"]
    if obj.get("schema") != FILLED_SCHEMA:
        errors.append(f"schema must be {FILLED_SCHEMA!r}")
    if obj.get("apply_policy") != "review_only":
        errors.append("apply_policy must be 'review_only'")

    suggested: list[tuple[str, dict[str, Any]]] = []
    for key in PATCH_KEYS:
        patch = _as_dict(obj.get(key))
        if not patch:
            errors.append(f"missing or invalid patch object: {key}")
            continue
        op = patch.get("op")
        if op not in ("suggest", "defer", "no_action"):
            errors.append(f"{key}.op must be 'suggest', 'defer', or 'no_action'")
        summary = patch.get("summary")
        if not isinstance(summary, str) or not summary.strip():
            errors.append(f"{key}.summary must be a non-empty string")
        text = patch.get("text")
        if op == "suggest":
            suggested.append((key, patch))
            target = _as_str(patch.get("target"))
            if not target:
                errors.append(f"{key}.target must be a non-empty string")
            elif target not in ALLOWED_PATCH_TARGETS:
                errors.append(f"{key}.target not allowlisted: {target!r}")
            if not isinstance(text, str) or not text.strip():
                errors.append(f"{key}.text must contain a concrete proposed change")
        else:
            if patch.get("target") is not None:
                errors.append(f"{key}.target must be null when op is {op!r}")
            if text is not None:
                errors.append(f"{key}.text must be null when op is {op!r}")

    if len(suggested) > 1:
        errors.append("at most one patch surface may be suggested per candidate")

    proposed = _as_dict(obj.get("proposed_change"))
    if suggested:
        key, patch = suggested[0]
        if not proposed or proposed.get("op") != "suggest":
            errors.append("a suggested patch requires proposed_change.op='suggest'")
        else:
            if proposed.get("target") != patch.get("target") or proposed.get("surface") != patch.get("surface"):
                errors.append("the suggested patch must match the selected proposed_change target and surface")
            expected_keys = {
                "prompt_policy": "prompt_policy_patch",
                "tool_routing": "skill_dispatch_patch",
                "runtime_guard": "runtime_guard_patch",
                "memory_policy": "memory_policy_patch",
                "sub_agent_policy": "sub_agent_patch",
            }
            expected_key = expected_keys.get(str(proposed.get("surface") or ""))
            if expected_key != key:
                errors.append("the suggested patch must target the patch surface selected by the refiner")
    elif proposed and proposed.get("op") == "suggest":
        errors.append("proposed_change suggests a change but no patch surface contains it")

    risk = obj.get("risk_notes")
    if not isinstance(risk, list) or not all(isinstance(x, str) for x in risk):
        errors.append("risk_notes must be an array of strings")
    plan = obj.get("verification_plan")
    if not isinstance(plan, list) or not plan:
        errors.append("verification_plan must be a non-empty array of strings")
    elif not all(isinstance(x, str) and x.strip() for x in plan):
        errors.append("verification_plan entries must be non-empty strings")

    return errors


def patch_target_allowlist() -> frozenset[str]:
    return ALLOWED_PATCH_TARGETS
