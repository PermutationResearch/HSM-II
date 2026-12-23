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

# Text that a shell runs as code even though it is quoted or fed on stdin.
_SHELL = r"(?:\S*/)?(?:ba|z|da|k)?sh"
_EXEC_QUOTE = re.compile(r"(?:^|[\s;&|(`])(?:" + _SHELL + r"(?:\s+-[A-Za-z]+)*\s+-[A-Za-z]*c[A-Za-z]*|eval)\s*$")
_HEREDOC = re.compile(r"<<(-?)\s*(['\"]?)([A-Za-z0-9_.-]+)\2")
_INTERPRETER = r"(?:\S*/)?(?:(?:ba|z|da|k)?sh|python[\d.]*|node|deno|bun|ruby|perl|osascript)"
_PIPE_TO_INTERPRETER = re.compile(r"\|\s*(?:\S+=\S+\s+)*" + _INTERPRETER + r"(?=\s|$)")
_SHELL_NAME = r"(?:ba|z|da|k)?sh"
_PIPE_TO_SHELL = re.compile(r"\|\s*(?:\S+=\S+\s+)*(?:\S*/)?" + _SHELL_NAME + r"(?=\s|$)")
# A quoted string that is one plain shell word, and the key of a quoted assignment.
_QUOTED_WORD = re.compile(r"[\w.,:/@%+=~-]+")
_QUOTED_ASSIGNMENT = re.compile(r"[A-Za-z_][\w.-]*=")
_DATA_FILE = re.compile(r"\.(?:md|markdown|txt|rst|json|jsonl|ya?ml|toml|csv|tsv|html|xml|log|patch|diff|sql|ini|cfg)$", re.IGNORECASE)


def _heredoc_mode(command, start, end):
    """How a heredoc body is judged: "data" (ignored), "shell" (as shell code), or "raw" (as text).

    Only clear data sinks are ignored: git (commit -F -) and gh, and cat/tee writing to
    stdout or a data file. A body fed to a shell or written to a script is shell code; a
    body fed to any other program (python, node, ...) is judged as raw text.
    """
    line_start = command.rfind("\n", 0, start) + 1
    line_end = command.find("\n", end)
    before, after = command[line_start:start], command[end:len(command) if line_end == -1 else line_end]
    words = re.split(r"\|\||&&|[;|(]", before)[-1].split()
    while words and re.match(r"^\w+=", words[0]):
        words.pop(0)
    consumer = words[0].rsplit("/", 1)[-1] if words else ""
    if _PIPE_TO_INTERPRETER.search(after):
        return "shell" if _PIPE_TO_SHELL.search(after) else "raw"
    if re.fullmatch(_SHELL_NAME, consumer):
        return "shell"
    if consumer in ("git", "gh"):
        return "data"
    if consumer in ("cat", "tee"):
        targets = re.findall(r">>?\s*(\S+)", before + after)
        if consumer == "tee":
            targets += [w for w in words[1:] if not w.startswith("-")]
        if all(_DATA_FILE.search(target) for target in targets):
            return "data"
        return "shell"
    return "raw"


def _matching_paren(text, open_index):
    depth = 0
    for index in range(open_index, len(text)):
        if text[index] == "(":
            depth += 1
        elif text[index] == ")":
            depth -= 1
            if depth == 0:
                return index
    return len(text) - 1


def shell_visible(command):
    """The parts of a shell command that run, with data blanked out.

    Quoted strings become `_q_`, heredoc bodies and `#` comments are dropped, so a
    commit message or grep pattern that only mentions a command does not match it.
    A quoted single word is still that word to the program (`"--no-verify"`), so it
    stays, and so does the `key=` of a quoted assignment (`'core.hooksPath=/a b'`).
    Code inside quotes stays visible: the script given to `sh -c` or `eval` in place,
    and `$(...)` and backticks in double quotes as statements after the command, so a
    heredoc message inside `"$(...)"` cannot split the command from its later flags.
    A heredoc fed to a shell stays visible too.
    """
    out = []
    deferred = []  # visible code of substitutions inside double quotes
    pending = []  # heredoc (delimiter, strip_tabs, mode) opened on the current line
    i, n = 0, len(command)

    def emit_quoted(content, substitutions=()):
        if _EXEC_QUOTE.search("".join(out)):
            out.append(" ; " + shell_visible(content) + " ; ")
            return
        if _QUOTED_WORD.fullmatch(content):
            out.append(content)
        else:
            assignment = _QUOTED_ASSIGNMENT.match(content)
            out.append((assignment.group(0) if assignment else "") + "_q_")
        for sub in substitutions:
            deferred.append(shell_visible(sub[2:-1] if sub.startswith("$(") else sub[1:-1]))

    while i < n:
        ch = command[i]
        if ch == "\\" and i + 1 < n:
            out.append(command[i:i + 2])
            i += 2
        elif ch == "\n":
            out.append("\n")
            i += 1
            for delimiter, strip_tabs, mode in pending:
                while i < n:
                    end = command.find("\n", i)
                    line = command[i:] if end == -1 else command[i:end]
                    i = n if end == -1 else end + 1
                    if (line.lstrip("\t") if strip_tabs else line) == delimiter:
                        break
                    if mode == "shell":
                        out.append("; " + shell_visible(line) + "\n")
                    elif mode == "raw":
                        out.append("; " + line + "\n")
            pending = []
        elif command.startswith("<<", i) and not command.startswith("<<<", i) and _HEREDOC.match(command, i):
            match = _HEREDOC.match(command, i)
            pending.append((match.group(3), bool(match.group(1)), _heredoc_mode(command, i, match.end())))
            out.append(command[i:match.end()])
            i = match.end()
        elif ch == "#" and (not out or "".join(out)[-1:] in " \t\n;&|("):
            end = command.find("\n", i)
            i = n if end == -1 else end
        elif ch == "'" or command.startswith("$'", i):
            start = i + (2 if ch == "$" else 1)
            end = command.find("'", start)
            end = n if end == -1 else end
            emit_quoted(command[start:end])
            i = end + 1
        elif ch == '"':
            j, inner, substitutions = i + 1, [], []
            while j < n and command[j] != '"':
                if command[j] == "\\" and j + 1 < n:
                    inner.append(command[j:j + 2])
                    j += 2
                elif command.startswith("$(", j):
                    k = _matching_paren(command, j + 1)
                    substitutions.append(command[j:k + 1])
                    inner.append(command[j:k + 1])
                    j = k + 1
                elif command[j] == "`":
                    k = command.find("`", j + 1)
                    k = n - 1 if k == -1 else k
                    substitutions.append(command[j:k + 1])
                    inner.append(command[j:k + 1])
                    j = k + 1
                else:
                    inner.append(command[j])
                    j += 1
            emit_quoted("".join(inner), substitutions)
            i = j + 1
        else:
            out.append(ch)
            i += 1
    return "".join(out) + "".join("\n; " + code for code in deferred)


def check_command(command, traumas, cwd=None):
    """Check the shell-visible form of command against trauma patterns."""
    command = shell_visible(command)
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
