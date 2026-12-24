"""Tests for the public rules, scoring and hard packet interfaces."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import rules
from benchmark import grade
from choice import questions
from local_model import prompt

CLI = Path(__file__).with_name("benchmark.py")


class RuleTests(unittest.TestCase):
    def test_local_state_resets_and_loop_obeys_break_and_continue(self):
        rule = """total = 0
for i in range(1, 10):
    if i > x:
        break
    if i % 2 == 0:
        continue
    total = total+i
return total"""
        self.assertEqual(rules.evaluate(rule, 6), [0, 1, 1, 4, 4, 9])

    def test_rejects_out_of_grammar_programs(self):
        for body in ["return open('foo')", "return x.real", "return x << 64",
                     "for i in range(65):\n    x = i\nreturn x",
                     "for i in range(2):\n    for j in range(2):\n        return x",
                     "if x < 0:\n    return print(x)\nreturn 1"]:
            with self.subTest(body=body), self.assertRaises(ValueError):
                rules.evaluate(body, 2)

    def test_one_bad_endpoint_is_a_behavioral_miss(self):
        row = grade({"query": 0, "instructions": []}, list(range(4096)),
                    {"prediction": 0, "rule": "return min(4094,x)"})
        self.assertTrue(row["predicted"])
        self.assertIsNone(row["error"])
        self.assertEqual(row["matches"], 4095)
        self.assertEqual(row["first_mismatch"], {"x": 4095, "expected": 4095, "actual": 4094})

    def test_invalid_rule_has_no_counterexample(self):
        row = grade({"query": 0, "instructions": []}, list(range(4096)),
                    {"rule": "return (x ? 1 : 0);"})
        self.assertIsNotNone(row["error"])
        self.assertIsNone(row["first_mismatch"])

    def test_correct_rule_does_not_mask_bad_prediction(self):
        row = grade({"query": 20, "instructions": []}, list(range(4096)),
                    {"prediction": 23, "rule": "return x"})
        self.assertTrue(row["recovered"])
        self.assertFalse(row["predicted"])


class NativeTests(unittest.TestCase):
    def test_seeded_native_build_and_single_case_delivery(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "hard"
            subprocess.run([sys.executable, CLI, "build", root, "--hard", "--seed", "49"], check=True)
            data = json.loads((root / "grader.json").read_text())
            self.assertEqual(len(data["cases"]), 16)
            for i, name in enumerate(data["cases"]):
                with self.subTest(name=name):
                    query = prompt(root, "plain", i)
                    self.assertEqual(query.count(" query="), 1)
                    self.assertIn(f"{name} query={data['cases'][name]['query']}", query)
                    self.assertEqual(len(data["truth"][name]), 4096)
                    self.assertNotIn("uint64_t probe(", query)
            items = list(questions(data))
            self.assertEqual(sorted(q[1] for q in items), sorted("ABCD"*4))
            for name, key, options in items:
                self.assertEqual(len(set(options)), 4)
                x = data["cases"][name]["query"]
                self.assertEqual(options["ABCD".index(key)], data["truth"][name][x])


if __name__ == "__main__":
    unittest.main()
