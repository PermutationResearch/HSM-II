"""Shared helpers for the gskill trial: workspace copies and pytest outcome parsing."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
from pathlib import Path

SUITE_DIR = "scripts/meta-harness"
PYTEST_ARGS = ["-q", "-rA", "-p", "no:cacheprovider", "--timeout", "60", SUITE_DIR]
_OUTCOME = re.compile(r"^(PASSED|FAILED|ERROR) (\S+)")


def copy_workspace(base: Path, dest: Path, venv: Path) -> None:
    """Copy the clean base tree to dest and link the shared venv as dest/.venv."""
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(base, dest, ignore=shutil.ignore_patterns("__pycache__", ".pytest_cache"))
    (dest / ".venv").symlink_to(venv)


def run_suite(workspace: Path, timeout: int = 240) -> tuple[dict[str, str], str]:
    """Run the meta-harness suite; return ({nodeid: outcome}, combined output)."""
    env = dict(os.environ, PYTHONDONTWRITEBYTECODE="1")
    try:
        proc = subprocess.run(
            [str(workspace / ".venv" / "bin" / "python"), "-m", "pytest", *PYTEST_ARGS],
            cwd=workspace,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=env,
        )
        output = proc.stdout + proc.stderr
    except subprocess.TimeoutExpired as exc:
        output = f"pytest timed out after {timeout}s\n{exc.stdout or ''}"
        return {}, output
    outcomes: dict[str, str] = {}
    for line in output.splitlines():
        match = _OUTCOME.match(line)
        if match:
            status, nodeid = match.groups()
            # A subtest failure and its parent can both report; failure wins.
            if outcomes.get(nodeid) not in ("FAILED", "ERROR"):
                outcomes[nodeid] = status
    return outcomes, output


def passing(outcomes: dict[str, str]) -> set[str]:
    return {node for node, status in outcomes.items() if status == "PASSED"}


_BLOCK_HEADER = re.compile(r"^_+ (.+?) _+$")


def failure_excerpt(output: str, workspace: Path, nodeids: list[str] | None = None, max_lines: int = 18) -> str:
    """First failure block for one of nodeids (any failure if None), scratch path stripped."""
    lines = output.splitlines()
    wanted = {node.split("::")[-1].split("[")[0] for node in nodeids or []}
    headers = [(i, m.group(1)) for i, line in enumerate(lines) if (m := _BLOCK_HEADER.match(line))]
    start = None
    for i, title in headers:
        if not wanted or title.split(".")[-1].split(" ")[0].split("[")[0] in wanted:
            start = i
            break
    if start is None:
        block = lines[-max_lines:]
    else:
        end = next(
            (j for j in range(start + 1, len(lines)) if _BLOCK_HEADER.match(lines[j]) or lines[j].startswith("====")),
            len(lines),
        )
        block = lines[start:end]
        error_lines = [i for i, line in enumerate(block) if line.startswith("E ")]
        if error_lines and len(block) > max_lines:
            first = max(0, error_lines[0] - 6)
            block = block[:1] + block[first : first + max_lines - 1]
    return "\n".join(block[:max_lines]).replace(str(workspace) + "/", "")
