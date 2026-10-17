#!/usr/bin/env python3
"""
Dynamic Trauma Guard for Project Hot Stove.
Reads from ~/.cass-memory/traumas.jsonl and .cass/traumas.jsonl to enforce safety.
"""
import json
import sys
import re
import os
import stat
from pathlib import Path

GLOBAL_TRAUMA_FILE = Path.home() / ".cass-memory" / "traumas.jsonl"
MAX_TRAUMA_FILE_BYTES = 1_048_576


def read_pinned_bounded_text(path):
    """Read one regular file without following a final-component symlink."""
    flags = os.O_RDONLY
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    fd = os.open(path, flags)
    try:
        before = os.fstat(fd)
        if not stat.S_ISREG(before.st_mode) or before.st_size > MAX_TRAUMA_FILE_BYTES:
            raise OSError("trauma source must be a bounded regular file")
        raw = os.read(fd, MAX_TRAUMA_FILE_BYTES + 1)
        after = os.fstat(fd)
        if len(raw) > MAX_TRAUMA_FILE_BYTES:
            raise OSError("trauma source exceeds bounded read limit")
        if (before.st_dev, before.st_ino) != (after.st_dev, after.st_ino):
            raise OSError("trauma source identity changed during read")
        return raw.decode("utf-8")
    finally:
        os.close(fd)


def load_file_traumas(path):
    loaded = []
    try:
        text = read_pinned_bounded_text(path)
    except (OSError, UnicodeDecodeError):
        return loaded
    for line in text.splitlines():
        if not line.strip():
            continue
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(item, dict) and item.get("status") == "active":
            loaded.append(item)
    return loaded

def find_repo_root():
    """Find the root of the current git repository."""
    curr = Path.cwd()
    while curr != curr.parent:
        if (curr / ".git").exists():
            return curr
        curr = curr.parent
    return None

def load_traumas():
    """Load active traumas from global and project storage."""
    traumas = []

    # Load Global
    if GLOBAL_TRAUMA_FILE.exists():
        traumas.extend(load_file_traumas(GLOBAL_TRAUMA_FILE))

    # Load Project
    repo_root = find_repo_root()
    if repo_root:
        repo_file = repo_root / ".cass" / "traumas.jsonl"
        if repo_file.exists():
            traumas.extend(load_file_traumas(repo_file))

    return traumas

def in_linked_worktree(cwd):
    """True when cwd is inside a linked git worktree, whose .git is a file."""
    curr = Path(cwd).resolve()
    for candidate in (curr, *curr.parents):
        marker = candidate / ".git"
        if marker.exists():
            return marker.is_file()
    return False

def applies_in(trauma, cwd):
    """A "shared_checkout" trauma guards the checkout every session shares;
    private worktrees are exempt. An unknown scope applies everywhere."""
    if cwd is None or trauma.get("scope") != "shared_checkout":
        return True
    return not in_linked_worktree(cwd)

def check_command(command, traumas, cwd=None):
    """Check command against trauma patterns."""
    for trauma in traumas:
        if not isinstance(trauma, dict):
            continue
        if not applies_in(trauma, cwd):
            continue

        pattern = trauma.get("pattern")
        if not isinstance(pattern, str) or not pattern:
            continue

        try:
            # Case-insensitive match
            if re.search(pattern, command, re.IGNORECASE):
                return trauma
        except re.error:
            continue
    return None

def main():
    # Read input from Claude/Generic Hook
    try:
        input_data = json.load(sys.stdin)
    except json.JSONDecodeError:
        # Not a JSON hook input, ignore
        sys.exit(0)

    if not isinstance(input_data, dict):
        # Fail open if the hook input isn't the expected object shape
        sys.exit(0)

    # Extract command
    # Claude Code format: {"tool_name": "Bash", "tool_input": {"command": "..."}}
    tool_name = input_data.get("tool_name")
    tool_input = input_data.get("tool_input") or {}
    if not isinstance(tool_input, dict):
        sys.exit(0)
    command = tool_input.get("command")

    # Only check Bash commands
    if tool_name != "Bash" or not isinstance(command, str) or not command:
        sys.exit(0)

    traumas = load_traumas()
    match = check_command(command, traumas, input_data.get("cwd") or os.getcwd())

    if match:
        trigger = match.get("trigger_event")
        if not isinstance(trigger, dict):
            trigger = {}
        msg = trigger.get("human_message") or "You previously caused a catastrophe with this command."
        ref = trigger.get("session_path") or "unknown"
        pattern = match.get("pattern") or "<unknown>"
        trauma_id = match.get("id") or "<unknown>"

        use_emoji = os.environ.get("CASS_MEMORY_NO_EMOJI") is None
        banner = (
            "\U0001F525 HOT STOVE: VISCERAL SAFETY INTERVENTION \U0001F525"
            if use_emoji
            else "[HOT STOVE] VISCERAL SAFETY INTERVENTION"
        )

        # Deny the command
        output = {
            "hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": (
                    f"{banner}\n\n"
                    f"BLOCKED: This pattern matches a registered TRAUMA.\n"
                    f"Pattern: {pattern}\n"
                    f"Reason: {msg}\n"
                    f"Reference: {ref}\n\n"
                    f"If you MUST run this, heal it first with: cm trauma heal {trauma_id}"
                )
            }
        }
        print(json.dumps(output))
        sys.exit(0)

    # Allow
    sys.exit(0)

if __name__ == "__main__":
    main()
