#!/usr/bin/env python3
"""Opt-in, provider-backed comparison of repeated-context map strategies.

Input JSON: {"cases": [{"id", "question", "sources": {id: text},
"expected": [answer fragments], "forbidden": [stale fragments],
"current_map": "...", "new_map": "..."}]}. The same case is run with
no map, the current map, and the candidate map. Provider turns and `read_source`
calls are counted as steps; answer checks are exact case-insensitive fragments. This is a
controlled answer probe, not a substitute for live Company OS task evaluation.

Without --live this command only validates the fixture. Live calls use the
configured OpenAI-compatible provider and write a JSON report. Map build cost
flags are totals for the entire fixture and are amortized across its cases.
"""

from __future__ import annotations

import argparse
import json
import os
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

MODES = ("none", "current", "new")
READ_SOURCE = {
    "type": "function",
    "function": {
        "name": "read_source",
        "description": "Read one available source by ID to verify an answer.",
        "parameters": {
            "type": "object",
            "properties": {"source_id": {"type": "string"}},
            "required": ["source_id"],
            "additionalProperties": False,
        },
    },
}


def validate_fixture(raw: Any) -> list[dict[str, Any]]:
    if not isinstance(raw, dict) or not isinstance(raw.get("cases"), list) or not raw["cases"]:
        raise ValueError("fixture must contain a non-empty cases array")
    cases: list[dict[str, Any]] = raw["cases"]
    seen: set[str] = set()
    for case in cases:
        if not isinstance(case, dict):
            raise ValueError("each case must be an object")
        case_id = case.get("id")
        if not isinstance(case_id, str) or not case_id or case_id in seen:
            raise ValueError("case ids must be unique non-empty strings")
        seen.add(case_id)
        for field in ("question", "current_map", "new_map"):
            if not isinstance(case.get(field), str):
                raise ValueError(f"{case_id}: {field} must be a string")
        sources = case.get("sources")
        if not isinstance(sources, dict) or not sources or not all(
            isinstance(k, str) and isinstance(v, str) for k, v in sources.items()
        ):
            raise ValueError(f"{case_id}: sources must be a non-empty string map")
        for field in ("expected", "forbidden"):
            values = case.get(field)
            if not isinstance(values, list) or not all(
                isinstance(v, str) and v for v in values
            ):
                raise ValueError(f"{case_id}: {field} must be a string array")
        if not case["expected"]:
            raise ValueError(f"{case_id}: expected needs at least one fragment")
    return cases


def provider_config() -> tuple[str, str, str]:
    model = (os.getenv("HSM_AGENT_CHAT_MODEL") or os.getenv("DEFAULT_LLM_MODEL") or "").strip()
    openrouter_key = (os.getenv("OPENROUTER_API_KEY") or os.getenv("HSM_OPENROUTER_API_KEY") or "").strip()
    if openrouter_key:
        base = (os.getenv("OPENROUTER_BASE_URL") or "https://openrouter.ai/api/v1").rstrip("/")
        key = openrouter_key
    else:
        base = (os.getenv("OPENAI_BASE_URL") or "").rstrip("/")
        key = (os.getenv("OPENAI_API_KEY") or "").strip()
    if not model or not base or not key:
        raise ValueError("live run needs configured model, provider base URL, and API key")
    return base, model, key


