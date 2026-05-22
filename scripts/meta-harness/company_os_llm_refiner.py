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

_DEFAULT_PATCH_SEED: dict[str, dict[str, str | None]] = {
    "prompt_policy_patch": {
        "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
        "summary": "Adjust operator/worker prompt policy after evidence from weak turns.",
    },
    "skill_dispatch_patch": {
        "target": "web/company-console/app/lib/agent-chat-detectors.ts",
        "summary": "Refine skill dispatch or force-worker criteria when tool/no-tool faults repeat.",
    },
    "runtime_guard_patch": {
        "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
        "summary": "Tune observation waits or loop guards when finalize/pending faults repeat.",
    },
    "memory_policy_patch": {
        "target": "GET /api/company/tasks/:task_id/llm-context",
        "summary": "Tune llm-context assembly or retrieval when memory-lane turns are weak.",
    },
    "sub_agent_patch": {
        "target": "postgres:company_agents",
        "summary": "Review agent rows / spawn policy when routing or depth signatures appear.",
    },
}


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

    for key in PATCH_KEYS:
        seed = _DEFAULT_PATCH_SEED.get(key, {})
        patch = dict(out[key]) if isinstance(out.get(key), dict) else {}
        if not patch.get("target") and seed.get("target"):
            patch["target"] = seed["target"]
        if not str(patch.get("summary") or "").strip() and seed.get("summary"):
            patch["summary"] = str(seed["summary"])
        patch.setdefault("op", "suggest")
        summary = str(patch.get("summary") or "").strip() or f"Review {key}."
        patch["summary"] = summary
        lines = [
            "[mock-llm] Proposed refinement from harness signatures:",
            *[f"- {s}" for s in sigs[:12]],
        ]
        if weak:
            lines.append("Weak-turn sample (ids/scores):")
            for row in weak[:5]:
                if isinstance(row, dict):
                    lines.append(
                        f"- turn_id={row.get('turn_id')!r} score={row.get('score')} "
                        f"finalized={row.get('finalized')} error={row.get('error')}"
                    )
        patch["text"] = "\n".join(lines)
        out[key] = patch

    out["risk_notes"] = [
        "Mock fill only: replace with LLM output before treating as a real proposal.",
        "Do not apply without human review and meta-harness re-test.",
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
            "Each patch (prompt_policy_patch, skill_dispatch_patch, runtime_guard_patch, memory_policy_patch, sub_agent_patch) must have:",
            '  op: "suggest", target: <allowlisted path>, summary: string, text: string with concrete proposal.',
            "Targets must be exactly one of:",
            "  web/company-console/app/lib/agent-chat-prompt-policy.mjs",
            "  web/company-console/app/lib/agent-chat-detectors.ts",
            "  web/company-console/app/lib/operator-chat-timeouts.ts",
            "  GET /api/company/tasks/:task_id/llm-context",
            "  postgres:company_agents",
            "risk_notes: string array.",
            "verification_plan: non-empty string array of shell-level verification steps.",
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
