#!/usr/bin/env python3
"""--auto-propose keeps an edit only if it helps, holds tasks out, and always restores the file.

No model, network or database: run_iteration and the proposer are stubbed, and every
path lives in a temp directory.
"""

from __future__ import annotations

import asyncio
import json
import sys
import tempfile
import types
import unittest
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))

import meta_harness  # noqa: E402
from proposer import HarnessCheckpoint  # noqa: E402

ORIGINAL = b"// harness v0\nconst a = 1;\n\xc3\xa9\n"


def make_tasks(n: int) -> list[dict]:
    return [{"label": f"t{i}", "persona": "cto", "prompt": f"p{i}"} for i in range(n)]


class HarnessCheckpointTests(unittest.TestCase):
    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.path = Path(self._dir.name) / "harness.ts"
        self.path.write_bytes(ORIGINAL)
        self.checkpoint = HarnessCheckpoint(self.path)

    def tearDown(self) -> None:
        self._dir.cleanup()

    def test_a_rejected_edit_is_reverted_byte_for_byte(self) -> None:
        self.path.write_bytes(ORIGINAL + b"// bad edit\r\n")
        self.checkpoint.reject()
        self.assertEqual(self.path.read_bytes(), ORIGINAL)

    def test_reject_goes_back_to_the_last_accepted_edit_not_the_original(self) -> None:
        self.path.write_bytes(ORIGINAL + b"// good\n")
        self.checkpoint.accept()
        self.path.write_bytes(ORIGINAL + b"// good\n// worse\n")
        self.checkpoint.reject()
        self.assertEqual(self.path.read_bytes(), ORIGINAL + b"// good\n")
        self.checkpoint.restore_original()
        self.assertEqual(self.path.read_bytes(), ORIGINAL)

    def test_accepted_patch_is_empty_until_something_is_accepted(self) -> None:
        self.assertEqual(self.checkpoint.accepted_patch(), "")
        self.path.write_bytes(ORIGINAL + b"// edit never accepted\n")
        self.checkpoint.reject()
        self.assertEqual(self.checkpoint.accepted_patch(), "")

    def test_accepted_patch_is_a_unified_diff_from_original_to_accepted(self) -> None:
        self.path.write_bytes(ORIGINAL.replace(b"a = 1", b"a = 2"))
        self.checkpoint.accept()
        patch = self.checkpoint.accepted_patch()
        self.assertIn("--- a/harness.ts", patch)
        self.assertIn("+++ b/harness.ts", patch)
        self.assertIn("-const a = 1;", patch)
        self.assertIn("+const a = 2;", patch)


class SplitHoldoutTests(unittest.TestCase):
    def test_fewer_than_four_tasks_hold_nothing_out(self) -> None:
        for n in (0, 1, 3):
            tasks = make_tasks(n)
            self.assertEqual(meta_harness.split_holdout(tasks), (tasks, []))

    def test_about_a_quarter_is_held_out_deterministically_and_disjointly(self) -> None:
        for n, expected in ((4, 1), (7, 1), (8, 2), (10, 2), (12, 3)):
            tasks = make_tasks(n)
            search, held = meta_harness.split_holdout(tasks)
            self.assertEqual(len(held), expected, n)
            self.assertEqual(meta_harness.split_holdout(tasks), (search, held), "same input, same split")
            self.assertEqual({t["label"] for t in search} & {t["label"] for t in held}, set())
            self.assertEqual(len(search) + len(held), n)


