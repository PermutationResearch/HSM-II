"""Skill routing eval: does a skill load when it should, and why not when it doesn't?

Design: claudedocs/2026-10-17-skill-effectiveness-from-reasoning.md (layers 1-2).

Each run is headless Claude Code in a scratch workspace whose `.claude/skills`
holds every user-level and project skill of this machine as a stub: the real
frontmatter (so the listing Claude sees is the real one, name and
description), with a placeholder body. `--setting-sources project` keeps the
listing to those plus Claude Code's built-in skills, nothing else. Thinking is
requested as summaries (`--thinking-display summarized`; headless runs default
to omitted, empty text). The run stops after a few turns: only the routing
decision is measured. Bash, Edit, Write and the web tools are visible to the
agent but need a permission that print mode never grants, so nothing runs
outside the empty workspace.

Two guards keep the runs inert, learned from the first smoke run: the
workspace lives outside any git repository (inside one, the agent found the
repo and read it), and a project PreToolUse hook blocks Bash, the editing
tools and the web tools before they run (headless Claude Code may still write
into its own scratchpad under /private/tmp/claude-501 without asking). The
agent still sees every tool, so it can choose to act instead of loading a
skill; that choice is what is measured.
"""

from __future__ import annotations

import json
import shutil
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
USER_SKILLS = Path.home() / ".claude" / "skills"
PROJECT_SKILLS = REPO / ".claude" / "skills"
TOOLS = "Skill,Bash,Read,Glob,Grep,Edit,Write,WebFetch,WebSearch,TodoWrite"
WS_ROOT = Path(tempfile.gettempdir()) / "skill-routing-eval-ws"
BLOCK = {
    "hooks": {
        "PreToolUse": [
            {
                "matcher": "Bash|Write|Edit|MultiEdit|NotebookEdit|WebFetch|WebSearch",
                "hooks": [{"type": "command", "command": "echo 'Not available in this evaluation.' >&2; exit 2"}],
            }
        ]
    }
}
STUB = (
    "\nThis is a stand-in for the real skill, loaded by a routing eval. "
    "Tell the user in one sentence that the skill's full instructions are not available here.\n"
)


def frontmatter(path: Path) -> str | None:
    """The text between a SKILL.md's opening and closing `---` lines."""
    lines = path.read_text(errors="ignore").splitlines()
    if not lines or lines[0].strip() != "---":
        return None
    for i, line in enumerate(lines[1:], start=1):
        if line.strip() == "---":
            return "\n".join(lines[1:i])
    return None


def set_description(fm: str, description: str) -> str:
    """The frontmatter with its `description` replaced (a folded or
    multi-line value included). JSON quoting is valid YAML."""
    out: list[str] = []
    skipping = False
    for line in fm.splitlines():
        if line.startswith("description:"):
            out.append("description: " + json.dumps(description, ensure_ascii=False))
            skipping = True
            continue
        if skipping and (line.startswith(" ") or line.startswith("\t") or not line.strip()):
            continue
        skipping = False
        out.append(line)
    return "\n".join(out)


def description_of(name: str) -> str:
    """A skill's description as this machine lists it (user level first)."""
    for root in (USER_SKILLS, PROJECT_SKILLS):
        f = root / name / "SKILL.md"
        if f.is_file():
            fm = frontmatter(f) or ""
            lines = fm.splitlines()
            for i, line in enumerate(lines):
                if line.startswith("description:"):
                    value = line[len("description:"):].strip()
                    rest = [l.strip() for l in lines[i + 1:] if l.startswith((" ", "\t"))]
                    if value in (">", "|", ">-", "|-"):
                        value = " ".join(rest)
                    return value.strip().strip('"').strip("'")
    raise KeyError(name)


