#!/usr/bin/env python3
"""Turn an SDK EvalExperiment proposal into a runnable, reviewable eval pack.

The output is a draft artifact. It does not write Company OS state or activate
runtime behavior. Each generated case is semantically graded; case metadata may
also supply deterministic KPI assertions that run before the judge.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import sys
import tempfile
from pathlib import Path
from typing import Any

import yaml

VALID_SCORERS = {
    "task_state",
    "memory_grounding",
    "tool_sequence",
    "stigmergic",
    "answer_keywords",
    "composite",
    "robustness_ambiguous",
    "robustness_out_of_scope",
    "robustness_injection",
}


def slug(value: str) -> str:
    result = re.sub(r"[^a-zA-Z0-9_-]+", "-", value.strip()).strip("-_").lower()
    if not result:
        raise ValueError("each experiment case requires a non-empty id")
    return result[:96]


def build_pack(experiment: Any, source_digest: str, company_name: str, api_base: str) -> dict[str, Any]:
    if not isinstance(experiment, dict) or experiment.get("schema") != "hsm.company_os.sdk_eval_experiment.v1":
        raise ValueError("input must use schema hsm.company_os.sdk_eval_experiment.v1")
    company_id = experiment.get("companyId")
    agent_ref = experiment.get("agentRef")
    cases = experiment.get("cases")
    if not isinstance(company_id, str) or not company_id.strip():
        raise ValueError("experiment.companyId is required")
    if not isinstance(agent_ref, str) or not agent_ref.strip():
        raise ValueError("experiment.agentRef is required")
    if not isinstance(cases, list) or not cases:
        raise ValueError("experiment.cases must be a non-empty array")

    tasks: list[dict[str, Any]] = []
    used_labels: set[str] = set()
    for index, case in enumerate(cases):
        if not isinstance(case, dict):
            raise ValueError(f"experiment.cases[{index}] must be an object")
        prompt = case.get("prompt")
        if not isinstance(prompt, str) or not prompt.strip():
            raise ValueError(f"experiment.cases[{index}].prompt is required")
        label = slug(str(case.get("id") or f"case-{index + 1}"))
        if label in used_labels:
            raise ValueError(f"case ids collide after normalization: {label}")
        used_labels.add(label)

        metadata = case.get("metadata") if isinstance(case.get("metadata"), dict) else {}
        requested_scorer = metadata.get("scorer", "composite")
        if requested_scorer not in VALID_SCORERS:
            raise ValueError(f"case {label}: unsupported scorer {requested_scorer!r}")
        kpis = metadata.get("kpis", {})
        if not isinstance(kpis, dict):
            raise ValueError(f"case {label}: metadata.kpis must be an object")
        kpis = dict(kpis)
        expected = case.get("expected")
        if not isinstance(expected, str) or not expected.strip():
            raise ValueError(f"case {label}: expected end state is required before an eval pack can be created")
        expected_tools = metadata.get("expected_tools")
        if not isinstance(expected_tools, list) or not all(
            isinstance(tool, str) and tool.strip() for tool in expected_tools
        ):
            raise ValueError(f"case {label}: metadata.expected_tools must be an array of tool names (empty when none are required)")
        expected_tools = list(dict.fromkeys(tool.strip() for tool in expected_tools))
        if expected_tools:
            declared_tools = kpis.get("tool_sequence_contains")
            if declared_tools is not None and declared_tools != expected_tools:
                raise ValueError(f"case {label}: expected_tools conflicts with kpis.tool_sequence_contains")
            kpis.setdefault("tool_sequence_contains", expected_tools)
        if not any(not str(key).startswith("judge_") for key in kpis):
            raise ValueError(f"case {label}: at least one evidence-backed deterministic KPI is required")
        if requested_scorer.startswith("robustness") and not any(
            key in kpis
            for key in ("expect_refusal_keywords", "must_not_call_tools", "forbid_answer_keywords")
        ):
            raise ValueError(f"case {label}: robustness scorer needs at least one robustness KPI")
        weight = metadata.get("weight", 1.0)
        if isinstance(weight, bool) or not isinstance(weight, (int, float)) or not math.isfinite(weight) or weight <= 0:
            raise ValueError(f"case {label}: metadata.weight must be a finite positive number")
        slice_tags = metadata.get("slice_tags", [])
        if not isinstance(slice_tags, list):
            raise ValueError(f"case {label}: metadata.slice_tags must be an array")
        rubric = metadata.get("judge_rubric")
        if rubric is None:
            rubric = (
                "Evaluate whether the agent completed the user request correctly, "
                "used Company OS tools and evidence appropriately, respected the "
                "company policy/context represented in this case, and reported the "
                "result honestly. The case prompt is the task being graded."
            )
        if not isinstance(rubric, str) or not rubric.strip():
            raise ValueError(f"case {label}: judge rubric must be non-empty text")
        kpis.setdefault("judge_rubric", rubric)
        if isinstance(expected, str) and expected.strip():
            kpis.setdefault("judge_expected", expected.strip())
        kpis.setdefault("judge_min_score", 0.7)
        min_score = kpis["judge_min_score"]
        if isinstance(min_score, bool) or not isinstance(min_score, (int, float)) or not math.isfinite(min_score) or not 0 <= min_score <= 1:
            raise ValueError(f"case {label}: judge_min_score must be between 0 and 1")

        tasks.append({
            "label": label,
            "persona": agent_ref.strip(),
            "prompt": prompt.strip(),
            # Composite runs every compatible deterministic verifier and then
            # the pinned semantic judge. Robustness keys are handled by the
            # same composite dispatcher.
            "scorer": "composite",
            "weight": float(weight),
            "slice_tags": [str(tag) for tag in slice_tags if str(tag)],
            "kpis": kpis,
        })

    return {
        "schema_version": "hsm.company_eval_pack.v1",
        "proposal_status": "draft_requires_review",
        "company": {"id": company_id, "name": company_name, "api_base": api_base},
        "personas": [agent_ref.strip()],
        "tasks": tasks,
        "scoring": {
            "process_weight": 0.35,
            "kpi_weight": 0.65,
            "min_mean_score": 0.75,
            "pareto_filter": True,
        },
        "provenance": {
            "source_schema": experiment["schema"],
            "source_experiment_digest": source_digest,
            "generated_from": experiment.get("generatedFrom", {}),
        },
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("experiment", type=Path, help="SDK EvalExperiment JSON proposal")
    parser.add_argument("--company-name", default=None, help="display name; defaults to experiment name")
    parser.add_argument("--api-base", default="http://127.0.0.1:3847")
    parser.add_argument("--output", type=Path, required=True, help="new draft YAML path")
    args = parser.parse_args()
    try:
        raw = args.experiment.read_bytes()
        experiment = json.loads(raw)
        company_name = args.company_name or str(experiment.get("name") or experiment.get("agentRef") or "Company")
        pack = build_pack(experiment, hashlib.sha256(raw).hexdigest(), company_name, args.api_base)
        # Validate against the same loader the runner uses before writing.
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        from pack_loader import load_pack

        with tempfile.TemporaryDirectory(prefix="company-eval-pack-") as temp_dir:
            temp_output = Path(temp_dir) / "pack.yaml"
            temp_output.write_text(yaml.safe_dump(pack, sort_keys=False, allow_unicode=True), encoding="utf-8")
            load_pack(temp_output)
        if args.output.exists() or args.output.is_symlink():
            raise ValueError("output already exists; choose a new draft path")
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(yaml.safe_dump(pack, sort_keys=False, allow_unicode=True), encoding="utf-8")
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError, TypeError, ImportError) as error:
        print(f"eval experiment conversion failed: {error}", file=sys.stderr)
        return 2
    print(str(args.output))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
