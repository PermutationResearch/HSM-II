#!/usr/bin/env python3
"""Refuse inline fallback model names in Rust code.

A fallback such as `env::var("X").unwrap_or_else(|_| "gpt-4o-mini".into())`
pins one call site to one model, and that site quietly stays behind when the
company moves to a newer model. Last-resort model names belong in
`src/model_config.rs` (`model_config::defaults`), where changing one constant
moves every caller in that role.

Usage: model-fallback-literals.py FILE...   (pre-commit passes staged files)

A line is flagged when it holds a model-looking string literal and either it
or one of the two lines before it contains a fallback construct
(`unwrap_or`, `unwrap_or_else`, `resolve_model_from_env(`). Test modules
(`#[cfg(test)] mod ...` to the end of the file) and test files are skipped,
because tests should pin the exact model they exercise. Add
`// model-literal: allow <reason>` to a line to accept it deliberately.
"""

import re
import sys

ALLOWED_FILES = {"src/model_config.rs"}
TEST_PATH = re.compile(r"(^|/)(tests?|benches|fixtures?)/|(^|/)tests\.rs$|_tests?\.rs$")
FALLBACK = re.compile(r"\bunwrap_or(_else)?\(|resolve_model_from_env\(")
STRING = re.compile(r'"((?:[^"\\]|\\.)*)"')
MODEL = re.compile(
    r"^(?:[\w.-]+/)*"
    r"(?:gpt-\d|o[134](?:-mini)?$|claude-|llama-?\d|qwen\d|gemini-|mistral|mixtral"
    r"|deepseek|kimi-|phi-?\d|gemma\d?[:-])",
    re.IGNORECASE,
)
ALLOW = "model-literal: allow"
TEST_MODULE = re.compile(r"^\s*#\[cfg\(test\)\]\s*$")
MOD_DECL = re.compile(r"^\s*(pub(\([^)]*\))?\s+)?mod\s+\w+")
LOOKBACK = 2


def production_lines(lines):
    """Lines before the first `#[cfg(test)] mod ...` block."""
    for index, line in enumerate(lines):
        if TEST_MODULE.match(line):
            following = next((l for l in lines[index + 1 :] if l.strip()), "")
            if MOD_DECL.match(following):
                return lines[:index]
    return lines


def violations(path, text):
    if path in ALLOWED_FILES or TEST_PATH.search(path):
        return []
    lines = production_lines(text.splitlines())
    found = []
    for index, line in enumerate(lines):
        stripped = line.strip()
        if stripped.startswith("//") or ALLOW in line:
            continue
        window = lines[max(0, index - LOOKBACK) : index + 1]
        if not any(FALLBACK.search(l) for l in window):
            continue
        for match in STRING.finditer(line):
            if MODEL.match(match.group(1)):
                found.append((index + 1, match.group(1)))
    return found


def main(paths):
    failed = False
    for path in paths:
        if not path.endswith(".rs"):
            continue
        try:
            with open(path, encoding="utf-8") as handle:
                text = handle.read()
        except (OSError, UnicodeDecodeError) as error:
            print(f"model-fallback-literals: cannot read {path}: {error}", file=sys.stderr)
            failed = True
            continue
        for line_number, model in violations(path, text):
            failed = True
            print(
                f"{path}:{line_number}: inline fallback model \"{model}\"; "
                "use a constant from model_config::defaults",
                file=sys.stderr,
            )
    if failed:
        print(
            "model-fallback-literals: add or reuse a role in src/model_config.rs "
            f"(or mark a deliberate pin with `// {ALLOW} <reason>`).",
            file=sys.stderr,
        )
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
