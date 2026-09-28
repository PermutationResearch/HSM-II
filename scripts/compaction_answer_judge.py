#!/usr/bin/env python3
"""Judge LongMemEval answer reports with its task-specific correctness rubric.

The rubric follows external/LongMemEval/src/evaluation/evaluate_qa.py. This
runner uses the configured OpenAI-compatible provider, saves only private
answer-level judgments, and emits aggregate counts separately. A judge model
may disagree with a human, so its labels are evidence, not ground truth.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import time
from urllib import error, request

from compaction_answer_eval import configured_env, provider_config


def prompt(question_type: str, question: str, reference: object, answer: str, abstention: bool) -> str:
    if abstention:
        rule = "Mark YES if the response correctly identifies the question as unanswerable from the history."
    elif question_type == "single-session-preference":
        rule = "The reference is a rubric, not required wording. Mark YES if the response correctly uses relevant personal information; it need not mention every rubric point."
    elif question_type == "knowledge-update":
        rule = "Mark YES if the response gives the updated answer, even if it also mentions an older value."
    elif question_type == "temporal-reasoning":
        rule = "Mark YES for an equivalent answer. Accept a one-unit difference only for a requested day, week, or month count."
    else:
        rule = "Mark YES for an equivalent answer or all required intermediate steps. A partial answer is NO."
    return (
        "Judge the candidate answer to this LongMemEval question. Return YES or NO only.\n"
        f"Rule: {rule}\nQuestion: {question}\nReference or rubric: {reference}\n"
        f"Candidate answer: {answer}\nCorrect?"
    )


def judge_once(base_url: str, key: str, model: str, text: str, timeout: float) -> tuple[bool, str]:
    payload = {"model": model, "temperature": 0, "max_tokens": 256,
               "messages": [{"role": "user", "content": text}]}
    req = request.Request(base_url.rstrip("/") + "/chat/completions",
                          data=json.dumps(payload).encode(),
                          headers={"Content-Type": "application/json", "Authorization": "Bearer " + key},
                          method="POST")
    for attempt in range(5):
        try:
            with request.urlopen(req, timeout=timeout) as response:
                result = json.load(response)
        except error.HTTPError as exc:
            if exc.code not in {429, 500, 502, 503, 504} or attempt == 4:
                raise RuntimeError(f"judge provider HTTP {exc.code}") from None
            time.sleep(min(2 ** attempt, 8))
            continue
        choices = result.get("choices") if isinstance(result, dict) else None
        if not isinstance(choices, list) or not choices:
            if attempt == 4:
                error_value = result.get("error") if isinstance(result, dict) else None
                code = error_value.get("code") if isinstance(error_value, dict) else None
                raise RuntimeError(f"judge provider returned no choices (code={code})")
            time.sleep(min(2 ** attempt, 8))
            continue
        value = str(choices[0].get("message", {}).get("content") or "").strip().casefold()
        if value.startswith("yes"):
            return True, str(result.get("model") or "")
        if value.startswith("no"):
            return False, str(result.get("model") or "")
        if attempt == 4:
            raise RuntimeError("judge did not return YES or NO")
        time.sleep(min(2 ** attempt, 8))
    raise AssertionError("judge retry loop exhausted")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, nargs="+")
    parser.add_argument("--oracle", type=Path, default=Path("external/LongMemEval/data/longmemeval_oracle.json"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--model", help="configured provider model override for the judge")
    parser.add_argument("--timeout", type=float, default=120)
    args = parser.parse_args()
    by_id = {item["question_id"]: item for item in json.loads(args.oracle.read_text())}
    rows = [row for path in args.reports for row in json.loads(path.read_text())["rows"]]
    provider_name, base_url, model, key = provider_config(configured_env(), args.model)
    if provider_name not in {"openrouter", "openai"} or not key:
        parser.error("configured hosted provider credential is required")
    checkpoint = args.output.with_suffix(args.output.suffix + ".partial.jsonl")
    judgments = [json.loads(line) for line in checkpoint.read_text().splitlines() if line] if checkpoint.exists() else []
    expected = [(row["question_id"], row["arm"]) for row in rows]
    actual = [(row["question_id"], row["arm"]) for row in judgments]
    if actual != expected[:len(judgments)]:
        parser.error("partial checkpoint does not match input reports")
    for index, row in enumerate(rows, 1):
        if index <= len(judgments):
            continue
        item = by_id[row["question_id"]]
        verdict, resolved_model = judge_once(base_url, key, model,
            prompt(item["question_type"], item["question"], item["answer"], row["answer"],
                   "_abs" in row["question_id"]), args.timeout)
        judgment = {"question_id": row["question_id"], "question_type": item["question_type"],
                    "arm": row["arm"], "correct": verdict, "resolved_model": resolved_model}
        judgments.append(judgment)
        descriptor = os.open(checkpoint, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(descriptor, "w") as output:
            output.write(json.dumps(judgment) + "\n")
        print(f"judged {index}/{len(rows)}", flush=True)
    summary = {arm: {"questions": sum(j["arm"] == arm for j in judgments),
                     "correct": sum(j["arm"] == arm and j["correct"] for j in judgments)}
               for arm in sorted({j["arm"] for j in judgments})}
    report = {"schema_version": "hsm.compaction_answer_judge.v1", "provider": provider_name,
              "requested_model": model, "resolved_models": sorted({j["resolved_model"] for j in judgments}),
              "rubric": "LongMemEval task-specific equivalent-answer rules", "summary": summary,
              "judgments": judgments}
    descriptor = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, "w") as output:
        json.dump(report, output, indent=2)
        output.write("\n")
    checkpoint.unlink(missing_ok=True)
    print(json.dumps(summary))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
