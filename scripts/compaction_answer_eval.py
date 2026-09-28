#!/usr/bin/env python3
"""Answer-quality pass over opt-in hsm-compaction-window-bench JSONL cases.

Uses the configured OpenRouter, OpenAI-compatible, or Ollama chat endpoint.
The benchmark exports identical questions under each compaction arm; this
runner asks a real model and reports strict answer scores, latency, and usage.
It never prints credentials or provider error bodies.
"""

from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import json
import os
from pathlib import Path
import re
import statistics
import time
from urllib import error, request


def configured_env() -> dict[str, str]:
    values = dict(os.environ)
    for filename in (".env", ".env.local"):
        path = Path(filename)
        if not path.is_file():
            continue
        for line in path.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if not line or line.startswith("#") or "=" not in line:
                continue
            key, value = line.split("=", 1)
            key = key.strip()
            if key not in values:
                values[key] = value.strip().strip('"\'')
    return values


def provider_config(values: dict[str, str], model_override: str | None) -> tuple[str, str, str, str]:
    model = (model_override or values.get("HSM_AGENT_CHAT_MODEL") or values.get("DEFAULT_LLM_MODEL")
             or values.get("CLOUD_MODEL_ID") or values.get("OPENAI_MODEL") or values.get("OLLAMA_MODEL"))
    if values.get("OPENROUTER_API_KEY"):
        if not model:
            raise ValueError("Set HSM_AGENT_CHAT_MODEL or --model for the configured OpenRouter provider")
        # Native OpenRouter ids include `openrouter/free`; only remove a
        # provider wrapper from `openrouter/openai/...` style ids.
        if model.startswith("openrouter/") and "/" in model[len("openrouter/"):]:
            model = model[len("openrouter/"):]
        return ("openrouter", values.get("OPENROUTER_API_BASE") or values.get("OPENROUTER_BASE_URL") or "https://openrouter.ai/api/v1", model, values["OPENROUTER_API_KEY"])
    if values.get("OPENAI_API_KEY"):
        if not model:
            raise ValueError("Set OPENAI_MODEL or --model for the configured OpenAI provider")
        return ("openai", values.get("OPENAI_BASE_URL", "https://api.openai.com/v1"), model.removeprefix("openai/"), values["OPENAI_API_KEY"])
    if values.get("OLLAMA_URL"):
        if not model:
            raise ValueError("Set OLLAMA_MODEL or --model for the configured Ollama provider")
        return ("ollama", values["OLLAMA_URL"].rstrip("/") + "/v1", model.removeprefix("ollama/"), "")
    raise ValueError("No configured chat provider: set OPENROUTER_API_KEY, OPENAI_API_KEY, or OLLAMA_URL")


def tokens(text: object) -> list[str]:
    return re.findall(r"\w+", str(text).casefold(), flags=re.UNICODE)


def answer_scores(answer: str, reference: object) -> dict[str, float | bool]:
    expected = tokens(reference)
    actual = tokens(answer)
    exact = actual == expected
    overlap = sum((Counter(actual) & Counter(expected)).values())
    precision = overlap / len(actual) if actual else 0.0
    recall = overlap / len(expected) if expected else 0.0
    f1 = 2 * precision * recall / (precision + recall) if precision + recall else 0.0
    # Containment is useful for short factual answers but is reported apart
    # from exact match: verbose hallucinated answers can otherwise look right.
    contained = bool(expected) and any(actual[i : i + len(expected)] == expected for i in range(len(actual) - len(expected) + 1))
    return {"exact_match": exact, "token_f1": f1, "answer_contained": contained}


def read_cases(path: Path, gate: str, window: int, arms: set[str], limit: int | None) -> list[dict]:
    cases: list[dict] = []
    questions: set[str] = set()
    seen: set[tuple[str, str, str]] = set()
    with path.open(encoding="utf-8") as stream:
        for line in stream:
            case = json.loads(line)
            if case["gate"] != gate or case["window"] != window or case["arm"] not in arms:
                continue
            question_id = case["question_id"]
            if limit is not None and question_id not in questions and len(questions) >= limit:
                continue
            key = (case.get("lane", "unspecified"), question_id, case["arm"])
            if key in seen:
                raise ValueError(f"duplicate answer case for {key}")
            seen.add(key)
            questions.add(question_id)
            cases.append(case)
    by_question = defaultdict(set)
    for case in cases:
        by_question[(case.get("lane", "unspecified"), case["question_id"])].add(case["arm"])
    incomplete = [question for question, present in by_question.items() if present != arms]
    if incomplete:
        raise ValueError(f"missing matched arms for {len(incomplete)} question(s)")
    if not cases:
        raise ValueError("no answer cases matched the selected gate, window, and arms")
    return cases


