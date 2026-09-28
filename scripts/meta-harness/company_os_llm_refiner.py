#!/usr/bin/env python3
"""
LLM Refiner for Company OS harness deltas (Continual Harness M1).

Reads a review-only delta from company_os_refiner_pass.py plus optional turns
JSONL, then emits company_os_harness_delta_<n>.filled.json with concrete patch
text proposals. Output is still review-only (apply_policy: review_only).

Modes:
  --mock-llm (default when OPENROUTER_API_KEY is unset): deterministic template
  fill for CI and local smoke.
  With OPENROUTER_API_KEY: calls OpenRouter chat completions (JSON-only).
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import re
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

_MH = Path(__file__).resolve().parent
if str(_MH) not in sys.path:
    sys.path.insert(0, str(_MH))

from harness_delta_filled import FILLED_SCHEMA, PATCH_KEYS, validate_filled_delta

DEFAULT_REFINER_MODEL = "openrouter/openai/gpt-4o-mini"

def read_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def read_turns_tail(path: Path, max_lines: int) -> str:
    if not path.is_file() or max_lines <= 0:
        return ""
    lines = path.read_text(encoding="utf-8").splitlines()
    tail = lines[-max_lines:]
    return "\n".join(tail)


def _filled_from_mock(base: dict[str, Any]) -> dict[str, Any]:
    out = dict(base)
    out["schema"] = FILLED_SCHEMA
    sigs = out.get("failure_signatures") or []
    weak = out.get("weak_turns") or []
    selected = out.get("proposed_change") if isinstance(out.get("proposed_change"), dict) else {}
    selected_surface = selected.get("surface")
    selected_key = {
        "prompt_policy": "prompt_policy_patch",
        "tool_routing": "skill_dispatch_patch",
        "runtime_guard": "runtime_guard_patch",
        "memory_policy": "memory_policy_patch",
        "sub_agent_policy": "sub_agent_patch",
    }.get(selected_surface)
    for key in PATCH_KEYS:
        patch = dict(out[key]) if isinstance(out.get(key), dict) else {}
        patch.setdefault("summary", "Not selected for this single-cause candidate.")
        if key != selected_key or selected.get("op") != "suggest":
            patch.update(op="defer", target=None, text=None)
            out[key] = patch
            continue
        patch.update(
            op="suggest",
            target=selected.get("target"),
            surface=selected_surface,
            summary=str(selected.get("summary") or patch.get("summary")),
        )
        lines = [
            "Deterministic review proposal selected from the primary failure signature.",
            f"Primary failure signature: {out.get('primary_failure_signature') or 'unknown'}",
            f"Observed signatures: {', '.join(str(s) for s in sigs) or 'none'}",
            f"Proposed target: {selected.get('target')}",
            f"Change hypothesis: {selected.get('summary') or 'inspect the linked trace and propose the smallest correction'}",
            "Keep the change scoped to this cause; do not edit other policy surfaces.",
        ]
        if weak:
            lines.append("Weak-turn evidence:")
            for row in weak[:5]:
                if isinstance(row, dict):
                    lines.append(
                        f"- turn_id={row.get('turn_id')!r} score={row.get('score')} "
                        f"finalized={row.get('finalized')} error={row.get('error')}"
                    )
        patch["text"] = "\n".join(lines)
        out[key] = patch

    out["risk_notes"] = [
        "Deterministic draft only; inspect the linked trace before treating this as a code change.",
        "Do not apply without independent review and paired runtime re-test.",
    ]
    out["verification_plan"] = [
        "bash scripts/company-os-agent-chat-meta-harness-smoke.sh",
        "Compare finalize_rate and score vs prior candidate on the same task set.",
    ]
    if "notes" not in out:
        out["notes"] = "Filled by mock LLM refiner (deterministic)."
    return out


def _extract_json_object(raw: str) -> dict[str, Any] | None:
    text = raw.strip()
    fence = re.search(r"```(?:json)?\s*([\s\S]*?)```", text, re.IGNORECASE)
    if fence:
        text = fence.group(1).strip()
    try:
        obj = json.loads(text)
    except json.JSONDecodeError:
        return None
    return obj if isinstance(obj, dict) else None


def _openrouter_complete(*, api_key: str, model: str, system: str, user: str) -> str:
    base = (os.environ.get("OPENROUTER_API_BASE") or "https://openrouter.ai/api/v1").rstrip("/")
    url = f"{base}/chat/completions"
    body = json.dumps(
        {
            "model": model,
            "temperature": 0.2,
            "max_tokens": 4096,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
        }
    ).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=body,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {api_key}",
            "HTTP-Referer": os.environ.get("OPENROUTER_HTTP_REFERER", "https://github.com/hyper-stigmergic-morphogenesisII"),
            "X-Title": "hsm-company-os-llm-refiner",
        },
    )
    with urllib.request.urlopen(req, timeout=120) as resp:
        payload = json.loads(resp.read().decode("utf-8"))
    choices = payload.get("choices") if isinstance(payload, dict) else None
    if not isinstance(choices, list) or not choices:
        raise RuntimeError("OpenRouter response missing choices")
    msg = choices[0].get("message") if isinstance(choices[0], dict) else None
    content = (msg or {}).get("content") if isinstance(msg, dict) else None
    if not isinstance(content, str) or not content.strip():
        raise RuntimeError("OpenRouter response missing message content")
    return content


def _filled_from_llm(base: dict[str, Any], turns_tail: str) -> dict[str, Any]:
    api_key = (os.environ.get("OPENROUTER_API_KEY") or os.environ.get("HSM_OPENROUTER_API_KEY") or "").strip()
    if not api_key:
        raise RuntimeError("OPENROUTER_API_KEY or HSM_OPENROUTER_API_KEY required for LLM mode")

    model = (os.environ.get("HSM_LLM_REFINER_MODEL") or DEFAULT_REFINER_MODEL).strip()
    system = "\n".join(
        [
            "You are an expert reliability engineer for a Company OS agent-chat harness.",
            "Return a single JSON object only (no markdown fences, no commentary).",
            f"The object MUST use schema {FILLED_SCHEMA!r}.",
            "apply_policy MUST be exactly: review_only.",
            "Exactly one patch may have op='suggest'; it must match the already-selected proposed_change surface and target.",
            "Keep every unselected patch at op='defer' with target=null and text=null. Never invent additional change surfaces.",
            "If proposed_change is no_action or targets an unsupported surface, keep all patches deferred.",
            'A suggested patch must have op: "suggest", target: <allowlisted path>, summary: string, text: string with a concrete, trace-grounded proposal.',
            "Targets must be exactly one of:",
            "  web/company-console/app/lib/agent-chat-prompt-policy.mjs",
            "  web/company-console/app/lib/agent-chat-detectors.ts",
            "  web/company-console/app/lib/operator-chat-timeouts.ts",
            "  GET /api/company/tasks/:task_id/llm-context",
            "  postgres:company_agents",
            "risk_notes: string array.",
            "verification_plan: non-empty string array of shell-level verification steps.",
            "If scenario_proposal is present, preserve its company, agent, case id, prompt, and source trace/run provenance. For each case, propose expected as a concise user-visible end state; add metadata.expected_tools as a list of required Company OS tool names and metadata.kpis as deterministic state assertions only when the supplied trace/KPI evidence supports them. Never treat an observed tool call as proof it was expected, and never invent record IDs, values, or state changes. When evidence is insufficient, leave the corresponding fields unset and list the precise missing facts in curation_required. Keep the scenario proposal review-only.",
            "Do not produce a runnable eval pack unless every scenario case has a non-empty expected end state, an expected_tools array (which may be empty), and at least one evidence-backed deterministic KPI. Remove a curation_required item only when its exact requirement is present and supported.",
            "Preserve candidate_dir, source_file, refiner_tick_turn, warmup_w, period_f, failure_signatures, weak_turns, paper, scope from the input delta unless unsafe to keep.",
        ]
    )
    user = json.dumps({"delta": base, "turns_jsonl_tail": turns_tail}, ensure_ascii=False)
    raw = _openrouter_complete(api_key=api_key, model=model, system=system, user=user)
    parsed = _extract_json_object(raw)
    if not parsed:
        raise RuntimeError(f"Model did not return parseable JSON: {raw[:800]!r}")
    merged = dict(base)
    merged.update(parsed)
    merged["schema"] = FILLED_SCHEMA
    merged["apply_policy"] = "review_only"
    return merged


def refine_delta(
    base: dict[str, Any],
    *,
    turns_tail: str,
    mock_llm: bool,
) -> dict[str, Any]:
    if mock_llm:
        return _filled_from_mock(base)
    return _filled_from_llm(base, turns_tail)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("delta_json", type=Path, help="Path to company_os_harness_delta_<n>.json")
    parser.add_argument(
        "--turns-jsonl",
        type=Path,
        default=None,
        help="Optional company_os_turns.jsonl (tail sent to LLM)",
    )
    parser.add_argument(
        "--turns-tail-lines",
        type=int,
        default=40,
        help="Max lines from turns JSONL tail for LLM context",
    )
    parser.add_argument(
        "--out",
        type=Path,
        default=None,
        help="Output path (default: sibling <stem>.filled.json)",
    )
    parser.add_argument(
        "--mock-llm",
        action="store_true",
        help="Deterministic fill (default if no OpenRouter key and --no-mock-default not set)",
    )
    parser.add_argument(
        "--no-mock-default",
        action="store_true",
        help="Require real LLM; fail if no API key (for explicit CI separation)",
    )
    args = parser.parse_args()

    delta_path = args.delta_json.resolve()
    try:
        base = read_json(delta_path)
        if not isinstance(base, dict):
            raise ValueError("delta must be a JSON object")
        turns_tail = ""
        if args.turns_jsonl:
            turns_tail = read_turns_tail(args.turns_jsonl.resolve(), args.turns_tail_lines)

        use_mock = args.mock_llm
        if not use_mock and not args.no_mock_default:
            key = (os.environ.get("OPENROUTER_API_KEY") or os.environ.get("HSM_OPENROUTER_API_KEY") or "").strip()
            if not key:
                use_mock = True

        filled = refine_delta(base, turns_tail=turns_tail, mock_llm=use_mock)
        errs = validate_filled_delta(filled)
        if errs:
            raise ValueError("validation failed:\n" + "\n".join(errs))

        out_path = args.out.resolve() if args.out else delta_path.with_suffix("").with_name(delta_path.stem + ".filled.json")
        if out_path.exists() or out_path.is_symlink():
            raise ValueError(f"output already exists; refusing to overwrite review artifact: {out_path}")
        out_path.write_text(json.dumps(filled, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace")[:2000]
        print(f"company_os_llm_refiner: HTTP {exc.code}: {detail}", file=sys.stderr)
        return 1
    except Exception as exc:
        print(f"company_os_llm_refiner: {exc}", file=sys.stderr)
        return 1

    print(out_path)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
