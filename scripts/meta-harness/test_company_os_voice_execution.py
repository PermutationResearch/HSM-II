"""Regression checks for executable voice runs and caller-facing evidence."""

from __future__ import annotations

import argparse
import asyncio
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import company_os_openai_realtime_caller as realtime
import company_os_voice_caller_simulator as simulator
import company_os_voice_eval_matrix as matrix


POLICY = "sha256:" + "a" * 64
OTHER_POLICY = "sha256:" + "b" * 64


class VoiceMatrixTests(unittest.TestCase):
    def test_matrix_gives_simulator_a_new_directory_and_binds_observed_policy(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            scenarios = root / "scenarios"
            scenarios.mkdir()
            scenario = scenarios / "one.json"
            scenario.write_text('{"case_id":"one","company_id":"company-1","audio_fixture":"call.wav"}', encoding="utf-8")
            audio = scenarios / "call.wav"
            audio.write_bytes(b"fixture audio bytes")
            fixture = {"case_id": "one", "company_id": "company-1", "audio_fixture": "call.wav"}
            output = root / "candidate.json"
            args = argparse.Namespace(
                scenario_dir=scenarios, output=output, runtime_mode="cascaded",
                candidate_id="candidate", task_pack_digest="", git_commit="c" * 40,
                api_base="http://api.example.test", console_base="http://console.example.test",
                expected_policy_digest=POLICY, minimum_score=0.7,
                minimum_deterministic_score=1.0, minimum_judge_score=0.7,
                maximum_score_drop=0.05,
            )

            def fake_run(command, **_kwargs):
                out = Path(command[command.index("--out-dir") + 1])
                self.assertFalse(out.exists(), "simulator owns creation of its artifact directory")
                self.assertEqual(command[command.index("--console-base") + 1], args.console_base)
                out.mkdir()
                trace = out / "agentchat.ndjson"
                trace.write_text('{"type":"done","reply":"Done"}\n', encoding="utf-8")
                result = {
                    "scenario_sha256": hashlib.sha256(scenario.read_bytes()).hexdigest(),
                    "trace_path": str(trace), "trace_sha256": hashlib.sha256(trace.read_bytes()).hexdigest(),
                    "score": 0.9, "finalized": True, "tool_calls": 1, "latency_s": 1.0,
                    "kpi_evidence": [
                        {"name": "state", "category": "deterministic", "score": 1.0},
                        {"name": "judge", "category": "semantic", "score": 0.9},
                    ],
                    "judge_provenance": {"model": "pinned"}, "error": False,
                }
                (out / "agentchat-result.json").write_text(json.dumps(result), encoding="utf-8")
                return subprocess.CompletedProcess(command, 0, "", "")

            with mock.patch.object(matrix, "validate_scenario", return_value=(fixture, scenario.read_bytes())), \
                mock.patch.object(matrix, "observed_policy_digest", return_value=POLICY) as observed, \
                mock.patch.object(matrix.subprocess, "run", side_effect=fake_run):
                self.assertEqual(matrix.run_matrix(args), 0)
            self.assertEqual(observed.call_count, 2, "policy must be observed before and after execution")
            value = json.loads(output.read_text(encoding="utf-8"))
            row = value["scenarios"][0]
            self.assertEqual(value["provenance"]["active_runtime_policy_digest"], POLICY)
            self.assertEqual(row["active_runtime_policy_digest"], POLICY)
            scenario_ref = row["scenario_artifact"]
            self.assertEqual(scenario_ref["sha256"], hashlib.sha256(scenario.read_bytes()).hexdigest())
            self.assertEqual((root / scenario_ref["path"]).read_bytes(), scenario.read_bytes())
            audio_ref = row["audio_fixture_artifact"]
            self.assertEqual(audio_ref["sha256"], hashlib.sha256(audio.read_bytes()).hexdigest())
            self.assertEqual((root / audio_ref["path"]).read_bytes(), audio.read_bytes())
            persisted = json.loads((root / "candidate.artifacts/one/agentchat-result.json").read_text())
            self.assertEqual(persisted["active_runtime_policy_digest"], POLICY)

    def test_policy_change_during_run_refuses_matrix(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            scenarios = root / "scenarios"
            scenarios.mkdir()
            scenario = scenarios / "one.json"
            scenario.write_text('{"case_id":"one","company_id":"company-1"}', encoding="utf-8")
            args = argparse.Namespace(
                scenario_dir=scenarios, output=root / "matrix.json", runtime_mode="cascaded",
                candidate_id="candidate", task_pack_digest="", git_commit="c" * 40,
                api_base="http://api.example.test", console_base="http://console.example.test",
                expected_policy_digest=POLICY, minimum_score=0.7,
                minimum_deterministic_score=1.0, minimum_judge_score=0.7,
                maximum_score_drop=0.05,
            )
            with mock.patch.object(matrix, "validate_scenario", return_value=({"case_id": "one", "company_id": "company-1"}, scenario.read_bytes())), \
                mock.patch.object(matrix, "observed_policy_digest", side_effect=[POLICY, OTHER_POLICY]), \
                mock.patch.object(matrix.subprocess, "run", return_value=subprocess.CompletedProcess([], 2, "", "failed")):
                with self.assertRaisesRegex(ValueError, "policy changed during execution"):
                    matrix.run_matrix(args)
            self.assertFalse(args.output.exists())

    def test_scenario_pack_digest_includes_audio_bytes(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            scenario = root / "one.json"
            audio = root / "call.wav"
            audio.write_bytes(b"first recording")
            scenario.write_text('{"audio_fixture":"call.wav"}', encoding="utf-8")
            first = matrix.digest_scenarios([scenario])
            audio.write_bytes(b"second recording")
            self.assertNotEqual(first, matrix.digest_scenarios([scenario]))


class RealtimeDeliveryTests(unittest.TestCase):
    def test_missing_spoken_output_scores_zero_without_judge(self):
        with mock.patch("kpi_verifier.score_judge") as judge:
            score, evidence, provenance = asyncio.run(realtime.grade_spoken_delivery(
                reply="Task created", spoken="", pcm=b"", client=mock.Mock(),
                api_base="http://api.example.test", company_id="company-1",
            ))
        self.assertEqual(score, 0.0)
        self.assertEqual([row["score"] for row in evidence], [0.0, 0.0, 0.0])
        self.assertIn("missing_audio_transcript_or_company_reply", provenance["tags"])
        judge.assert_not_called()

    def test_successful_spoken_output_requires_faithfulness_judge(self):
        with mock.patch("kpi_verifier.score_judge", new=mock.AsyncMock(return_value=0.85)):
            score, evidence, _ = asyncio.run(realtime.grade_spoken_delivery(
                reply="Task created", spoken="I created the task", pcm=b"\x01\x00" * 6000,
                client=mock.Mock(), api_base="http://api.example.test", company_id="company-1",
            ))
        self.assertEqual(score, 0.85)
        self.assertEqual([row["score"] for row in evidence], [1.0, 1.0, 0.85])

    def test_agent_turn_passes_actual_company_reply_to_realtime(self):
        import evaluate_turn
        import kpi_verifier

        lines = [{"type": "done", "reply": "Awaiting human approval", "ok": True, "finalized": True}]
        request = {"api_base": "http://api.example.test", "console_base": "http://console.example.test",
                   "host_model_binding": {
                       "schema": "hsm.company_os.host_model_binding.v1",
                       "provider": "ollama", "model": "fixture-model", "effective_model": "fixture-model",
                       "source": "company_adopted_fallback",
                       "attestation": {"authority": "company_os", "reference": "fixture:adopted-model"},
                       "fallback_policy": "company_adopted", "fallback_reason": "explicit unattended fixture",
                   },
                   "scenario": {"company_id": "company-1", "persona": "operator", "expected": "approval pending",
                                "judge_rubric": "report approval state"}}
        with mock.patch.object(evaluate_turn, "create_task", new=mock.AsyncMock(return_value="task-1")), \
            mock.patch.object(evaluate_turn, "stream_turn", new=mock.AsyncMock(return_value=(lines, 1.0))), \
            mock.patch.object(evaluate_turn, "observe_pending_worker_completion", new=mock.AsyncMock(return_value=(lines, 0.0))), \
            mock.patch.object(evaluate_turn, "score_turn", return_value={"score": 0.8, "finalized": True, "tool_calls": 1}), \
            mock.patch.object(kpi_verifier, "verify_kpis", new=mock.AsyncMock(return_value=0.9)):
            result = asyncio.run(realtime._agent_turn(
                request=request, prompt="Please create a task", kpis={},
                client=mock.Mock(), tool_events=[],
            ))
        self.assertEqual(result["reply"], "Awaiting human approval")


class SimulatorEndpointTests(unittest.TestCase):
    def test_dictation_uses_the_explicit_console_origin(self):
        response = mock.Mock(status_code=200)
        response.json.return_value = {"transcript": "create task"}
        client = mock.MagicMock()
        client.__enter__ = mock.Mock(return_value=client)
        client.__exit__ = mock.Mock(return_value=False)
        client.post.return_value = response
        with mock.patch.object(simulator.httpx, "Client", return_value=client), \
            mock.patch.dict(simulator.os.environ, {"OPERATOR_SECRET": "test-token"}):
            result = simulator.dictation_result(
                {"company_id": "company-1", "persona": "operator", "transcript": "create task"},
                None, "http://candidate-console.example.test/",
            )
        self.assertEqual(client.post.call_args.args[0], "http://candidate-console.example.test/api/operator-dictation")
        self.assertEqual(result["transcript"], "create task")


if __name__ == "__main__":
    unittest.main()
