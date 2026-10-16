#!/usr/bin/env python3
"""SessionStart(compact) hook: name the AGENTS.md files to reread after compaction.

Bead hsm-flywheel-guide-adoption-ydfh.3. After compaction an agent works from a
summary, which keeps the gist of the instruction files but not their exact
rules. This hook prints a short list of the AGENTS.md files that govern the
paths in play, so the next step rereads them. It names files; it never inlines
them (context cost).

Which files:
- every AGENTS.md between the repository root and each path in play, where the
  paths in play are the working directory plus the files `git status` reports
  changed (the edits this session is making);
- the root AGENTS.md for Codex. Claude Code reloads the root CLAUDE.md and its
  imports from disk after compaction
  (https://code.claude.com/docs/en/prompt-caching.md), and this repo's
  CLAUDE.md imports `@AGENTS.md`, so for Claude the root file is skipped while
  that import is present. Closer AGENTS.md files are read mid-session, so they
  survive compaction only as summary text; they are always listed.

Both harnesses fire SessionStart with `source: "compact"` after compaction and
add plain stdout to the model context:
- Claude Code: https://code.claude.com/docs/en/hooks.md (SessionStart matcher
  `compact`).
- Codex CLI 0.160.0: codex-rs/hooks/src/events/session_start.rs
  (SessionStartSource::Compact; plain stdout becomes developer context).

Governed tasks (operating rule "memory loss", docs/company-os/OPERATING_RULES.md):
when the session holds a Company OS task (HSM_TASK_ID and the governed hook
context are set) and the source is compact, resume, or clear, the hook also
reports the wipe to Company OS and prints the task's current ledger state, read
back through the agent-hooks state-readback endpoint. Until a readback follows
a reported wipe, Company OS refuses the agent's governed tool calls on that
task, so a failed readback here is recovered by the PreToolUse hook.

Fail-safe: any error prints nothing and exits 0. A reminder hook must never
block a session from starting.

Usage (from hook config): post_compact_reread.py --harness claude|codex
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

MAX_CHANGED_PATHS = 500
MAX_LISTED = 12
GIT_TIMEOUT_S = 5


def git(args: list[str], cwd: Path) -> str | None:
    try:
        result = subprocess.run(
            ["git", *args], cwd=cwd, capture_output=True, text=True, timeout=GIT_TIMEOUT_S
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    return result.stdout if result.returncode == 0 else None


def changed_paths(root: Path) -> list[str]:
    out = git(["status", "--porcelain=v1", "-z", "--untracked-files=normal"], root)
    if not out:
        return []
    entries = out.split("\0")
    paths: list[str] = []
    index = 0
    while index < len(entries) and len(paths) < MAX_CHANGED_PATHS:
        entry = entries[index]
        index += 1
        if len(entry) < 4:
            continue
        status, path = entry[:2], entry[3:]
        paths.append(path)
        if "R" in status or "C" in status:
            index += 1  # -z puts the rename source in the next field
    return paths


def root_is_reloaded_by_claude(root: Path) -> bool:
    try:
        text = (root / "CLAUDE.md").read_text(encoding="utf-8", errors="replace")
    except OSError:
        return False
    return any(line.strip() == "@AGENTS.md" for line in text.splitlines())


def instruction_files(root: Path, cwd: Path, harness: str) -> list[str]:
    in_play = [cwd]
    in_play += [root / path for path in changed_paths(root)]
    found: list[str] = []
    seen: set[Path] = set()
    for target in in_play:
        try:
            rel = target.resolve().relative_to(root)
        except ValueError:
            continue
        directory = rel if (root / rel).is_dir() else rel.parent
        chain = [Path(*directory.parts[:depth]) for depth in range(1, len(directory.parts) + 1)]
        for part in chain:
            candidate = root / part / "AGENTS.md"
            if candidate not in seen and candidate.is_file():
                seen.add(candidate)
                found.append(str(part / "AGENTS.md"))
    found.sort()
    root_agents = root / "AGENTS.md"
    if root_agents.is_file() and not (harness == "claude" and root_is_reloaded_by_claude(root)):
        found.insert(0, "AGENTS.md")
    return found


def render(files: list[str]) -> str:
    shown = files[:MAX_LISTED]
    lines = [
        "Context was just compacted. The summary keeps the gist of these instruction files "
        "but not their exact rules. Reread each one before your next edit or command:",
        *[f"- {path}" for path in shown],
    ]
    if len(files) > len(shown):
        lines.append(f"- ...and {len(files) - len(shown)} more AGENTS.md files under changed paths")
    return "\n".join(lines)


def governed_readback(payload: dict) -> str:
    source = payload.get("source")
    if source not in ("compact", "resume", "clear") or not os.environ.get("HSM_TASK_ID", "").strip():
        return ""
    import company_os_governance_hook as governance

    if governance.hook_mode() == "off":
        return ""
    session_id = payload.get("session_id")
    try:
        governance.report_context_reset(source, session_id)
        state = governance.read_back_state(session_id)
    except governance.HookRefusal as exc:
        return (
            f"Company OS state readback failed after the context {source} ({exc}). "
            "Governed tool calls on this task are refused until the task state is read back."
        )
    return (
        f"Context was reset ({source}). Before doing anything, read the task's current "
        "Company OS state, read back from the ledger:\n" + governance.render_state(state)
    )


def main(argv: list[str], stdin: str) -> str:
    parser = argparse.ArgumentParser()
    parser.add_argument("--harness", choices=["claude", "codex"], required=True)
    args = parser.parse_args(argv)
    payload = json.loads(stdin) if stdin.strip() else {}
    sections = [governed_readback(payload)]
    if payload.get("source") == "compact":
        cwd = Path(payload.get("cwd") or os.getcwd())
        top = git(["rev-parse", "--show-toplevel"], cwd)
        if top:
            root = Path(top.strip()).resolve()
            files = instruction_files(root, cwd, args.harness)
            sections.append(render(files) if files else "")
    return "\n\n".join(section for section in sections if section)


if __name__ == "__main__":
    try:
        text = main(sys.argv[1:], sys.stdin.read())
    except (Exception, SystemExit):  # noqa: BLE001 - fail-safe by contract, see docstring
        text = ""
    if text:
        print(text)
    sys.exit(0)