class LoopHarness(unittest.TestCase):
    """Runs meta_harness.main() with run_iteration and the proposer replaced by scripted stubs."""

    def setUp(self) -> None:
        self._dir = tempfile.TemporaryDirectory()
        self.root = Path(self._dir.name)
        self.harness_root = self.root / "lib"
        self.harness_root.mkdir()
        self.target = self.harness_root / "agent-chat-stream-server.ts"
        self.target.write_bytes(ORIGINAL)
        self.candidates = self.root / "candidates"
        self.contexts: list[tuple[str, list[dict]]] = []
        self.proposals = 0
        self.file_when_proposing: list[bytes] = []

    def tearDown(self) -> None:
        self._dir.cleanup()

    def run_loop(self, search_means: list[float], heldout_means: list[float], *, tasks: int = 8, raise_after_iteration: int | None = None) -> str:
        """search_means[i] / heldout_means[i] are what iteration i scores."""
        evaluated: list[int] = []

        async def fake_run_iteration(company_id, candidate_id, tasks_, **kwargs):
            i = len(evaluated)
            evaluated.append(i)
            held = kwargs["heldout_labels"]
            results = [{"label": t["label"], "persona": "cto", "score": search_means[i]} for t in tasks_ if t["label"] not in held]
            (self.candidates / candidate_id).mkdir(parents=True, exist_ok=True)
            if raise_after_iteration is not None and i == raise_after_iteration:
                raise RuntimeError("evaluation blew up")
            return {
                "agg": {"mean_score": search_means[i], "finalize_rate": 1.0},
                "results": results,
                "heldout_agg": {"mean_score": heldout_means[i]} if held else None,
                "taxonomy": None,
                "delegated_workflow": None,
            }

        async def fake_auto_propose(**kwargs):
            self.proposals += 1
            self.file_when_proposing.append(self.target.read_bytes())
            self.target.write_bytes(self.target.read_bytes() + f"// mutation {self.proposals}\n".encode())
            mutation = types.SimpleNamespace(description=f"mutation {self.proposals}")
            return types.SimpleNamespace(mutations=[mutation], expected_improvement="better", candidate_id=f"gen{self.proposals}")

        def fake_context(candidate_id, agg, results):
            self.contexts.append((candidate_id, results))
            return "context: " + ", ".join(r["label"] for r in results)

        async def no_sleep(_seconds):
            return None

        fake_persist = types.ModuleType("persist")
        fake_persist.persist_frontier = mock.AsyncMock()
        fake_preflight = types.SimpleNamespace(preflight_ollama=lambda *_: None, preflight_stack=lambda *_: None)
        patches = [
            mock.patch.object(sys, "argv", ["meta_harness.py", "--auto-propose", "--iterations", str(len(search_means)), "--candidate-id", "cand"]),
            mock.patch.dict(sys.modules, {"persist": fake_persist, "preflight_ollama": fake_preflight, "preflight_stack": fake_preflight}),
            mock.patch.object(meta_harness, "_apply_ollama_chat_model_env", lambda: None),
            mock.patch.object(meta_harness, "select_eval_tasks", lambda args: make_tasks(tasks)),
            mock.patch.object(meta_harness, "run_iteration", fake_run_iteration),
            mock.patch.object(meta_harness, "HARNESS_ROOT", self.harness_root),
            mock.patch.object(meta_harness, "CANDIDATES_DIR", self.candidates),
            mock.patch.object(meta_harness, "record_measured_change", lambda *a, **k: None),
            mock.patch.object(meta_harness, "log_candidate", lambda *a, **k: None),
            mock.patch.object(meta_harness, "update_frontier", lambda *a, **k: []),
            mock.patch.object(meta_harness, "build_proposer_context", fake_context),
            mock.patch.object(meta_harness, "evaluated_model", lambda: None),
            mock.patch.object(meta_harness, "_git_head", lambda: None),
            mock.patch.object(meta_harness.asyncio, "sleep", no_sleep),
            mock.patch("proposer.auto_propose_and_apply", fake_auto_propose),
        ]
        out = StringIO()
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        try:
            with redirect_stdout(out), redirect_stderr(out):
                asyncio.run(meta_harness.main())
        except RuntimeError:
            if raise_after_iteration is None:
                raise
        return out.getvalue()


