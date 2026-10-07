"""Tests for the reality-check helpers in flywheel.py.

Run: python3 .claude/skills/flywheel-review/test_flywheel.py
"""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import flywheel  # noqa: E402


class SplitCriteria(unittest.TestCase):
    def test_list_items_become_criteria(self):
        text = "1. Mode documented.\n2. Tests cover the forward check.\n- One real epic is run."
        self.assertEqual(
            flywheel.split_criteria(text),
            ["Mode documented.", "Tests cover the forward check.", "One real epic is run."],
        )

    def test_prose_splits_on_semicolons_and_sentences(self):
        text = "Check green on main; crate tests green; outputs recorded here. Atlas entry removed."
        self.assertEqual(
            flywheel.split_criteria(text),
            ["Check green on main", "crate tests green", "outputs recorded here.", "Atlas entry removed."],
        )

    def test_literal_backslash_n_is_a_newline(self):
        self.assertEqual(flywheel.split_criteria("- a\\n- b"), ["a", "b"])

    def test_empty_text_has_no_criteria(self):
        self.assertEqual(flywheel.split_criteria(""), [])


class AcceptanceText(unittest.TestCase):
    def test_field_wins(self):
        self.assertEqual(flywheel.acceptance_text({"acceptance_criteria": "x", "description": ""}), "x")

    def test_falls_back_to_description_section(self):
        issue = {"description": "Goal.\\n\\n## Acceptance Criteria\\n\\nEvery mutation is receipt-backed.\\n## Notes\\nignored"}
        self.assertEqual(flywheel.acceptance_text(issue), "Every mutation is receipt-backed.")


class EpicDescendants(unittest.TestCase):
    def test_walks_parent_child_only_and_drops_tombstones(self):
        def child(i):
            return {"id": i, "dependency_type": "parent-child"}

        issues = {
            "e": {"id": "e", "status": "open",
                  "dependents": [child("e.10"), child("e.2"), child("e.3"), {"id": "x", "dependency_type": "blocks"}]},
            "e.2": {"id": "e.2", "status": "closed", "dependents": [child("e.2.1")]},
            "e.2.1": {"id": "e.2.1", "status": "open"},
            "e.3": {"id": "e.3", "status": "tombstone"},
            "e.10": {"id": "e.10", "status": "open"},
            "x": {"id": "x", "status": "open"},
        }
        got = [i["id"] for i in flywheel.epic_descendants("e", issues.get)]
        self.assertEqual(got, ["e.2", "e.2.1", "e.10"], "numeric order, grandchildren kept, blocks edge excluded")


if __name__ == "__main__":
    unittest.main()
