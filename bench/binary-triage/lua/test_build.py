"""Tests for the Lua triage builder. They need the Lua source archive."""
import json
import os
import re
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import build  # noqa: E402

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