def ask(case: dict, provider: tuple[str, str, str, str], timeout: float) -> tuple[str, dict, float, str | None]:
    provider_name, base_url, model, api_key = provider
    if case.get("question_type") == "single-session-preference":
        instruction = "Answer the user's question using the conversation history. Tailor the response to the user's stated preferences and circumstances. If the history provides no relevant personal information, say 'I don't know'."
    else:
        instruction = "Answer the question using only the conversation history. Give the direct answer without unrelated explanation. If the history does not support an answer, say 'I don't know'."
    payload = {
        "model": model,
        "temperature": 0,
        "messages": [
            {"role": "system", "content": instruction},
            {"role": "user", "content": "Conversation history:\n" + case["context"] + "\nFinal question: " + case["question"]},
        ],
    }
    headers = {"Content-Type": "application/json"}
    if api_key:
        headers["Authorization"] = "Bearer " + api_key
    if provider_name == "openrouter":
        headers["HTTP-Referer"] = "https://github.com/hyper-stigmergic-morphogenesisII"
        headers["X-Title"] = "Company OS compaction answer evaluation"
    req = request.Request(base_url.rstrip("/") + "/chat/completions", data=json.dumps(payload).encode(), headers=headers, method="POST")
    for attempt in range(3):
        start = time.monotonic()
        try:
            with request.urlopen(req, timeout=timeout) as response:
                result = json.load(response)
        except error.HTTPError as exc:
            if exc.code not in {429, 500, 502, 503, 504} or attempt == 2:
                raise RuntimeError(f"provider HTTP {exc.code}") from None
            time.sleep(2 ** attempt)
            continue
        elapsed = time.monotonic() - start
        choices = result.get("choices") if isinstance(result, dict) else None
        if not isinstance(choices, list) or not choices:
            if attempt == 2:
                raise RuntimeError("provider response had no choices after three attempts")
            time.sleep(2 ** attempt)
            continue
        answer = choices[0].get("message", {}).get("content")
        if not isinstance(answer, str):
            raise ValueError("provider returned no text answer")
        return answer, result.get("usage") or {}, elapsed, result.get("model")
    raise AssertionError("provider retry loop exhausted")