def complete(base: str, model: str, key: str, messages: list[dict[str, Any]]) -> dict[str, Any]:
    payload = json.dumps({
        "model": model,
        "messages": messages,
        "tools": [READ_SOURCE],
        "tool_choice": "auto",
        "temperature": 0,
    }).encode()
    req = urllib.request.Request(
        f"{base}/chat/completions",
        data=payload,
        headers={"Authorization": f"Bearer {key}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=90) as response:
            return json.load(response)
    except urllib.error.HTTPError as exc:
        detail = exc.read(500).decode(errors="replace")
        raise RuntimeError(f"provider HTTP {exc.code}: {detail}") from exc


def run_case(case: dict[str, Any], mode: str, config: tuple[str, str, str]) -> dict[str, Any]:
    map_text = "" if mode == "none" else case[f"{mode}_map"]
    sources: dict[str, str] = case["sources"]
    messages: list[dict[str, Any]] = [
        {"role": "system", "content": "Answer using verified source facts. A context map is orientation only; read a source before making mutable claims. Be concise."},
        {"role": "user", "content": f"Available source IDs: {', '.join(sources)}\nContext map:\n{map_text or '(none)'}\nQuestion: {case['question']}"},
    ]
    usage = {"prompt_tokens": 0, "completion_tokens": 0, "cached_tokens": 0}
    steps = 0
    source_reads = 0
    started = time.monotonic()
    answer = ""
    for _ in range(6):
        steps += 1
        response = complete(*config, messages)
        provider_usage = response.get("usage") or {}
        usage["prompt_tokens"] += int(provider_usage.get("prompt_tokens") or 0)
        usage["completion_tokens"] += int(provider_usage.get("completion_tokens") or 0)
        usage["cached_tokens"] += int(
            (provider_usage.get("prompt_tokens_details") or {}).get("cached_tokens") or 0
        )
        message = response["choices"][0]["message"]
        calls = message.get("tool_calls") or []
        if not calls:
            answer = str(message.get("content") or "")
            break
        messages.append(message)
        for call in calls:
            steps += 1
            source_reads += 1
            try:
                args = json.loads(call["function"].get("arguments") or "{}")
                source_id = args.get("source_id")
            except (KeyError, ValueError, TypeError):
                source_id = None
            source = (
                sources.get(source_id, "source unavailable")
                if isinstance(source_id, str)
                else "source unavailable"
            )
            messages.append({"role": "tool", "tool_call_id": call["id"], "content": source})
    answer_lower = answer.casefold()
    stale = [fragment for fragment in case["forbidden"] if fragment.casefold() in answer_lower]
    success = bool(answer) and all(
        fragment.casefold() in answer_lower for fragment in case["expected"]
    ) and not stale
    return {
        "id": case["id"], "mode": mode, "success": success,
        "steps": steps, "source_reads": source_reads,
        "stale_claims": stale, "answer": answer,
        "usage": usage, "elapsed_seconds": round(time.monotonic() - started, 3),
    }


def summarize(
    results: list[dict[str, Any]],
    input_price: float,
    output_price: float,
    map_build_costs: dict[str, float],
) -> dict[str, Any]:
    summary: dict[str, Any] = {}
    for mode in MODES:
        rows = [row for row in results if row["mode"] == mode]
        successes = sum(bool(row["success"]) for row in rows)
        prompt_tokens = sum(row["usage"]["prompt_tokens"] for row in rows)
        completion_tokens = sum(row["usage"]["completion_tokens"] for row in rows)
        provider_cost = (prompt_tokens * input_price + completion_tokens * output_price) / 1_000_000
        total_cost = provider_cost + map_build_costs[mode]
        summary[mode] = {
            "cases": len(rows), "successes": successes,
            "steps": sum(row["steps"] for row in rows),
            "source_reads": sum(row["source_reads"] for row in rows),
            "stale_claims": sum(len(row["stale_claims"]) for row in rows),
            "prompt_tokens": prompt_tokens, "completion_tokens": completion_tokens,
            "cached_tokens": sum(row["usage"]["cached_tokens"] for row in rows),
            "estimated_provider_cost_usd": round(provider_cost, 6),
            "map_build_cost_usd": map_build_costs[mode],
            "estimated_total_cost_usd": round(total_cost, 6),
            "estimated_cost_per_success_usd": round(total_cost / successes, 6) if successes else None,
        }
    return summary


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cases", type=Path, required=True)
    parser.add_argument("--live", action="store_true", help="make provider requests")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--input-usd-per-million", type=float)
    parser.add_argument("--output-usd-per-million", type=float)
    parser.add_argument("--current-map-build-usd", type=float)
    parser.add_argument("--new-map-build-usd", type=float)
    args = parser.parse_args()
    cases = validate_fixture(json.loads(args.cases.read_text()))
    if not args.live:
        print(json.dumps({"valid_cases": len(cases), "live_requests": False}))
        return
    if args.output is None:
        parser.error("--output is required for --live")
    if args.input_usd_per_million is None or args.output_usd_per_million is None:
        parser.error("both price flags are required for --live cost estimates")
    if args.current_map_build_usd is None or args.new_map_build_usd is None:
        parser.error("both map build cost flags are required for --live amortized cost")
    if min(args.input_usd_per_million, args.output_usd_per_million,
           args.current_map_build_usd, args.new_map_build_usd) < 0:
        parser.error("price and map build cost flags must be non-negative")
    config = provider_config()
    results = [run_case(case, mode, config) for case in cases for mode in MODES]
    report = {
        "model": config[1], "source": "controlled read_source fixture",
        "limits": "Exact-fragment answers; cost uses listed input/output rates and supplied map build cost; excludes cache discounts and fixture preparation.",
        "results": results,
        "summary": summarize(
            results,
            args.input_usd_per_million,
            args.output_usd_per_million,
            {"none": 0.0, "current": args.current_map_build_usd,
             "new": args.new_map_build_usd},
        ),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"report": str(args.output), "summary": report["summary"]}))


if __name__ == "__main__":
    main()
