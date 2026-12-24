"""The only simulated service is Ollama. The integration test runs real GEPA."""
import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

import autoresearch
from benchmark import write_json
from research_cases import digest, families, load_split
from research_run import BASE, Run, assess, message
from research_report import alias_diagnostic, report


class FixtureTests(unittest.TestCase):
    def test_no_function_family_repeats(self):
        splits = families()
        names = [name for split in splits.values() for name, _, _ in split]
        self.assertEqual(len(names), len(set(names)))

    def test_only_extra_evidence_is_pseudocode(self):
        case = dict(instructions=[dict(address="0x34", offset=52, hex="01", asm="ret")],
                    zword=dict(pseudocode="example inference"), query=17, title="PRIVATE",
                    truth=[999999])
        plain = message(case, "plain", BASE)
        self.assertNotIn("PRIVATE", plain)
        self.assertNotIn("999999", plain)
        self.assertIn("0x34 52 01 ret", plain)
        self.assertEqual(plain, message(case, "zword", BASE).replace("example inference\n", ""))

    def test_alias_diagnostic_preserves_strict_scores(self):
        case = dict(instructions=[], query=0, truth=list(range(4096)))
        result = dict(response=json.dumps({"rule": "return x0"}), done_reason="stop")
        row = dict(name="identity", **assess(case, result))
        alias_diagnostic([row], {"identity":case})
        self.assertEqual(row["matches"], 0)
        self.assertEqual(row["alias_matches"], 4096)
        self.assertEqual(row["answer"]["rule"], "return x0")

    def test_truncation_is_not_a_semantic_failure(self):
        case = dict(instructions=[], query=0, truth=list(range(4096)))
        row = assess(case, dict(done_reason="length", response='{"rule":'))
        self.assertEqual(row["error"], "truncated")
        self.assertIsNone(row["first_mismatch"])
        self.assertEqual(row["score"], 0)


class FakeOllama(Run):
    def api(self, endpoint, data=None):
        if endpoint == "tags":
            return {"models": [{"name": self.model, "digest": "test"}]}
        if endpoint == "version":
            return {"version": "test"}
        if "instruction" in data["format"]["properties"]:
            value = {"instruction": "Always give a return statement."}
        else:
            correct = data["prompt"].endswith("Always give a return statement.")
            value = {"rule": "return x" if correct else "return 9"}
        return dict(done=True, done_reason="stop", model=self.model, response=json.dumps(value),
                    prompt_eval_count=123, eval_count=15)


@unittest.skipUnless(importlib.util.find_spec("gepa"), "install requirements-gepa.txt for GEPA")
class SearchTests(unittest.TestCase):
    def test_search_freezes_before_holdout_and_rejects_an_altered_case(self):
        with tempfile.TemporaryDirectory() as temp, contextlib.redirect_stdout(io.StringIO()):
            root = Path(temp)
            cases = root/"cases"
            cases.mkdir()
            splits = {}
            for split in ("train", "validation", "test"):
                name = split+"-01"
                sample = dict(name=name, title=split, instructions=[], query=1, truth=list(range(4096)),
                              zword=dict(pseudocode=split+"-inference"))
                splits[split] = [dict(name=name, sha256=digest(sample))]
                write_json(cases/(name+".json"), sample)
            write_json(cases/"manifest.json", dict(splits=splits))
            run = FakeOllama(root, "local", 11434)
            autoresearch.search(run, 1)
            for call in (root/"calls").glob("*.json"):
                self.assertNotIn("test-inference", call.read_text())
            frozen = json.loads((root/"frozen.json").read_text())
            self.assertNotEqual(frozen["arms"]["gepa"], BASE)
            self.assertFalse(json.loads((root/"decisions.json").read_text())[0]["keep"])
            autoresearch.test(run)
            rows = json.loads((root/"test-local.json").read_text())["rows"]
            report(root)
            summary = json.loads((root/"summary.json").read_text())
            self.assertEqual(summary["local"]["unique_calls"], 4)
            self.assertEqual(len(rows), 6)
            self.assertEqual(sum(row["recovered"] for row in rows), 4)
            with self.assertRaisesRegex(ValueError, "frozen"):
                autoresearch.search(run, 1)
            write_json(cases/"test-01.json", {})
            with self.assertRaisesRegex(ValueError, "fixture changed"):
                list(load_split(cases, "test"))
