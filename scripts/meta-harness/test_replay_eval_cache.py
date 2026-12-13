"""Offline regression tests. All cache mutations stay in test-owned copies."""

import ast
import io
import json
import socket
import tempfile
import unittest
from contextlib import redirect_stdout, redirect_stderr
from pathlib import Path
from unittest.mock import patch

import replay_eval_cache as replay


class ReplayTests(unittest.TestCase):
    def invoke(self, cache, *, paper=False, score="0.7", finalize="0.75"):
        suite = ["--paper-smoke"] if paper else ["--tasks", "8"]
        log = io.StringIO()
        with (
            redirect_stderr(log),
            redirect_stdout(log),
            patch.object(
                socket.socket,
                "connect",
                side_effect=AssertionError("unexpected network"),
            ),
        ):
            result = replay.main(
                [
                    *suite,
                    "--cache",
                    str(cache),
                    "--min-mean-score",
                    score,
                    "--min-finalize-rate",
                    finalize,
                ]
            )
        return result, log.getvalue()

    def test_fixed_suite_order_matches_live_runner_without_starting_it(self):
        source = Path(__file__).with_name("meta_harness.py")
        constants = {}
        for node in ast.parse(source.read_text(encoding="utf-8")).body:
            if isinstance(node, ast.Assign):
                name = getattr(node.targets[0], "id", None)
            elif isinstance(node, ast.AnnAssign):
                name = getattr(node.target, "id", None)
            else:
                continue
            if name in {"EVAL_TASKS", "PAPER_ALIGNED_SMOKE_LABELS"}:
                constants[name] = ast.literal_eval(node.value)
        self.assertEqual(
            tuple(t["label"] for t in constants["EVAL_TASKS"]), replay.TASKS
        )
        self.assertEqual(constants["PAPER_ALIGNED_SMOKE_LABELS"], replay.PAPER_SMOKE)

    def test_latest_failed_finalizers_do_not_count_as_success(self):
        for paper, score, limit in [(True, 0.45, "0.6"), (False, 0.469, "0.7")]:
            with self.subTest(paper=paper):
                code, log = self.invoke(
                    replay.CACHE,
                    paper=paper,
                    score=limit,
                    finalize="0.65" if paper else "0.75",
                )
                self.assertEqual(code, 1)
                summary = json.loads(log.splitlines()[0])
                self.assertEqual(summary["tasks"], 3 if paper else 8)
                self.assertEqual(summary["errors"], 1)
                self.assertEqual(summary["mean_score"], score)
                self.assertEqual(summary["finalize_rate"], 0)
                self.assertEqual(summary["completed_finalizer_calls"], 0)

    def test_historical_positive_keeps_failures_in_the_denominator(self):
        good = replay.CACHE.with_name("positive.json")
        code, log = self.invoke(good, score="0.787", finalize="0.75")
        self.assertEqual(code, 0)
        report = json.loads(log)
        self.assertEqual(report["tasks"], 8)
        self.assertEqual(report["errors"], 2)
        self.assertEqual(self.invoke(good, score="0.788")[0], 1)
        self.assertEqual(self.invoke(good, finalize="0.751")[0], 1)
        code, log = self.invoke(good, paper=True, score="1", finalize="1")
        self.assertEqual(code, 0)
        self.assertEqual(json.loads(log)["tasks"], 3)

    def test_missing_or_invalid_cache_fails_without_echoing_content(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "cache.json"
            self.assertEqual(self.invoke(path)[0], 2)
            for text in ("", "not-json", "[]", '{"version":1,"version":1,"turns":[]}'):
                path.write_text(text, encoding="utf-8")
                self.assertEqual(self.invoke(path)[0], 2)
            for change in (
                lambda turns: turns.pop(),
                lambda turns: turns[7].update(slot=1),
                lambda turns: turns[7]["events"].pop(),
                lambda turns: turns[7]["events"][-1].update(reply="do-not-print"),
                lambda turns: turns[7]["events"][-1].update(chars=True),
                lambda turns: turns[7]["events"][-1].update(kind="unknown"),
            ):
                doc = json.loads(replay.CACHE.read_text(encoding="utf-8"))
                change(doc["turns"])
                path.write_text(json.dumps(doc), encoding="utf-8")
                code, log = self.invoke(path, paper=True)
                self.assertEqual(code, 2, "even unselected turns must validate")
                self.assertNotIn("do-not-print", log)

    def test_nonfinite_thresholds_cannot_disable_the_gate(self):
        for score in ("nan", "inf", "-1", "1.01"):
            with self.assertRaises(SystemExit) as error:
                self.invoke(replay.CACHE, score=score)
            self.assertEqual(error.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
