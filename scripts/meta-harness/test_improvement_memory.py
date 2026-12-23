#!/usr/bin/env python3
"""Tests for the proposer's improvement memory (SIM, arXiv:2611.18856)."""

from __future__ import annotations

import asyncio
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

from improvement_memory import load, record_attempt, record_outcome, render  # noqa: E402
from proposer import auto_propose_and_apply, build_proposer_llm_prompt, parse_predicted_delta  # noqa: E402


def attempt(path: Path, attempt_id: str, *, root_cause: str = "TOOL_INACTION", model: str = "opus", predicted: float | None = 0.05) -> None:
    record_attempt(
        path,
        attempt_id=attempt_id,
        root_cause=root_cause,
        change=f"change {attempt_id}.",
        rationale=f"reason {attempt_id}.",
        predicted_delta=predicted,
        provenance={"model": model, "pack": "velora.yaml", "generation": 1},
    )


class ImprovementMemoryTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.path = Path(self._dir.name) / "memory.jsonl"

    def tearDown(self) -> None:
        self._dir.cleanup()

    def test_a_regression_is_kept_with_its_prediction(self) -> None:
        attempt(self.path, "gen01")
        record_outcome(self.path, attempt_id="gen01", score_before=0.61, score_after=0.59)

        [entry] = load(self.path)
        self.assertEqual(entry.observed_delta, -0.02, "a change that made things worse stays in the memory")
        text = render([entry], model="opus")
        self.assertIn("Predicted +0.050, observed -0.020 (0.610 -> 0.590)", text)

    def test_an_outcome_needs_a_prediction_recorded_before_it(self) -> None:
        with self.assertRaisesRegex(ValueError, "no prediction recorded"):
            record_outcome(self.path, attempt_id="gen01", score_before=0.6, score_after=0.7)
        self.assertEqual(load(self.path), [], "nothing is written for an outcome with no attempt")

    def test_an_attempt_and_its_outcome_are_each_recorded_once(self) -> None:
        attempt(self.path, "gen01")
        with self.assertRaisesRegex(ValueError, "already recorded"):
            attempt(self.path, "gen01", predicted=0.5)
        record_outcome(self.path, attempt_id="gen01", score_before=0.6, score_after=0.7)
        with self.assertRaisesRegex(ValueError, "already has an outcome"):
            record_outcome(self.path, attempt_id="gen01", score_before=0.6, score_after=0.9)

        [entry] = load(self.path)
        self.assertEqual(entry.attempt["predicted_delta"], 0.05, "the first prediction stands")
        self.assertEqual(entry.outcome["score_after"], 0.7, "the first outcome stands")

    def test_a_change_measured_on_another_model_is_flagged(self) -> None:
        attempt(self.path, "gen01", model="opus")
        attempt(self.path, "gen02", model="gemini")
        text = render(load(self.path), model="gemini")

        [opus_line] = [line for line in text.splitlines() if "change gen01" in line]
        [gemini_line] = [line for line in text.splitlines() if "change gen02" in line]
        self.assertIn("measured on another model: opus", opus_line)
        self.assertNotIn("another model", gemini_line)

    def test_changes_are_grouped_by_root_cause_and_none_is_dropped(self) -> None:
        for n, cause in enumerate(["TOOL_INACTION", "CONTEXT_LOSS", "TOOL_INACTION"]):
            attempt(self.path, f"gen{n:02d}", root_cause=cause)
        text = render(load(self.path), model="opus")

        self.assertEqual(text.count("### Root cause: TOOL_INACTION"), 1)
        self.assertEqual(text.count("### Root cause: CONTEXT_LOSS"), 1)
        self.assertEqual(text.count("Predicted"), 3, "every attempt is shown")
        self.assertIn("not measured", text)

    def test_a_torn_last_line_does_not_lose_the_rest(self) -> None:
        attempt(self.path, "gen01")
        with self.path.open("a", encoding="utf-8") as handle:
            handle.write('{"kind": "outcome", "attempt_id": "gen01", "score_be')
        with redirect_stderr(StringIO()) as err:
            entries = load(self.path)
        self.assertEqual([entry.attempt["attempt_id"] for entry in entries], ["gen01"])
        self.assertIn("unreadable line skipped", err.getvalue())

    def test_a_prediction_must_be_a_number_or_absent(self) -> None:
        self.assertEqual(parse_predicted_delta(0.05), 0.05)
        for unusable in (None, "0.05", True, float("nan"), float("inf")):
            self.assertIsNone(parse_predicted_delta(unusable), repr(unusable))
        with self.assertRaisesRegex(ValueError, "predicted_delta"):
            attempt(self.path, "gen01", predicted=float("nan"))

    def test_the_proposer_prompt_carries_the_whole_memory(self) -> None:
        attempt(self.path, "gen01", model="opus")
        record_outcome(self.path, attempt_id="gen01", score_before=0.61, score_after=0.59)
        memory_text = render(load(self.path), model="gemini")
        prompt = build_proposer_llm_prompt({"dominant_failure": "TOOL_INACTION"}, "", memory_text, 2)

        self.assertIn(memory_text, prompt)
        self.assertIn('"predicted_delta"', prompt, "the proposer is asked for a numeric prediction")