def summarize(rows: list[dict], provider: tuple[str, str, str, str], gate: str, window: int) -> dict:
    def arm_summary(subset: list[dict]) -> dict:
        groups = defaultdict(list)
        for row in subset:
            groups[row["arm"]].append(row)
        result = {}
        for arm, group in sorted(groups.items()):
            result[arm] = {
            "questions": len(group),
            "exact_match": statistics.mean(row["exact_match"] for row in group),
            "token_f1": statistics.mean(row["token_f1"] for row in group),
            "answer_contained": statistics.mean(row["answer_contained"] for row in group),
            "mean_latency_s": statistics.mean(row["latency_s"] for row in group),
            "mean_context_estimated_tokens": statistics.mean(row["tokens_final"] for row in group),
            "reported_prompt_tokens": sum(row["usage"].get("prompt_tokens", 0) for row in group),
            "reported_completion_tokens": sum(row["usage"].get("completion_tokens", 0) for row in group),
            "resolved_models": sorted({row["resolved_model"] for row in group if row.get("resolved_model")}),
            }
        return result

    lanes = sorted({row["lane"] for row in rows})
    question_types = sorted({row["question_type"] for row in rows})
    paired = []
    by_question = defaultdict(dict)
    for row in rows:
        by_question[(row["lane"], row["question_id"])][row["arm"]] = row
    for (lane, question_id), arms in by_question.items():
        if "summarize_sinks" in arms and "evict_sinks" in arms:
            paired.append({
                "lane": lane,
                "question_id": question_id,
                "evict_minus_summary_exact": int(arms["evict_sinks"]["exact_match"]) - int(arms["summarize_sinks"]["exact_match"]),
                "evict_minus_summary_f1": arms["evict_sinks"]["token_f1"] - arms["summarize_sinks"]["token_f1"],
                "same_resolved_model": bool(arms["evict_sinks"].get("resolved_model")) and arms["evict_sinks"].get("resolved_model") == arms["summarize_sinks"].get("resolved_model"),
            })
    return {
        "schema_version": "hsm.compaction_answer_eval.v1",
        "provider": provider[0], "model": provider[2], "gate": gate, "window": window,
        "summary_providers": sorted({row.get("summary_provider", "unknown") for row in rows}),
        "answer_prompt": "longmemeval_task_aware_v2",
        "scoring": "normalized strict exact match, token F1, and answer containment; no LLM judge",
        "arms": arm_summary(rows),
        "by_lane": {lane: arm_summary([row for row in rows if row["lane"] == lane]) for lane in lanes},
        "by_question_type": {kind: arm_summary([row for row in rows if row["question_type"] == kind]) for kind in question_types},
        "paired_evict_minus_summary": {
            "questions": len(paired),
            "mean_exact": statistics.mean(row["evict_minus_summary_exact"] for row in paired) if paired else None,
            "mean_f1": statistics.mean(row["evict_minus_summary_f1"] for row in paired) if paired else None,
            "same_resolved_model_questions": sum(row["same_resolved_model"] for row in paired),
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cases", type=Path, help="JSONL from hsm-compaction-window-bench --answer-cases-output")
    parser.add_argument("--output", type=Path, required=True, help="Private JSON artifact with answers and aggregate scores")
    parser.add_argument("--gate", default="lcm")
    parser.add_argument("--window", type=int, default=2)
    parser.add_argument("--arms", default="summarize_sinks,evict_sinks")
    parser.add_argument("--limit", type=int, default=None, help="Maximum matched questions; default all")
    parser.add_argument("--model", help="Override the configured model")
    parser.add_argument("--timeout", type=float, default=120)
    parser.add_argument("--dry-run", action="store_true", help="Validate cases and provider config without calling the model")
    args = parser.parse_args()
    arms = {arm.strip() for arm in args.arms.split(",") if arm.strip()}
    if not arms:
        parser.error("--arms must name at least one arm")
    try:
        cases = read_cases(args.cases, args.gate, args.window, arms, args.limit)
        provider = provider_config(configured_env(), args.model)
        if args.dry_run:
            print(f"Ready: {len(cases)} matched cases, provider={provider[0]}, model={provider[2]}")
            return 0
        checkpoint = args.output.with_suffix(args.output.suffix + ".partial.jsonl")
        rows = []
        if checkpoint.exists():
            rows = [json.loads(line) for line in checkpoint.read_text(encoding="utf-8").splitlines() if line]
            expected_keys = [(case.get("lane", "unspecified"), case["question_id"], case["arm"]) for case in cases]
            actual_keys = [(row["lane"], row["question_id"], row["arm"]) for row in rows]
            if actual_keys != expected_keys[:len(rows)]:
                raise ValueError("partial checkpoint does not match selected cases")
        for index, case in enumerate(cases, 1):
            if index <= len(rows):
                continue
            answer, usage, latency, resolved_model = ask(case, provider, args.timeout)
            row = {key: case[key] for key in ("gate", "arm", "window", "question_id", "question_type", "reference", "tokens_final", "installs", "refusals")}
            row["lane"] = case.get("lane", "unspecified")
            row["summary_provider"] = case.get("summary_provider", "unknown")
            row.update({"answer": answer, "latency_s": latency, "usage": usage, "resolved_model": resolved_model})
            row.update(answer_scores(answer, case["reference"]))
            rows.append(row)
            descriptor = os.open(checkpoint, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
            with os.fdopen(descriptor, "w", encoding="utf-8") as partial:
                partial.write(json.dumps(row, ensure_ascii=False) + "\n")
            print(f"answered {index}/{len(cases)}", flush=True)
        report = summarize(rows, provider, args.gate, args.window)
        report["rows"] = rows
        args.output.parent.mkdir(parents=True, exist_ok=True)
        descriptor = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        with os.fdopen(descriptor, "w", encoding="utf-8") as output:
            output.write(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
        checkpoint.unlink(missing_ok=True)
        print(json.dumps(report["arms"], indent=2))
        return 0
    except (OSError, ValueError, KeyError, RuntimeError, json.JSONDecodeError) as exc:
        parser.exit(1, f"compaction answer eval: {exc}\n")


if __name__ == "__main__":
    raise SystemExit(main())