class AutoProposeLoopTests(LoopHarness):
    def test_a_worse_edit_is_reverted_and_a_better_one_is_kept_and_proposed_review_only(self) -> None:
        # iteration 0: unmutated; 1: better on search (kept); 2 and 3: not better than 0.7 (reverted)
        output = self.run_loop([0.5, 0.7, 0.6, 0.65], [0.6, 0.6, 0.1, 0.6])
        self.assertIn("Reverted", output)
        self.assertEqual(
            self.file_when_proposing,
            [ORIGINAL, ORIGINAL + b"// mutation 1\n", ORIGINAL + b"// mutation 1\n"],
            "each proposal starts from the last accepted file, so a rejected edit never carries over",
        )
        self.assertEqual(self.target.read_bytes(), ORIGINAL, "the live file is always restored on exit")
        patch = (self.candidates / "cand" / "accepted.patch").read_text()
        self.assertIn("+// mutation 1", patch)
        self.assertNotIn("mutation 2", patch, "the reverted edit is not in the proposal")
        self.assertNotIn("mutation 3", patch)
        self.assertIn("review-only, not applied", output)

    def test_an_edit_that_fails_held_out_is_not_proposed(self) -> None:
        output = self.run_loop([0.5, 0.7], [0.6, 0.4])
        self.assertFalse((self.candidates / "cand" / "accepted.patch").exists())
        self.assertIn("Nothing proposed", output)
        self.assertIn("held-out mean fell", output)
        self.assertEqual(self.target.read_bytes(), ORIGINAL)

    def test_nothing_proposed_when_no_edit_beats_the_baseline(self) -> None:
        output = self.run_loop([0.5, 0.5, 0.4], [0.6, 0.9, 0.9])
        self.assertFalse((self.candidates / "cand" / "accepted.patch").exists())
        self.assertIn("Nothing proposed", output)
        self.assertEqual(self.target.read_bytes(), ORIGINAL)

    def test_the_file_is_restored_when_an_iteration_raises(self) -> None:
        self.run_loop([0.5, 0.7, 0.9], [0.6, 0.6, 0.6], raise_after_iteration=2)
        self.assertEqual(self.target.read_bytes(), ORIGINAL)

    def test_too_few_tasks_to_hold_out_says_so_and_still_restores(self) -> None:
        output = self.run_loop([0.5, 0.7], [0.0, 0.0], tasks=3)
        self.assertIn("no held-out check will run", output)
        self.assertIn("no held-out tasks, so this patch was not checked on unseen tasks", output)
        self.assertEqual(self.target.read_bytes(), ORIGINAL)

    def test_held_out_tasks_never_reach_the_proposer_context(self) -> None:
        self.run_loop([0.5, 0.7, 0.8], [0.6, 0.6, 0.6])
        _, held = meta_harness.split_holdout(make_tasks(8))
        self.assertTrue(self.contexts)
        for _candidate, results in self.contexts:
            labels = {r["label"] for r in results}
            self.assertEqual(labels & {t["label"] for t in held}, set())


class RunIterationHoldoutTests(unittest.TestCase):
    def test_held_out_rows_stay_out_of_the_files_the_proposer_reads(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tasks = make_tasks(8)
            _, held = meta_harness.split_holdout(tasks)
            held_labels = frozenset(t["label"] for t in held)

            async def fake_bounded(tasks_, **kwargs):
                results_dir = root / "candidates" / "c1" / "results"
                results_dir.mkdir(parents=True, exist_ok=True)
                rows = []
                for t in tasks_:
                    (results_dir / f"{t['label']}.ndjson").write_text("{}\n")
                    rows.append({"label": t["label"], "persona": "cto", "score": 0.0 if t["label"] in held_labels else 1.0})
                return rows

            fake_persist = types.ModuleType("persist")
            fake_persist.persist_eval_run = mock.AsyncMock()
            fake_flash = types.ModuleType("flash_evolve_eval")
            fake_flash.run_eval_tasks_bounded = fake_bounded
            with mock.patch.object(meta_harness, "CANDIDATES_DIR", root / "candidates"), \
                 mock.patch.object(meta_harness, "snapshot_harness", lambda d: None), \
                 mock.patch.object(meta_harness, "emit_company_os_refiner_artifacts", lambda d: None), \
                 mock.patch.dict(sys.modules, {"persist": fake_persist, "flash_evolve_eval": fake_flash}), \
                 redirect_stdout(StringIO()):
                data = asyncio.run(meta_harness.run_iteration("c", "c1", tasks, heldout_labels=held_labels))

            cand = root / "candidates" / "c1"
            self.assertEqual(data["agg"]["mean_score"], 1.0, "the aggregate is search tasks only")
            self.assertEqual(data["heldout_agg"]["mean_score"], 0.0)
            self.assertEqual({r["label"] for r in json.loads((cand / "results.json").read_text())} & held_labels, set())
            self.assertEqual({p.stem for p in (cand / "results").glob("*.ndjson")} & held_labels, set())
            self.assertEqual({p.stem for p in (cand / "heldout").glob("*.ndjson")}, held_labels)
            self.assertNotIn("0.0", json.dumps(json.loads((cand / "summary.json").read_text())["scores"]))


if __name__ == "__main__":
    unittest.main()
