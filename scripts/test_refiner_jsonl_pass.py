#!/usr/bin/env python3
"""Unit + integration checks for scripts/refiner-jsonl-pass.py (stdlib only)."""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
SCRIPT = REPO / "scripts" / "refiner-jsonl-pass.py"

# Import pure functions from the script under test
import importlib.util

_spec = importlib.util.spec_from_file_location("refiner_jsonl_pass", SCRIPT)
assert _spec and _spec.loader
_mod = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_mod)

extract_tool_name = _mod.extract_tool_name
failure_signatures = _mod.failure_signatures


def _row(**kwargs) -> dict:
    base = {
        "task_id": "t1",
        "turn_index": 0,
        "session": 0,
        "requires_recall": False,
        "response": '{"tool":"noop","parameters":{}}',
        "latency_ms": 1,
        "prompt_tokens": 0,
        "completion_tokens": 0,
        "keyword_score": 0.5,
        "llm_calls": 1,
        "rubric_composite": 0.8,
        "error": None,
        "tool_check_applicable": False,
        "tool_pass": None,
    }
    base.update(kwargs)
    return base


class TestExtractTool(unittest.TestCase):
    def test_plain_json(self) -> None:
        self.assertEqual(extract_tool_name('{"tool":"x","parameters":{}}'), "x")

    def test_fenced(self) -> None:
        text = 'Here\n```json\n{"tool":"y","parameters":{}}\n```'
        self.assertEqual(extract_tool_name(text), "y")

    def test_regex_fallback(self) -> None:
        self.assertEqual(extract_tool_name('blah "tool": "z" blah'), "z")


class TestFailureSignatures(unittest.TestCase):
    def test_tool_loop(self) -> None:
        r = _row(response='{"tool":"same","parameters":{}}')
        w = [r, r, r]
        s = failure_signatures(w, f=3)
        self.assertTrue(any(x.startswith("loop:tool=same") for x in s))

    def test_tool_fault_counts(self) -> None:
        w = [
            _row(error="boom"),
            _row(tool_check_applicable=True, tool_pass=False),
        ]
        s = failure_signatures(w, f=10)
        self.assertIn("tool_fault:error_rows=1", s)
        self.assertIn("tool_fault:tool_pass_false_rows=1", s)

    def test_low_quality_mean(self) -> None:
        w = [_row(rubric_composite=0.1), _row(rubric_composite=0.2)]
        s = failure_signatures(w, f=10)
        self.assertTrue(any(x.startswith("low_quality:mean_rubric") for x in s))


def _run_script(jsonl: Path, out: Path, *extra: str) -> subprocess.CompletedProcess[str]:
    out.mkdir(parents=True, exist_ok=True)
    cmd = [sys.executable, str(SCRIPT), str(jsonl), "--out-dir", str(out), *extra]
    return subprocess.run(cmd, capture_output=True, text=True, cwd=str(REPO))


class TestIntegration(unittest.TestCase):
    def test_gate_w10_f50_first_at_60(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = Path(td)
            jl = tdir / "turns_hsm.jsonl"
            lines = [_row(turn_index=i, response="{}") for i in range(60)]
            jl.write_text("\n".join(json.dumps(x) for x in lines) + "\n")
            out = tdir / "out"
            r = _run_script(jl, out)
            self.assertEqual(r.returncode, 0, r.stderr)
            files = sorted(out.glob("harness_delta_*.json"))
            names = [f.name for f in files]
            self.assertEqual(names, ["harness_delta_60.json"], f"got {names}")

    def test_dry_run_no_files(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = Path(td)
            jl = tdir / "t.jsonl"
            jl.write_text(
                "\n".join(json.dumps(_row(turn_index=i)) for i in range(7)) + "\n"
            )
            out = tdir / "out"
            r = _run_script(jl, out, "--W", "2", "--F", "5", "--dry-run")
            self.assertEqual(r.returncode, 0)
            self.assertFalse(list(out.iterdir()))
            self.assertIn("dry-run", r.stdout)

    def test_bad_json_exits_1(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = Path(td)
            jl = tdir / "bad.jsonl"
            jl.write_text("not json\n")
            r = _run_script(jl, tdir / "out")
            self.assertEqual(r.returncode, 1)

    def test_missing_file_exits_2(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            r = _run_script(Path(td) / "nope.jsonl", Path(td) / "out")
            self.assertEqual(r.returncode, 2)

    def test_delta_schema(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            tdir = Path(td)
            jl = tdir / "turns_hsm.jsonl"
            lines = []
            for i in range(7):
                lines.append(_row(turn_index=i))
            jl.write_text("\n".join(json.dumps(x) for x in lines) + "\n")
            out = tdir / "out"
            r = _run_script(jl, out, "--W", "2", "--F", "5")
            self.assertEqual(r.returncode, 0, r.stderr)
            p = out / "harness_delta_7.json"
            self.assertTrue(p.is_file())
            d = json.loads(p.read_text())
            self.assertEqual(d.get("schema"), "hsm.harness_delta.v1")
            self.assertIn("failure_signatures", d)
            self.assertIn("prompt_patch", d)


if __name__ == "__main__":
    unittest.main()
