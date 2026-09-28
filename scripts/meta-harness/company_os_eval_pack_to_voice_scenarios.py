#!/usr/bin/env python3
"""Materialize a reviewed Company OS eval pack as voice caller scenarios."""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

import yaml
from jsonschema import Draft202012Validator, FormatChecker


def scenarios_from_pack(pack: Any) -> list[dict[str, Any]]:
    if not isinstance(pack, dict) or pack.get("schema_version") != "hsm.company_eval_pack.v1":
        raise ValueError("input must use schema_version hsm.company_eval_pack.v1")
    company = pack.get("company")
    tasks = pack.get("tasks")
    if not isinstance(company, dict) or not isinstance(company.get("id"), str) or not company["id"].strip():
        raise ValueError("pack.company.id is required")
    if not isinstance(tasks, list) or not tasks:
        raise ValueError("pack.tasks must be a non-empty array")
    scoring = pack.get("scoring") if isinstance(pack.get("scoring"), dict) else {}
    result: list[dict[str, Any]] = []
    used: set[str] = set()
    for index, task in enumerate(tasks):
        if not isinstance(task, dict):
            raise ValueError(f"pack.tasks[{index}] must be an object")
        case_id = str(task.get("label") or "").strip()
        persona = str(task.get("persona") or "").strip()
        prompt = str(task.get("prompt") or "").strip()
        kpis = task.get("kpis") if isinstance(task.get("kpis"), dict) else {}
        rubric = str(kpis.get("judge_rubric") or "").strip()
        expected = str(kpis.get("judge_expected") or "").strip()
        deterministic = {key: value for key, value in kpis.items() if not str(key).startswith("judge_")}
        if not case_id or case_id in used or not persona or not prompt:
            raise ValueError(f"task {index} requires a unique label, persona, and prompt")
        if not rubric or not expected:
            raise ValueError(f"task {case_id!r} requires judge_rubric and judge_expected")
        if not deterministic:
            raise ValueError(f"task {case_id!r} requires at least one deterministic end-state KPI")
        used.add(case_id)
        result.append({
            "schema_version": "hsm.company_os.voice_caller_scenario.v1",
            "case_id": case_id,
            "company_id": company["id"],
            "persona": persona,
            "transcript": prompt,
            "expected": expected,
            "judge_rubric": rubric,
            "kpis": kpis,
            "process_weight": scoring.get("process_weight", 0.35),
            "kpi_weight": scoring.get("kpi_weight", 0.65),
        })
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pack", type=Path, help="reviewed hsm.company_eval_pack.v1 YAML")
    parser.add_argument("--output-dir", type=Path, required=True, help="new directory for JSON scenario files")
    args = parser.parse_args()
    try:
        pack = yaml.safe_load(args.pack.read_text(encoding="utf-8"))
        scenarios = scenarios_from_pack(pack)
        schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_voice_caller_scenario.v1.json"
        schema = json.loads(schema_path.read_text(encoding="utf-8"))
        validator = Draft202012Validator(schema, format_checker=FormatChecker())
        for scenario in scenarios:
            errors = list(validator.iter_errors(scenario))
            if errors:
                raise ValueError(f"scenario {scenario['case_id']!r} fails fixture schema: {errors[0].message}")
        if args.output_dir.exists() or args.output_dir.is_symlink():
            raise ValueError("--output-dir already exists; choose a new scenario directory")
        args.output_dir.mkdir(parents=True, mode=0o700)
        for scenario in scenarios:
            path = args.output_dir / f"{scenario['case_id']}.json"
            path.write_text(json.dumps(scenario, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            path.chmod(0o600)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, yaml.YAMLError, ValueError, TypeError) as error:
        print(f"company_os_eval_pack_to_voice_scenarios: {error}", file=sys.stderr)
        return 2
    print(json.dumps({"scenario_count": len(scenarios), "output_dir": str(args.output_dir)}, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
