"""Unit tests for GEPA task prompt optimizer (proxy fitness + override loading)."""

from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from failure_taxonomy import FailureType, classify_failure
from gepa_task_prompt_optimizer import (
    DEFAULT_GEPA_OVERRIDES_PATH,
    load_gepa_overrides,
    prompt_fitness,
)


class GepaTaskPromptOptimizerTests(unittest.TestCase):
    def test_load_gepa_overrides_from_repo_config(self) -> None:
        if not DEFAULT_GEPA_OVERRIDES_PATH.is_file():
            self.skipTest("config/gepa-meta-harness-overrides.json not generated yet")
        overrides = load_gepa_overrides()
        self.assertIn("eng_validate_delivery", overrides)
        self.assertIn("finalize_response", overrides["qa_validate"].lower())

    def test_load_gepa_overrides_missing_file(self) -> None:
        self.assertEqual(load_gepa_overrides(Path("/nonexistent/gepa.json")), {})

    def test_prompt_fitness_rewards_finalize_and_tools(self) -> None:
        classification = classify_failure(
            metrics={"score": 0.1, "tool_calls": 0, "finalized": False, "error": True},
            kpi_score=0.1,
            scorer="harness",
            kpis={},
            ndjson_lines=[{"type": "error", "message": "no evidence timeout"}],
            threshold=0.6,
        )
        weak = "run validate-delivery and give me a pass/fail verdict"
        strong = (
            "You MUST call company_list_tasks with state=all first, then "
            "company_tool_call tool_key validate-delivery. Give a one-line pass/fail "
            "verdict and call finalize_response. Do not answer without tools."
        )
        weak_score, _ = prompt_fitness(
            weak,
            label="qa_validate",
            classification=classification,
            baseline_score=0.1,
        )
        strong_score, _ = prompt_fitness(
            strong,
            label="qa_validate",
            classification=classification,
            baseline_score=0.1,
        )
        self.assertGreater(strong_score, weak_score)
        self.assertGreaterEqual(strong_score, 0.9)

    def test_prompt_fitness_penalizes_bare_skill_slug(self) -> None:
        classification = classify_failure(
            metrics={"score": 0.2, "tool_calls": 10, "finalized": False, "error": True},
            kpi_score=0.2,
            scorer="harness",
            kpis={},
            ndjson_lines=[],
            threshold=0.6,
        )
        bad = "run repo-intel on this codebase and summarize risks"
        good = (
            "Use company_tool_call with tool_key validate-delivery once, "
            "then call finalize_response."
        )
        bad_score, _ = prompt_fitness(
            bad,
            label="eng_validate_delivery",
            classification=classification,
            baseline_score=0.2,
        )
        good_score, _ = prompt_fitness(
            good,
            label="eng_validate_delivery",
            classification=classification,
            baseline_score=0.2,
        )
        self.assertGreater(good_score, bad_score)

    def test_roundtrip_json_schema(self) -> None:
        payload = {
            "schema": "hsm.gepa_meta_harness_task_overrides.v1",
            "overrides": {"qa_validate": "call finalize_response"},
        }
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "gepa.json"
            path.write_text(json.dumps(payload), encoding="utf-8")
            self.assertEqual(load_gepa_overrides(path)["qa_validate"], "call finalize_response")


if __name__ == "__main__":
    unittest.main()
