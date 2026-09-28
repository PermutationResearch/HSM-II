#!/usr/bin/env python3
"""Opt-in, synthetic repeated-request probe for a configured Chat Completions provider.

Only generated filler text is sent. No Company OS context, transcript, or file
content is included. The output contains usage and timing counters, not replies.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import time
import urllib.request
from pathlib import Path


def configured(name: str, env_file: Path) -> str | None:
    if value := os.environ.get(name):
        return value
    if not env_file.exists():
        return None
    for line in env_file.read_text().splitlines():
        line = line.strip().removeprefix("export ")
        if line.startswith(name + "="):
            return line.split("=", 1)[1].strip().strip("\"'") or None
    return None


def request_body(model: str, policy: str, question: str) -> dict:
    # Long, deliberately meaningless common prefix clears typical provider
    # minimum cache thresholds without exporting company or benchmark data.
    filler = "cache probe alpha beta gamma delta. " * 350
    return {
        "model": model,
        "messages": [
            {"role": "system", "content": policy + "\n" + filler},
            {"role": "user", "content": question},
        ],
        "tools": [{"type": "function", "function": {
            "name": "probe_noop", "description": "Unused cache identity probe tool",
            "parameters": {"type": "object", "properties": {"value": {"type": "string"}}},
        }}],
        "stream": True,
        "stream_options": {"include_usage": True},
        "max_tokens": 8,
    }


def prefix_digest(body: dict, route: str) -> str:
    prefix = {key: value for key, value in body.items() if key not in {"messages", "input", "stream", "stream_options"}}
    prefix.update({"schema": "hsm.model_cache_prefix.v1", "route": route, "company_id": None})
    prefix["messages"] = [message for message in body["messages"] if message.get("role") in {"system", "developer"}]
    return "sha256:" + hashlib.sha256(json.dumps(prefix, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def parse_usage(usage: dict) -> dict:
    details = usage.get("prompt_tokens_details") or {}
    return {
        "input_tokens": usage.get("prompt_tokens"),
        "output_tokens": usage.get("completion_tokens"),
        "cache_hit_tokens": details.get("cached_tokens", usage.get("prompt_cache_hit_tokens")),
        "cache_miss_tokens": usage.get("prompt_cache_miss_tokens"),
        "reported_cost_usd": usage.get("cost", usage.get("cost_usd")),
    }


def call(base_url: str, key: str, body: dict) -> dict:
    endpoint = base_url.rstrip("/") + "/chat/completions"
    request = urllib.request.Request(
        endpoint,
        data=json.dumps(body, separators=(",", ":")).encode(),
        headers={"Authorization": "Bearer " + key, "Content-Type": "application/json", "Accept": "text/event-stream"},
        method="POST",
    )
    started = time.monotonic()
    first_token_ms = None
    usage = {}
    reported_model = None
    with urllib.request.urlopen(request, timeout=60) as response:
        for raw in response:
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data: ") or line == "data: [DONE]":
                continue
            event = json.loads(line[6:])
            if event.get("error"):
                error = event["error"]
                if isinstance(error, dict):
                    raise RuntimeError(f"provider stream error {error.get('code')}: {error.get('message')}")
                raise RuntimeError("provider returned an error in its stream")
            if event.get("model"):
                reported_model = event["model"]
            if first_token_ms is None and any(any(choice.get("delta", {}).get(field) for field in ("content", "tool_calls", "reasoning", "reasoning_content")) for choice in event.get("choices", [])):
                first_token_ms = round((time.monotonic() - started) * 1000)
            if isinstance(event.get("usage"), dict):
                usage = event["usage"]
    return {**parse_usage(usage), "reported_model": reported_model, "time_to_first_token_ms": first_token_ms, "total_latency_ms": round((time.monotonic() - started) * 1000)}


def cost_comparison(calls: list[dict], prefixes: list[str]) -> dict:
    cold, warm = calls[:2]
    same_model = cold["reported_model"] is not None and cold["reported_model"] == warm["reported_model"]
    token_counts = [cold["input_tokens"], warm["input_tokens"], cold["output_tokens"], warm["output_tokens"]]
    comparable = (same_model and prefixes[0] == prefixes[1]
                  and all(count is not None for count in token_counts)
                  and cold["input_tokens"] == warm["input_tokens"]
                  and cold["output_tokens"] == warm["output_tokens"])
    cost_delta = None
    cost_ratio = None
    if comparable and cold["reported_cost_usd"] is not None and warm["reported_cost_usd"] is not None:
        cold_cost = float(cold["reported_cost_usd"])
        warm_cost = float(warm["reported_cost_usd"])
        cost_delta = round(cold_cost - warm_cost, 10)
        cost_ratio = round((cold_cost - warm_cost) / cold_cost, 6) if cold_cost > 0 else None
    return {
        "same_underlying_model_for_repeated_prefix": same_model,
        "comparable_usage_for_cost_delta": comparable,
        "observed_reported_cost_delta_usd": cost_delta,
        "observed_reported_cost_reduction_ratio": cost_ratio,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--env-file", type=Path, default=Path(".env"))
    parser.add_argument("--model", help="override the configured model, for a pinned route")
    parser.add_argument("--output", type=Path, help="write a credential-free JSON measurement artifact")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--require-hit", action="store_true", help="fail when the repeated call reports no cached tokens")
    args = parser.parse_args()
    model = args.model or configured("DEFAULT_LLM_MODEL", args.env_file) or configured("CLOUD_MODEL_ID", args.env_file)
    base_url = configured("OPENROUTER_API_BASE", args.env_file) or configured("OPENAI_BASE_URL", args.env_file)
    key = configured("OPENROUTER_API_KEY", args.env_file) or configured("OPENAI_API_KEY", args.env_file)
    if not model or not base_url:
        parser.error("configured model and provider base URL are required")
    bodies = [
        request_body(model, "Return the word OK.", "Reply OK for probe 1."),
        request_body(model, "Return the word OK.", "Reply OK for probe 2."),
        request_body(model, "Return the word DONE.", "Reply DONE for probe 3."),
    ]
    prefixes = [prefix_digest(body, base_url) for body in bodies]
    assert prefixes[0] == prefixes[1] and prefixes[1] != prefixes[2]
    if args.dry_run:
        print(json.dumps({"mode": "dry_run", "model": model, "prefix_digests": prefixes, "request_count": 3}))
        return 0
    if not key:
        parser.error("configured provider key is required for live mode")
    calls = [call(base_url, key, body) for body in bodies]
    report = {
        "mode": "live", "model": model, "prefix_digests": prefixes, "calls": calls,
        **cost_comparison(calls, prefixes),
        "cache_hit_observed": (calls[1]["cache_hit_tokens"] or 0) > 0,
    }
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report))
    if args.require_hit and not (calls[1]["cache_hit_tokens"] or 0) > 0:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