class AutoProposeRecordsTheAttemptTests(unittest.TestCase):
    """The real path meta_harness.py takes: propose, apply, record, before any evaluation."""

    def test_an_applied_change_is_recorded_before_it_is_measured(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            candidate, harness = root / "candidate", root / "harness"
            candidate.mkdir()
            harness.mkdir()
            (harness / "agent-chat-stream-server.ts").write_text(
                "export function buildSystemPrompt(input: string) {\n  return `You are an agent.`;\n}\n",
                encoding="utf-8",
            )
            (candidate / "failure_taxonomy.json").write_text(
                json.dumps({"dominant_failure": "TOOL_INACTION", "summary": {"failure_type_counts": {"TOOL_INACTION": 3}}}),
                encoding="utf-8",
            )
            memory = root / "memory.jsonl"
            no_llm = {k: v for k, v in os.environ.items() if k not in ("OPENROUTER_API_KEY", "HSM_OPENROUTER_API_KEY")}

            with mock.patch.dict(os.environ, no_llm, clear=True):
                proposal = asyncio.run(auto_propose_and_apply(
                    candidate, harness, generation=3,
                    memory_path=memory,
                    provenance={"model": "opus", "pack": "builtin", "company_id": "c1", "git_head": "abc"},
                ))

            self.assertIsNotNone(proposal)
            self.assertIn("_proposer_tool_inaction", (harness / "agent-chat-stream-server.ts").read_text(encoding="utf-8"))
            [entry] = load(memory)
            self.assertEqual(entry.attempt["attempt_id"], proposal.candidate_id)
            self.assertEqual(entry.attempt["root_cause"], "TOOL_INACTION")
            self.assertIsNone(entry.attempt["predicted_delta"], "a template change makes no prediction")
            self.assertEqual(entry.attempt["provenance"], {"model": "opus", "pack": "builtin", "company_id": "c1", "git_head": "abc", "generation": 3})
            self.assertIsNone(entry.outcome, "nothing has measured it yet")


    def test_the_llm_proposer_only_receives_memory_from_its_company(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            candidate = root / "candidate"
            candidate.mkdir()
            (candidate / "failure_taxonomy.json").write_text(
                json.dumps({"dominant_failure": "TOOL_INACTION"}), encoding="utf-8"
            )
            memory = root / "memory.jsonl"
            for company_id in ("c1", "c2", None):
                record_attempt(
                    memory, attempt_id=f"attempt-{company_id}", root_cause="TOOL_INACTION",
                    change="Use a grounding tool", rationale=f"rationale from {company_id}",
                    predicted_delta=None, provenance={"company_id": company_id, "model": "opus"},
                )

            with (
                mock.patch.dict(os.environ, {"OPENROUTER_API_KEY": "unused-test-key"}),
                mock.patch("meta_harness.read_harness_excerpt", return_value=""),
                mock.patch("proposer.propose_with_llm", return_value=None) as llm,
            ):
                asyncio.run(auto_propose_and_apply(
                    candidate, root / "harness", memory_path=memory,
                    provenance={"company_id": "c1", "model": "gemini"},
                ))

            llm.assert_awaited_once()
            prompt_memory = llm.await_args.args[2]
            self.assertIn("rationale from c1", prompt_memory)
            self.assertIn("measured on another model: opus", prompt_memory)
            self.assertNotIn("rationale from c2", prompt_memory)
            self.assertNotIn("rationale from None", prompt_memory)


class LoopRecordsEveryOutcomeTests(unittest.TestCase):
    """meta_harness.py's step between two evaluations."""

    def test_the_loop_records_a_change_that_made_things_worse(self) -> None:
        with tempfile.TemporaryDirectory() as td, mock.patch.dict(os.environ, {"HSM_META_HARNESS_DATA_DIR": td}):
            import meta_harness

            memory = Path(td) / "memory.jsonl"
            attempt(memory, "gen01")
            proposal = mock.Mock(candidate_id="gen01")
            with redirect_stdout(StringIO()):
                meta_harness.record_measured_change(memory, proposal, {"mean_score": 0.61}, {"mean_score": 0.59})
                meta_harness.record_measured_change(memory, None, {"mean_score": 0.59}, {"mean_score": 0.70})

            [entry] = load(memory)
            self.assertEqual(entry.observed_delta, -0.02, "a regression is recorded like a gain")

    def test_the_model_comes_from_the_binding_the_evaluations_run_under(self) -> None:
        binding = {
            "schema": "hsm.company_os.host_model_binding.v1",
            "source": "zeron_selected",
            "provider": "Anthropic",
            "model": "claude-opus-5-5",
            "effective_model": "claude-opus-5-5",
            "fallback_policy": "deny",
            "attestation": {"authority": "zeron", "reference": "selection-1"},
        }
        with tempfile.TemporaryDirectory() as td:
            env = {"HSM_META_HARNESS_DATA_DIR": td, "HSM_META_HARNESS_HOST_MODEL_BINDING": json.dumps(binding), "HSM_AGENT_CHAT_MODEL": "some-label"}
            with mock.patch.dict(os.environ, env):
                import meta_harness

                self.assertEqual(meta_harness.evaluated_model(), "anthropic/claude-opus-5-5", "the binding, not the label")
            with mock.patch.dict(os.environ, {"HSM_META_HARNESS_DATA_DIR": td, "HSM_META_HARNESS_HOST_MODEL_BINDING": ""}):
                self.assertIsNone(meta_harness.evaluated_model(), "no binding: unknown, never a guess")


if __name__ == "__main__":
    unittest.main()
