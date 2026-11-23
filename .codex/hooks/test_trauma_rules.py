#!/usr/bin/env python3
"""The repository's command blocks in .cass/traumas.jsonl, judged as an agent meets them.

HSM_TRAUMA_RULES_FILE points the suite at a candidate rule file instead of the
tracked one, so a proposed rule can be checked before it is applied.
"""

from __future__ import annotations

import io
import json
import os
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import company_os_governance_hook as hook
import trauma_guard

REPO_ROOT = Path(__file__).resolve().parents[2]
RULES_FILE = Path(os.environ.get("HSM_TRAUMA_RULES_FILE") or REPO_ROOT / ".cass" / "traumas.jsonl")


def load_rules() -> dict[str, dict]:
    rules = {}
    for line in RULES_FILE.read_text(encoding="utf-8").splitlines():
        if line.strip():
            rule = json.loads(line)
            rules[rule["id"]] = rule
    return rules


def make_checkout(root: Path, linked: bool) -> Path:
    """A directory that looks like a primary checkout (.git dir) or a linked worktree (.git file)."""
    marker = root / ".git"
    if linked:
        marker.write_text("gitdir: /elsewhere/.git/worktrees/x\n", encoding="utf-8")
    else:
        marker.mkdir()
    nested = root / "src" / "deep"
    nested.mkdir(parents=True)
    return nested


class TraumaRuleTests(unittest.TestCase):
    rules = load_rules()

    def assert_rule(self, rule_id: str, blocked: list[str], allowed: list[str], cwd: str | None = None):
        self.assertTrue(rule_id in self.rules, f"{rule_id} is missing from {RULES_FILE}")
        rule = [self.rules[rule_id]]
        for command in blocked:
            self.assertIsNotNone(trauma_guard.check_command(command, rule, cwd), f"{rule_id} should block: {command}")
        for command in allowed:
            self.assertIsNone(trauma_guard.check_command(command, rule, cwd), f"{rule_id} should allow: {command}")

    def test_raw_br_mutations_are_blocked_and_reads_are_not(self):
        self.assert_rule(
            "trauma-raw-br-mutation-2026-10-17",
            blocked=[
                "br close hsm-1",
                "cd .beads && br update hsm-1 --status closed",
                "br --db .beads/beads.db create 'title' -t task",
                "br dep add hsm-1 hsm-2",
                "br comments add hsm-1 'note'",
                "/Users/cno/.local/bin/br reopen hsm-1",
                "br sync --flush-only",
                "br doctor --repair",
                "br gate report hsm-1",
                "br epic close-eligible",
                "echo $(br q 'quick')",
            ],
            allowed=[
                "br show hsm-1",
                "br ready --json",
                "br list --status open",
                "br dep tree hsm-1",
                "br sync --status",
                "br doctor",
                "br gate list",
                "node scripts/br-governed.mjs close hsm-1",
                "git commit -m 'fix br close handling'",
            ],
        )

    def test_bare_pre_commit_is_blocked_and_file_scoped_runs_are_not(self):
        self.assert_rule(
            "trauma-bare-pre-commit-2026-10-17",
            blocked=[
                "pre-commit run",
                "pre-commit run --all-files",
                "pre-commit run --from-ref origin/main --to-ref HEAD",
                "cd web && pre-commit run ruff",
                "SKIP=gitleaks pre-commit run",
            ],
            allowed=[
                "pre-commit run --files src/lib.rs",
                "pre-commit install",
                "bash scripts/check-before-commit.sh src/lib.rs",
            ],
        )

    def test_skipping_or_repointing_hooks_is_blocked(self):
        self.assert_rule(
            "trauma-skip-hooks-2026-10-17",
            blocked=[
                "git commit --no-verify -m x",
                "git commit -n -m x",
                "git -C /tmp/wt commit -n",
                "git push --no-verify origin HEAD",
                "git -c core.hooksPath=/dev/null commit -m x",
                "git config core.hooksPath .githooks",
                "git config --unset core.hooksPath",
            ],
            allowed=[
                "git commit -m 'never use --no-verify'",
                "git commit --amend --no-edit",
                "git commit -m x",
                "git push -n origin HEAD",
                "git config --get core.hooksPath",
            ],
        )

    def test_skip_hook_flags_after_quoted_arguments_are_blocked_but_mentions_pass(self):
        self.assert_rule(
            "trauma-skip-hooks-2026-10-17",
            blocked=[
                'git commit -m "msg" --no-verify',
                "git commit -m 'msg' -n",
                'git push origin "feature" --no-verify',
                'bash -c "git commit --no-verify -m x"',
                "git commit -F - --no-verify <<'EOF'\nmsg\nEOF",
            ],
            allowed=[
                'echo "git commit --no-verify"',
                'grep -rn "git commit --no-verify" docs',
                "git commit -F - <<'EOF'\nnever run git commit --no-verify\nEOF",
                "ls  # git commit --no-verify",
                'git log --grep="--no-verify"',
            ],
        )

    def test_skip_hook_flags_after_a_heredoc_message_or_in_quoted_words_are_blocked(self):
        # The usual commit idiom puts a heredoc inside "$(...)"; its newlines and quoted
        # delimiter must not hide a flag that follows. A quoted single word is still that word.
        self.assert_rule(
            "trauma-skip-hooks-2026-10-17",
            blocked=[
                "git commit -m \"$(cat <<'EOF'\nsubject\n\nbody\nEOF\n)\" --no-verify",
                "git commit -m \"$(cat <<'EOF'\nsubject\nEOF\n)\" -n",
                'git -c "core.hooksPath=/dev/null" commit -m x',
                "git -c 'core.hooksPath=/tmp/no hooks' commit -m x",
                'git commit "--no-verify" -m x',
                "git commit '-n' -m x",
            ],
            allowed=[
                "git commit -m \"$(cat <<'EOF'\nsubject\n\nnever run git commit --no-verify\nEOF\n)\"",
                'git commit -m "$(echo -n subject)"',
                'git commit -m "$(printf %s subject)" --amend',
                "git commit -m 'never pass -n here'",
            ],
        )

    def test_raw_br_in_executed_text_is_blocked_but_mentions_pass(self):
        self.assert_rule(
            "trauma-raw-br-mutation-2026-10-17",
            blocked=[
                "bash -c 'br close hsm-1'",
                'sh -c "cd .beads && br reopen hsm-1"',
                'echo "$(br update hsm-1 --status closed)"',
                'echo "`br close hsm-1`"',
                "bash <<'EOF'\nbr close hsm-1\nEOF",
            ],
            allowed=[
                "git commit -F - <<'EOF'\nbr close hsm-1 by hand was wrong\nEOF",
                'rg "br update" scripts',
                "echo 'next: br close hsm-1'",
            ],
        )

    def test_heredoc_bodies_count_unless_they_feed_a_data_sink(self):
        self.assert_rule(
            "trauma-skip-hooks-2026-10-17",
            blocked=[
                # Written as a script, or fed to an interpreter: the body is code.
                "cat > run.sh <<'EOF'\ngit commit --no-verify -m x\nEOF",
                "cat > .githooks/pre-commit <<'EOF'\ngit commit --no-verify -m x\nEOF",
                "cat <<'EOF' | bash\ngit commit --no-verify -m x\nEOF",
                "python3 - <<'PY'\nimport os\nos.system('git commit --no-verify -m x')\nPY",
            ],
            allowed=[
                "cat > notes.md <<'EOF'\nnever run git commit --no-verify\nEOF",
                "gh pr create --body-file - <<'EOF'\nwe stopped using git commit --no-verify\nEOF",
            ],
        )

    def test_worktree_destroying_git_commands_are_blocked_but_mentions_pass(self):
        self.assert_rule(
            "trauma-git-worktree-destroy-2026-08-19",
            blocked=[
                "git reset --hard",
                "git checkout -- .",
                "git clean -fd",
                "bash -c 'git reset --hard HEAD~1'",
            ],
            allowed=[
                'git commit -m "explain why git reset --hard is banned"',
                "git checkout -b feature",
                "git reset --soft HEAD~1",
            ],
        )

    def test_broad_staging_is_blocked_in_the_shared_checkout_only(self):
        rule_id = "trauma-broad-staging-shared-checkout-2026-10-17"
        broad = [
            "git add -A",
            "git add .",
            "git add --all",
            "git add -u",
            "cd web && git add -A",
            "git commit -am 'x'",
            "git commit -a -m x",
        ]
        narrow = [
            "git add src/lib.rs",
            "git add ./src/lib.rs",
            "git add -p src/lib.rs",
            "git commit -m 'add all the things'",
            "git commit --amend",
        ]
        with tempfile.TemporaryDirectory() as shared, tempfile.TemporaryDirectory() as worktree:
            self.assert_rule(rule_id, broad, narrow, str(make_checkout(Path(shared), linked=False)))
            self.assert_rule(rule_id, [], broad + narrow, str(make_checkout(Path(worktree), linked=True)))


