"""Run one bug-fix task with headless Claude Code and grade it.

The skill under test is written to the task workspace as CLAUDE.md, the same
transfer path gskill uses for Claude Code. An empty skill means no CLAUDE.md
(the baseline arm).

The agent is confined: edits are auto-accepted only inside the workspace
(acceptEdits), Bash is limited to running pytest with the workspace venv and a
few read-only commands, and anything else is denied in print mode.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import time
import uuid
from pathlib import Path

from common import SUITE_DIR, copy_workspace, failure_excerpt, passing, run_suite

AGENT_TOOLS = "Bash,Read,Edit,Write,Glob,Grep"
ALLOWED_TOOLS = [
    "Read", "Edit", "Write", "Glob", "Grep",
    "Bash(.venv/bin/python -m pytest:*)",
    "Bash(ls:*)", "Bash(grep:*)", "Bash(sed -n:*)", "Bash(head:*)", "Bash(tail:*)", "Bash(wc:*)",
]
TASK_PROMPT = """{statement}

The repository is in the current directory. Run the tests with:

    .venv/bin/python -m pytest -q -p no:cacheprovider {suite}

Fix the bug, then stop."""


def _claude_cmd(model: str, prompt: str) -> list[str]:
    return [
        "claude", "-p", prompt,
        "--model", model,
        "--output-format", "stream-json", "--verbose",
        "--permission-mode", "acceptEdits",
        "--tools", AGENT_TOOLS,
        "--allowedTools", *ALLOWED_TOOLS,
        "--setting-sources", "project",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--no-session-persistence",
        "--no-chrome",
    ]


def _summarize_stream(raw: str) -> dict:
    """Compact trace from stream-json: tool calls in order plus the result record."""
    calls: list[str] = []
    result: dict = {}
    for line in raw.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if event.get("type") == "assistant":
            for block in event.get("message", {}).get("content", []):
                if block.get("type") != "tool_use":
                    continue
                args = block.get("input", {})
                detail = args.get("command") or args.get("file_path") or args.get("pattern") or ""
                calls.append(f"{block.get('name')}: {str(detail)[:160]}")
        elif event.get("type") == "result":
            result = event
    return {
        "tool_calls": calls,
        "final_message": str(result.get("result", ""))[:800],
        "num_turns": result.get("num_turns"),
        "cost_usd": result.get("total_cost_usd"),
        "permission_denials": len(result.get("permission_denials") or []),
    }


def run_task(task: dict, skill: str, *, base: Path, venv: Path, base_pass: set[str], work_root: Path,
             model: str = "haiku", timeout: int = 480, keep: bool = False) -> tuple[float, dict]:
    workspace = work_root / f"{task['instance_id']}-{uuid.uuid4().hex[:8]}"
    copy_workspace(base, workspace, venv)
    mutated_files = task.get("mutated_files") or {task["file"]: task["mutated_source"]}
    for rel, source in mutated_files.items():
        (workspace / rel).write_text(source)
    if skill.strip():
        (workspace / "CLAUDE.md").write_text("# Skills for this repository\n\n" + skill.strip() + "\n")

    prompt = TASK_PROMPT.format(statement=task["problem_statement"], suite=SUITE_DIR)
    started = time.monotonic()
    timed_out = False
    try:
        proc = subprocess.run(_claude_cmd(model, prompt), cwd=workspace, capture_output=True, text=True,
                              timeout=timeout, env=dict(os.environ, PYTHONDONTWRITEBYTECODE="1"))
        raw = proc.stdout
    except subprocess.TimeoutExpired as exc:
        timed_out = True
        raw = exc.stdout.decode() if isinstance(exc.stdout, bytes) else (exc.stdout or "")
    elapsed = time.monotonic() - started
    trace = _summarize_stream(raw)

    # Grade on pristine tests: restore every test module the agent may have touched.
    suite = base / SUITE_DIR
    for test_file in suite.glob("test_*.py"):
        shutil.copy2(test_file, workspace / SUITE_DIR / test_file.name)
    stray_conftest = workspace / SUITE_DIR / "conftest.py"
    if stray_conftest.exists() and not (suite / "conftest.py").exists():
        stray_conftest.unlink()
    outcomes, output = run_suite(workspace)
    now_pass = passing(outcomes)
    f2p = set(task["FAIL_TO_PASS"])
    still_failing = sorted(f2p - now_pass)
    regressions = sorted((base_pass - f2p) - now_pass)
    source_changed = any((workspace / rel).read_text() != source for rel, source in mutated_files.items())

    if not outcomes:
        status = "suite_error"
    elif still_failing:
        status = "f2p_failed" if source_changed else "bugged_file_untouched"
    elif regressions:
        status = "p2p_regression"
    else:
        status = "all_passed"
    score = 1.0 if status == "all_passed" else 0.0

    feedback = {"Status": status, "Elapsed seconds": round(elapsed), "Timed out": timed_out,
                "Permission denials": trace["permission_denials"]}
    if score == 0.0:
        feedback["Still failing"] = still_failing[:5]
        feedback["Regressions"] = regressions[:5]
        feedback["Test output"] = failure_excerpt(output, workspace, still_failing or regressions)
    info = {
        "Input": {"task": task["instance_id"], "problem_statement": task["problem_statement"][:600]},
        "Agent trace": {"tool_calls": trace["tool_calls"][:45], "final_message": trace["final_message"]},
        "Feedback": feedback,
        "scores": {"correctness": score},
        "_meta": {"num_turns": trace["num_turns"], "cost_usd": trace["cost_usd"], "elapsed": elapsed,
                  "n_tool_calls": len(trace["tool_calls"]), "skill_chars": len(skill), "timed_out": timed_out},
    }
    if not keep:
        shutil.rmtree(workspace, ignore_errors=True)
    return score, info
