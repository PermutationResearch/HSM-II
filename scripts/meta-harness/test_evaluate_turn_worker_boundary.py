#!/usr/bin/env python3
"""Tests for Company OS worker telemetry boundary scoring."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "scripts" / "meta-harness"))

from evaluate_turn import _latest_pending_worker_run, score_turn  # noqa: E402
from failure_taxonomy import FailureType, classify_failure  # noqa: E402


class WorkerBoundaryScoringTests(unittest.TestCase):
    def test_only_successful_finalizer_completions_count(self) -> None:
        for kind, success, expected in [
            ("tool_start", True, False),
            ("tool_error", False, False),
            ("tool_complete", False, False),
            ("tool_complete", True, True),
            ("tool_end", True, True),
        ]:
            with self.subTest(kind=kind, success=success):
                payload = {
                    "event_type": kind,
                    "tool_name": "finalize_response",
                    "success": success,
                }
                metrics = score_turn([{"type": "runtime", "payload": payload}], 1.0)
                self.assertEqual(metrics["finalized"], expected)

    def test_error_envelope_with_run_id_is_observable_worker_run(self) -> None:
        line = {
            "type": "error",
            "message": "Worker produced tool evidence but did not reach terminal status within the telemetry window.",
            "run_id": "run-123",
            "http_status": 409,
            "worker_evidence": True,
            "telemetry_timeout": True,
        }

        self.assertEqual(_latest_pending_worker_run([line]), line)

    def test_telemetry_timeout_is_not_flattened_to_plain_tool_inaction(self) -> None:
        lines = [
            {"type": "phase", "phase": "turn_router", "route_worker": True},
            {"type": "phase", "phase": "operator_chat_worker"},
            {
                "type": "error",
                "message": "Worker produced tool evidence but did not reach terminal status within the telemetry window.",
                "run_id": "run-123",
                "http_status": 409,
                "execution_mode": "worker",
                "worker_evidence": True,
                "execution_verified": False,
                "telemetry_timeout": True,
            },
        ]

        metrics = score_turn(lines, 16.65)

        self.assertTrue(metrics["error"])
        self.assertFalse(metrics["finalized"])
        self.assertEqual(metrics["tool_calls"], 0)
        self.assertTrue(metrics["worker_evidence_observed"])
        self.assertTrue(metrics["telemetry_timeout"])

        classification = classify_failure(
            metrics=metrics,
            kpi_score=0.0,
            scorer="task_state",
            kpis={"task_created": True},
            ndjson_lines=lines,
        )

        self.assertEqual(classification.failure_type, FailureType.TIMEOUT_INFRA)
        self.assertEqual(classification.intervention.value, "infra_fix")

    def test_worker_deadline_timeout_is_infra_not_prompt_tool_inaction(self) -> None:
        lines = [
            {"type": "phase", "phase": "operator_chat_worker"},
            {
                "type": "harness_observation",
                "source": "agent_run_poll",
                "ok": True,
                "status": "error",
                "execution_mode": "worker",
                "worker_evidence": True,
                "execution_verified": False,
                "finalized": False,
                "tool_calls": 0,
                "reply": "worker start actor=cto skill=operator-chat\nworker timed out after 300s",
            },
        ]

        metrics = score_turn(lines, 305.0)
        classification = classify_failure(
            metrics=metrics,
            kpi_score=0.0,
            scorer="task_state",
            kpis={"task_created": True},
            ndjson_lines=lines,
        )

        self.assertTrue(metrics["telemetry_timeout"])
        self.assertEqual(classification.failure_type, FailureType.TIMEOUT_INFRA)

    def test_telemetry_timeout_with_poll_tool_calls_scores_partial_not_025(self) -> None:
        """iter00_032356 pattern: 409 early, poll later shows tool_calls=12, no finalize."""
        lines = [
            {"type": "phase", "phase": "operator_chat_worker"},
            {
                "type": "error",
                "message": "Worker dispatch did not reach terminal status within the telemetry window.",
                "run_id": "run-abc",
                "http_status": 409,
                "worker_evidence": True,
                "telemetry_timeout": True,
            },
            {
                "type": "harness_observation",
                "source": "agent_run_poll",
                "ok": True,
                "status": "error",
                "worker_evidence": True,
                "execution_verified": False,
                "finalized": False,
                "tool_calls": 12,
                "reply": "worker start actor=research-perf-analyst\nworker timed out after 600s",
            },
        ]

        metrics = score_turn(lines, 302.0)

        self.assertTrue(metrics["telemetry_timeout"])
        self.assertTrue(metrics["telemetry_timeout_with_tools"])
        self.assertFalse(metrics["finalized"])
        self.assertTrue(metrics["error"])
        self.assertEqual(metrics["tool_calls"], 12)
        self.assertGreaterEqual(metrics["score"], 0.35)
        self.assertLessEqual(metrics["score"], 0.45)

    def test_legacy_tool_completion_alias_counts_as_tool_event(self) -> None:
        lines = [
            {
                "type": "runtime",
                "payload": {
                    "event_type": "tool_completion",
                    "tool_name": "company_list_tasks",
                    "call_id": "call-legacy",
                    "success": True,
                    "message": "listed tasks",
                },
            },
            {
                "type": "final_answer",
                "payload": {"message": "Found three tasks and summarized them."},
            },
        ]

        metrics = score_turn(lines, 1.0)

        self.assertTrue(metrics["finalized"])
        self.assertEqual(metrics["tool_calls"], 1)
        self.assertGreater(metrics["score"], 0.8)


if __name__ == "__main__":
    unittest.main()