class TraumaScopeTests(unittest.TestCase):
    scoped = {"id": "scoped", "status": "active", "scope": "shared_checkout", "pattern": r"\bdanger\b"}
    unscoped = {"id": "unscoped", "status": "active", "pattern": r"\bdanger\b"}

    def test_scoped_rule_skips_linked_worktrees_and_unscoped_rule_does_not(self):
        with tempfile.TemporaryDirectory() as shared, tempfile.TemporaryDirectory() as worktree:
            shared_cwd = str(make_checkout(Path(shared), linked=False))
            worktree_cwd = str(make_checkout(Path(worktree), linked=True))
            self.assertIsNotNone(trauma_guard.check_command("danger", [self.scoped], shared_cwd))
            self.assertIsNone(trauma_guard.check_command("danger", [self.scoped], worktree_cwd))
            self.assertIsNotNone(trauma_guard.check_command("danger", [self.unscoped], worktree_cwd))
            self.assertIsNotNone(trauma_guard.check_command("danger", [self.scoped]))

    def test_pre_tool_hook_judges_the_scope_from_the_hook_input_cwd(self):
        with tempfile.TemporaryDirectory() as shared, tempfile.TemporaryDirectory() as worktree:
            for root, linked, denied in ((shared, False, True), (worktree, True, False)):
                data = {
                    "tool_name": "Bash",
                    "tool_input": {"command": "danger"},
                    "cwd": str(make_checkout(Path(root), linked)),
                }
                output = io.StringIO()
                with patch.object(trauma_guard, "load_traumas", return_value=[self.scoped]), redirect_stdout(output):
                    hook.pre_tool(data, "off")
                self.assertEqual('"deny"' in output.getvalue(), denied, f"linked={linked}: {output.getvalue()!r}")


if __name__ == "__main__":
    unittest.main()
