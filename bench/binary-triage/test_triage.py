"""Tests for the Lua triage scorer and builder."""
import json
import os
import re
import tempfile
import unittest
from pathlib import Path

import build
from score import grade

KEY = {
    "functions": {"str_rep": [0x1000, 0x1100], "luaV_idiv": [0x2000, 0x2040],
                  "luaV_execute": [0x2040, 0x3000], "other": [0x3000, 0x3100]},
    "questions": [
        {"id": "q1", "functions": {"str_rep": ["0x1000", "0x1100"]}, "value": "13"},
        {"id": "q5", "functions": {"luaV_idiv": [], "luaV_execute": []}, "value": "needs a divisor"},
    ],
}


class ScoreTests(unittest.TestCase):
    def test_address_must_fall_inside_an_accepted_function(self):
        totals, results = grade(KEY, {"q1": {"address": "0x10ff", "value": "13"},
                                      "q5": {"address": "0x3000", "value": "needs a divisor"}})
        self.assertTrue(results["q1"]["where"])
        self.assertFalse(results["q5"]["where"], "the first byte after luaV_execute is another function")
        self.assertEqual(results["q5"]["landed_in"], "other")
        self.assertEqual(totals, {"where": 1, "what": 2, "both": 1})

    def test_address_past_the_last_function_lands_nowhere(self):
        _, results = grade(KEY, {"q1": {"address": "0x3100", "value": None}})
        self.assertIsNone(results["q1"]["landed_in"])

    def test_inlined_behaviour_accepts_either_function(self):
        for address in ("0x2000", "0x2fff"):
            with self.subTest(address=address):
                _, results = grade(KEY, {"q5": {"address": address, "value": None}})
                self.assertTrue(results["q5"]["where"])

    def test_values_trim_quotes_but_stay_exact(self):
        _, results = grade(KEY, {"q1": {"address": None, "value": " '13' "},
                                 "q5": {"address": "zz", "value": "Needs a divisor"}})
        self.assertTrue(results["q1"]["what"])
        self.assertFalse(results["q1"]["where"])
        self.assertFalse(results["q5"]["what"], "case differences are wrong answers")
        self.assertIsNone(results["q5"]["landed_in"])

    def test_missing_answers_score_nothing(self):
        totals, _ = grade(KEY, {})
        self.assertEqual(totals, {"where": 0, "what": 0, "both": 0})


TARBALL = os.environ.get("LUA_TARBALL")


@unittest.skipUnless(TARBALL, "set LUA_TARBALL to lua-5.4.9.tar.gz to run the build")
class BuildTests(unittest.TestCase):
    def test_each_set_builds_a_stripped_target_whose_key_differs_from_stock(self):
        for question_set, (questions, _) in build.SETS.items():
            with self.subTest(question_set=question_set), tempfile.TemporaryDirectory() as tmp:
                out = Path(tmp) / "triage"
                build.build(Path(TARBALL), out, "zword", question_set)
                key = json.loads((out / "key.json").read_text())
                self.assertEqual(len(key["questions"]), len(questions))
                self.assertLess(key["text_symbols_left_in_target"], 5)
                for question in key["questions"]:
                    self.assertNotEqual(question["value"], question["stock_value"], question["id"])
                self.assertTrue((out / build.BINARY).is_file())
                for arm in build.TOOLS:
                    task = (out / f"task-{arm}.txt").read_text()
                    self.assertIn(f"./{build.BINARY}", task)
                    self.assertIn("stop and report", task)
                    for question in key["questions"]:
                        leak = re.search(rf"(?<![\w.]){re.escape(question['value'])}(?![\w.])", task)
                        self.assertIsNone(leak, f"{arm} task leaks {question['id']}")
                        for name in question["functions"]:
                            self.assertNotIn(name, task)

    def test_each_patch_anchor_matches_stock_source_once(self):
        for question_set, (questions, _) in build.SETS.items():
            with self.subTest(question_set=question_set), tempfile.TemporaryDirectory() as tmp:
                src = build.extract(Path(TARBALL), Path(tmp))
                patches = [patch for _, _, patch, _, _ in questions]
                build.patch(src, patches)
                with self.assertRaisesRegex(ValueError, "exactly once"):
                    build.patch(src, patches)

    def test_changed_functions_ignores_code_that_only_moved(self):
        with tempfile.TemporaryDirectory() as tmp:
            src = build.extract(Path(TARBALL), Path(tmp) / "src")
            name, old, new = build.INTERNAL[4][2]
            self.assertEqual(build.changed_functions(src, name, old, new, Path(tmp) / "diff"), {"match_class"},
                             "functions after match_class in lstrlib.c move but do not change")


if __name__ == "__main__":
    unittest.main()
