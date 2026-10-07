#!/usr/bin/env python3
"""Tests for post_compact_reread.py, run as the harness runs it: a subprocess
fed SessionStart JSON on stdin.

Run: python3 .codex/hooks/test_post_compact_reread.py
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HOOK = Path(__file__).resolve().parent / "post_compact_reread.py"


def sh(args, cwd):
    subprocess.run(args, cwd=cwd, check=True, capture_output=True)


class PostCompactReread(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name).resolve()
        sh(["git", "init", "-q"], self.root)
        for rel in ["AGENTS.md", "src/AGENTS.md", "src/api/AGENTS.md", "web/AGENTS.md"]:
            (self.root / rel).parent.mkdir(parents=True, exist_ok=True)
            (self.root / rel).write_text("# rules\n")
        (self.root / "CLAUDE.md").write_text("# Claude\n\n@AGENTS.md\n")
        (self.root / "src/api/handler.rs").write_text("fn main() {}\n")
        (self.root / "docs").mkdir()
        (self.root / "docs/readme.md").write_text("x\n")
        sh(["git", "add", "-A"], self.root)
        sh(["git", "-c", "user.email=t@t", "-c", "user.name=t", "commit", "-qm", "init"], self.root)

    def tearDown(self):
        self.tmp.cleanup()

    def run_hook(self, harness, payload, cwd=None):
        result = subprocess.run(
            [sys.executable, str(HOOK), "--harness", harness],
            input=json.dumps(payload),
            capture_output=True,
            text=True,
            cwd=cwd or self.root,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def compact(self, cwd=None):
        return {"hook_event_name": "SessionStart", "source": "compact", "cwd": str(cwd or self.root)}

    def test_lists_closer_agents_for_changed_paths(self):
        (self.root / "src/api/handler.rs").write_text("fn main() { changed(); }\n")
        out = self.run_hook("claude", self.compact())
        self.assertIn("- src/AGENTS.md", out)
        self.assertIn("- src/api/AGENTS.md", out)
        self.assertNotIn("web/AGENTS.md", out, "unchanged areas are not in play")

    def test_claude_skips_root_when_claude_md_imports_it(self):
        (self.root / "src/api/handler.rs").write_text("changed\n")
        out = self.run_hook("claude", self.compact())
        self.assertNotIn("- AGENTS.md\n", out + "\n", "root is reloaded with CLAUDE.md after compaction")

    def test_claude_lists_root_without_the_import(self):
        (self.root / "CLAUDE.md").write_text("# Claude, no import\n")
        out = self.run_hook("claude", self.compact())
        self.assertIn("- AGENTS.md", out)

    def test_codex_always_lists_root(self):
        out = self.run_hook("codex", self.compact())
        self.assertIn("- AGENTS.md", out)

    def test_cwd_counts_as_in_play(self):
        out = self.run_hook("claude", self.compact(cwd=self.root / "web"), cwd=self.root / "web")
        self.assertIn("- web/AGENTS.md", out)

    def test_untracked_and_renamed_paths_count(self):
        (self.root / "web/new.ts").write_text("x\n")
        sh(["git", "mv", "docs/readme.md", "src/readme.md"], self.root)
        out = self.run_hook("claude", self.compact())
        self.assertIn("- web/AGENTS.md", out)
        self.assertIn("- src/AGENTS.md", out)

    def test_other_sources_print_nothing(self):
        (self.root / "src/api/handler.rs").write_text("changed\n")
        for source in ["startup", "resume", "clear", "fork"]:
            payload = dict(self.compact(), source=source)
            self.assertEqual(self.run_hook("codex", payload), "", source)

    def test_clean_tree_at_root_prints_nothing_for_claude(self):
        self.assertEqual(self.run_hook("claude", self.compact()), "")

    def test_outside_git_and_bad_input_fail_safe(self):
        with tempfile.TemporaryDirectory() as plain:
            self.assertEqual(self.run_hook("codex", self.compact(cwd=Path(plain)), cwd=plain), "")
        result = subprocess.run(
            [sys.executable, str(HOOK), "--harness", "claude"],
            input="{not json", capture_output=True, text=True, cwd=self.root,
        )
        self.assertEqual((result.returncode, result.stdout), (0, ""))
        result = subprocess.run(
            [sys.executable, str(HOOK)], input="{}", capture_output=True, text=True, cwd=self.root,
        )
        self.assertEqual(result.returncode, 0, "a missing --harness must not block session start")


if __name__ == "__main__":
    unittest.main()