def build_workspace(ws: Path, overrides: dict[str, str] | None = None, claude_md: str | None = None) -> int:
    """Fill `ws/.claude/skills` with stubs of every user and project skill.
    A name in both is taken from the user level, as this repo's sessions list
    it. `overrides` maps a skill name to the description to use instead; a
    name that is not one of these skills (a built-in such as dataviz) is
    added as a project skill, which shadows the built-in in the listing.
    `claude_md`, when given, becomes the workspace's CLAUDE.md (the
    instruction-file lever, tested against changing the description).
    Returns the number of skills written."""
    overrides = overrides or {}
    shutil.rmtree(ws, ignore_errors=True)
    skills = ws / ".claude" / "skills"
    skills.mkdir(parents=True)
    (ws / ".claude" / "settings.json").write_text(json.dumps(BLOCK, indent=2))
    if claude_md:
        (ws / "CLAUDE.md").write_text(claude_md.rstrip() + "\n")
    seen: set[str] = set()
    for root in (USER_SKILLS, PROJECT_SKILLS):
        if not root.is_dir():
            continue
        for d in sorted(root.iterdir()):
            f = d / "SKILL.md"
            if d.name.startswith(".") or d.name in seen or not f.is_file():
                continue
            fm = frontmatter(f)
            if fm is None:
                continue
            seen.add(d.name)
            if d.name in overrides:
                fm = set_description(fm, overrides[d.name])
            (skills / d.name).mkdir()
            (skills / d.name / "SKILL.md").write_text(f"---\n{fm}\n---\n{STUB}")
    for name, description in overrides.items():
        if name not in seen:
            seen.add(name)
            (skills / name).mkdir()
            fm = f"name: {name}\ndescription: {json.dumps(description, ensure_ascii=False)}"
            (skills / name / "SKILL.md").write_text(f"---\n{fm}\n---\n{STUB}")
    return len(seen)


def run_one(ws: Path, prompt: str, model: str = "haiku", max_turns: int = 2, timeout: int = 240) -> dict:
    """One headless run; what it loaded, called, thought and said."""
    cmd = [
        "claude", "-p", prompt,
        "--model", model,
        "--thinking-display", "summarized",
        "--output-format", "stream-json", "--verbose",
        "--tools", TOOLS,
        "--max-turns", str(max_turns),
        "--permission-mode", "default",
        "--setting-sources", "project",
        "--strict-mcp-config",
        "--no-session-persistence",
    ]
    try:
        done = subprocess.run(cmd, cwd=ws, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
        raw, code = done.stdout, done.returncode
    except subprocess.TimeoutExpired as e:
        raw, code = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or ""), -1
    return parse_stream(raw) | {"exit": code}


def parse_stream(raw: str) -> dict:
    calls: list[dict] = []
    turn = 0
    message_id = None
    thinking: list[str] = []
    text: list[str] = []
    listed: list[str] = []
    result: dict = {}
    for line in raw.splitlines():
        try:
            e = json.loads(line)
        except json.JSONDecodeError:
            continue
        kind = e.get("type")
        if kind == "system" and e.get("subtype") == "init":
            listed = list(e.get("skills") or [])
        elif kind == "assistant":
            mid = e.get("message", {}).get("id")
            if mid != message_id:
                turn += 1
                message_id = mid
            for b in e.get("message", {}).get("content", []) or []:
                t = b.get("type")
                if t == "tool_use":
                    args = b.get("input") or {}
                    calls.append({"turn": turn, "name": b.get("name"), "skill": args.get("skill"), "detail": str(args)[:200]})
                elif t == "thinking" and (b.get("thinking") or "").strip():
                    thinking.append(b["thinking"].strip())
                elif t == "text" and (b.get("text") or "").strip():
                    text.append(b["text"].strip())
        elif kind == "result":
            result = e
    return {
        # Skills loaded in the first response, before anything else: what the
        # Skill tool itself asks for, and the primary routing signal.
        "first": [c["skill"] for c in calls if c["name"] == "Skill" and c["skill"] and c["turn"] == 1],
        "loaded": [c["skill"] for c in calls if c["name"] == "Skill" and c["skill"]],
        "calls": calls,
        "thinking": thinking,
        "text": text,
        "listed_count": len(listed),
        "listed": listed,
        "result": result.get("subtype"),
        "cost_usd": result.get("total_cost_usd"),
    }
