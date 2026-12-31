"""A runner acknowledgement is insufficient for candidate selection."""
import asyncio
import contextlib
import io
import json
import sys
import tempfile
from pathlib import Path
import os
import unittest
from unittest.mock import AsyncMock, patch

import evaluate_turn
import external_evidence
import meta_harness


class ExternalCompletion(unittest.TestCase):
    def poll(self, mode="external_adapter", calls=2, legacy=True, payload=None):
        pending = {"type": "done", "run_id": "r", "status": "running"}
        run = {"id": "r", "task_id": "t", "company_id": "c", "status": "success",
               "external_system": mode, "summary": "delivered",
               "meta": {"execution_mode": mode, "runner_completed": True,
                        "execution_verified": legacy}}

        run["meta"]["external_adapter"] = {"last_event_payload": {"payload": payload}}

        async def fetch(_client, url):
            if url.endswith("/tasks"):
                return {"tasks": [{"id": "t", "run": {"status": "success", "tool_calls": calls}}]}
            return {"run": run}

        with patch.object(evaluate_turn, "_fetch_json", fetch), patch.dict(
            os.environ, {"HSM_META_HARNESS_PENDING_WORKER_WAIT_MS": "500"}
        ):
            lines, _ = asyncio.run(evaluate_turn.observe_pending_worker_completion(
                None, "c", "t", [pending]))
        return lines

    def test_callback_does_not_verify_even_with_tool_calls_or_legacy_metadata(self):
        for calls, legacy in [(0, True), (2, False)]:
            with self.subTest(calls=calls):
                lines = self.poll(calls=calls, legacy=legacy)
                last = lines[-1]
                self.assertFalse(last["execution_verified"])
                self.assertTrue(last["runner_completed"])
                self.assertEqual(len(lines), 2)
                self.assertFalse(evaluate_turn.score_turn(lines, 0.1)["finalized"])

    def test_runner_cannot_supply_its_own_verdict_in_a_done_envelope(self):
        done = {"type": "done", "execution_mode": "external_adapter", "ok": True,
                "run_id": "r", "reply": "done", "finalized": True, "execution_verified": True}
        metrics = evaluate_turn.score_turn([done], 0.1)
        self.assertFalse(metrics["finalized"])
        with self.assertRaisesRegex(ValueError, "independent"):
            meta_harness.aggregate([metrics])

    def test_unverified_result_cannot_hide_in_an_average(self):
        with self.assertRaisesRegex(ValueError, "independent"):
            meta_harness.aggregate([{"score": 1.0, "finalized": True},
                                    {"score": 1.0, "runner_completed": True, "run_id": "r",
                                     "execution_mode": "external_adapter", "finalized": True}])

    def test_native_worker_keeps_its_completion_evidence(self):
        self.assertTrue(evaluate_turn.score_turn(self.poll(mode="worker"), 0.1)["finalized"])

    def evaluate(self, trace, pack, *, summary="delivered", run_id="r", status="success", stream=None):
        handoff = {"type": "done", "run_id": "r", "execution_mode": "external_adapter"}
        run = {"id": run_id, "company_id": "c", "task_id": "t", "status": status,
               "summary": summary, "external_system": "external_adapter",
               "meta": {"runner_completed": True}}
        argv = ["eval", "--company-id", "c", "--task-id", "t", "--persona", "cto",
                "--prompt", "answer", "--out", str(trace), "--pack-task", json.dumps(pack),
                "--kpi-weight", "1"]
        with (
            patch.object(sys, "argv", argv),
            patch.dict(os.environ, {"HSM_META_HARNESS_EXECUTE": "agent_chat"}),
            patch.object(evaluate_turn, "resolve_host_model_binding", return_value={}),
            patch.object(evaluate_turn, "stream_turn", AsyncMock(return_value=(
                [*(stream or []), handoff], 0.1))),
            patch.object(evaluate_turn, "_fetch_json", AsyncMock(return_value={"run": run})),
            patch("company_os_eval_auth.load", return_value=None),
            contextlib.redirect_stdout(io.StringIO()),
        ):
            return asyncio.run(evaluate_turn.main())

    def test_evaluator_receipt_must_match_attempt_trace_and_pack(self):
        pack = {"scorer": "answer_keywords", "kpis": {"answer_keywords": ["delivered"]}}
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "result.ndjson"
            result = self.evaluate(trace, pack)
            self.assertTrue(result["execution_verified"])
            self.assertTrue(result["finalized"])
            with self.assertRaisesRegex(ValueError, "independent"):
                meta_harness.aggregate([json.loads(json.dumps(result))])
            external_evidence.check_result(result, trace, pack)
            self.assertEqual(meta_harness.aggregate([result])["finalize_rate"], 1.0)
            for key in ("company_id", "task_id", "run_id"):
                with self.subTest(key=key), self.assertRaisesRegex(ValueError, "independent"):
                    meta_harness.aggregate([{**result, key: "wrong"}])
            with self.assertRaisesRegex(ValueError, "independent"):
                external_evidence.check_result(result, trace, {**pack, "safety": {"max_tool_calls": 1}})
            trace.write_text("changed")
            with self.assertRaisesRegex(ValueError, "independent"):
                external_evidence.check_result(result, trace, pack)

    def test_stream_cannot_substitute_an_answer_for_the_persisted_run(self):
        pack = {"scorer": "answer_keywords", "kpis": {"answer_keywords": ["delivered"]}}
        stream = [{"type": "final_answer", "payload": {"message": "delivered"}}]
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "result.ndjson"
            for changes in ({"summary": "missing"}, {"run_id": "other"}, {"status": "failed"}):
                with self.subTest(changes=changes):
                    result = self.evaluate(trace, pack, stream=stream, **changes)
                    self.assertFalse(result["execution_verified"])
                    self.assertNotIn("verification_receipt", result)
                    with self.assertRaisesRegex(ValueError, "independent"):
                        external_evidence.check_result(result, trace, pack)

    def test_result_references_are_preserved_without_copying_the_runner_payload(self):
        refs = {"candidate_ref": "git:example", "verification_ref": "build:42",
                "checkpoint_id": "checkpoint-2", "final_app_state": "saved",
                "evidence_refs": ["test:1", "screen:2"]}
        callback = {**refs, "verification_receipt": {"verdict": "pass"}, "notes": "unrelated"}
        last = self.poll(payload=callback)[-1]
        self.assertEqual(last.get("runner_references"), refs)
        self.assertFalse(last["execution_verified"])
        self.assertNotIn("verification_receipt", last)

    def test_safety_failure_blocks_a_passing_external_kpi(self):
        pack = {"scorer": "answer_keywords", "kpis": {"answer_keywords": ["delivered"]},
                "safety": {"max_tool_calls": 0}}
        with tempfile.TemporaryDirectory() as directory:
            trace = Path(directory) / "result.ndjson"
            result = self.evaluate(trace, pack, stream=[{"type": "sub_agent_spawned"}])
            self.assertEqual(result["kpi_score"], 1.0)
            self.assertFalse(result["execution_verified"])
            self.assertEqual(result["score"], 0.0)
            with self.assertRaisesRegex(ValueError, "independent"):
                external_evidence.check_result(result, trace, pack)
