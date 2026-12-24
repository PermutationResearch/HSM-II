"""Tests for the zerolang hand-written routine pilot."""
import json
import random
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import rules
import zerolang
from benchmark import grade, score

CLI = Path(__file__).with_name("zerolang.py")
M64 = 2**64 - 1


def can_run_x86():
    try:
        return subprocess.run([*zerolang.x86_runner(), "-c", "pass"], check=False, timeout=60).returncode == 0
    except (ValueError, OSError, subprocess.SubprocessError):
        return False


class OracleTests(unittest.TestCase):
    def test_oracles_reproduce_zerolang_public_tests(self):
        for name, (_, oracle, _, _) in zerolang.ROUTINES.items():
            cases = list(zerolang.public_cases(zerolang.HERE, name))
            self.assertGreater(len(cases), 0, name)
            for data, seed, expected in cases:
                with self.subTest(name=name, data=data.hex()[:16], seed=seed):
                    self.assertEqual(oracle(data, seed), expected)

    def test_reference_rules_match_oracles_for_new_seeds(self):
        rng = random.Random(7)
        for _, routines, _ in zerolang.SETS.values():
            for name, (_, oracle, make_seed, reference) in routines.items():
                seed = make_seed(rng)
                with self.subTest(name=name, seed=seed):
                    expected = [oracle(bytes((x & 255, x >> 8)), seed) for x in range(zerolang.SIZE)]
                    self.assertEqual(rules.evaluate(reference(seed=seed), zerolang.SIZE, zerolang.NODES,
                                                    zerolang.BITS, zerolang.SHIFT), expected)

    def test_pilot_limits_admit_64_bit_wraparound_and_default_limits_do_not(self):
        rule = "m = (1 << 64) - 1\nreturn ((x + m) * 14313749767032793493) & m"
        truth = [((x + M64) * 14313749767032793493) & M64 for x in range(zerolang.SIZE)]
        pilot = {"query": 0, "instructions": [], "bits": zerolang.BITS, "shift": zerolang.SHIFT}
        self.assertTrue(grade(pilot, truth, {"rule": rule})["recovered"])
        default = grade({"query": 0, "instructions": []}, truth, {"rule": rule})
        self.assertFalse(default["recovered"])
        self.assertIn("shift outside 0..63", default["error"])

    def test_tampered_code_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / "zerolang"
            shutil.copytree(zerolang.HERE, copy)
            path = copy / "crc32" / "code.hex"
            path.write_text(path.read_text().replace("20 83 b8 ed", "20 83 b8 ee"))
            with self.assertRaisesRegex(ValueError, "pinned digest"):
                zerolang.code_bytes(copy, "crc32", zerolang.ROUTINES["crc32"][0])


@unittest.skipUnless(can_run_x86(), "needs an x86-64 host or Rosetta, plus cc and objdump")
class NativeTests(unittest.TestCase):
    def test_each_set_builds_scores_exact_control_and_hides_routine_names(self):
        for routine_set, (_, routines, _) in zerolang.SETS.items():
            with self.subTest(routine_set=routine_set), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp) / "pilot"
                subprocess.run([sys.executable, CLI, root, "--seed", "11", "--set", routine_set],
                               check=True)
                result = score(root, root / "control-exact.json", "exact")
                self.assertEqual(result["totals"], {"predicted": 4, "recovered": 4, "cited": 4})
                text = (root / "plain-1.txt").read_text()
                self.assertEqual(text.count(" query="), 4)
                packet = (root / "plain.json").read_text()
                for name in routines:
                    self.assertNotIn(name, text + packet)
                grader = json.loads((root / "grader.json").read_text())
                self.assertEqual(list(grader["provenance"]["families"].values()), list(routines))


if __name__ == "__main__":
    unittest.main()
