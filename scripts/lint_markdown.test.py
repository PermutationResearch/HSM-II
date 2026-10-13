#!/usr/bin/env python3
"""Focused regression tests for repository Markdown lint semantics."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT_PATH = Path(__file__).with_name("lint_markdown.py")
SPEC = importlib.util.spec_from_file_location("lint_markdown", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
LINTER = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = LINTER
SPEC.loader.exec_module(LINTER)


class MarkdownLintTests(unittest.TestCase):
    path = LINTER.REPO_ROOT / "docs" / "fixture.md"

    def test_title_accepts_yaml_frontmatter_followed_by_h1(self) -> None:
        lines = ["---", "kind: decision", "---", "", "# Decision"]
        self.assertEqual(LINTER.lint_titles(self.path, lines), [])

    def test_title_ignores_leading_html_comments_after_frontmatter(self) -> None:
        lines = [
            "---",
            "marp: true",
            "---",
            "<!-- deck authoring note -->",
            "<!-- multiline",
            "note -->",
            "# Deck title",
        ]
        self.assertEqual(LINTER.lint_titles(self.path, lines), [])

    def test_title_rejects_unterminated_yaml_frontmatter(self) -> None:
        issues = LINTER.lint_titles(self.path, ["---", "kind: decision", "# Wrong"])
        self.assertEqual(len(issues), 1)
        self.assertIn("unterminated YAML frontmatter", issues[0].message)

    def test_title_rejects_non_h1_content_after_frontmatter(self) -> None:
        issues = LINTER.lint_titles(
            self.path, ["---", "kind: decision", "---", "", "Not a title"]
        )
        self.assertEqual([(issue.line, issue.message) for issue in issues], [
            (5, "first content line must be a '# Title' heading")
        ])

    def test_nested_shorter_fence_does_not_close_outer_fence(self) -> None:
        lines = [
            "````markdown",
            "```hsm-workflow",
            "<Sequence />",
            "```",
            "````",
        ]
        issues, saw_unlabeled = LINTER.lint_unlabeled_fences(
            self.path, lines, set()
        )
        self.assertEqual(issues, [])
        self.assertFalse(saw_unlabeled)

    def test_unlabeled_fence_is_reported(self) -> None:
        issues, saw_unlabeled = LINTER.lint_unlabeled_fences(
            self.path, ["```", "example", "```"], set()
        )
        self.assertEqual(len(issues), 1)
        self.assertTrue(saw_unlabeled)

    def test_cli_help_does_not_run_lint(self) -> None:
        result = subprocess.run(
            [sys.executable, str(SCRIPT_PATH), "--help"],
            capture_output=True, text=True, check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("usage:", result.stdout)
        self.assertNotIn("Markdown lint", result.stdout)

    def test_cli_checks_only_explicit_files(self) -> None:
        with tempfile.TemporaryDirectory(dir=LINTER.REPO_ROOT) as directory:
            selected = Path(directory) / "selected.md"
            selected.write_text("# Valid fixture\n", encoding="utf-8")
            (Path(directory) / "unselected.md").write_text(
                "Invalid sibling\n", encoding="utf-8"
            )
            result = subprocess.run(
                [sys.executable, str(SCRIPT_PATH), str(selected)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("Markdown lint passed.", result.stdout)

    def test_cli_reports_invalid_selected_markdown(self) -> None:
        with tempfile.TemporaryDirectory(dir=LINTER.REPO_ROOT) as directory:
            selected = Path(directory) / "selected.md"
            selected.write_text("Invalid title\n", encoding="utf-8")
            result = subprocess.run(
                [sys.executable, str(SCRIPT_PATH), str(selected)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn(
                f"{selected.relative_to(LINTER.REPO_ROOT)}:1: first content line",
                result.stdout,
            )


if __name__ == "__main__":
    unittest.main()
