"""Tests for the Lua triage scorer."""
import unittest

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


if __name__ == "__main__":
    unittest.main()
