#!/usr/bin/env python3
"""Lint project Markdown hygiene for docs and documentation trees."""

from __future__ import annotations

import re
import sys
from dataclasses import dataclass
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parent.parent
DOC_ROOTS = (REPO_ROOT / "docs", REPO_ROOT / "documentation")
UNLABELED_FENCE_ALLOWLIST = (
    REPO_ROOT / "scripts" / "markdown_unlabeled_fence_allowlist.txt"
)
LINK_PATTERN = re.compile(r"(?<!!)\[[^\]]+\]\(([^)]+)\)")


@dataclass(frozen=True)
class LintIssue:
    path: Path
    line: int
    message: str

    def render(self) -> str:
        rel = self.path.relative_to(REPO_ROOT)
        return f"{rel}:{self.line}: {self.message}"


def iter_markdown_files() -> list[Path]:
    files: list[Path] = []
    for root in DOC_ROOTS:
        if root.exists():
            files.extend(sorted(root.rglob("*.md")))
    return files


def load_allowlist() -> set[str]:
    if not UNLABELED_FENCE_ALLOWLIST.exists():
        return set()
    entries = set()
    for raw in UNLABELED_FENCE_ALLOWLIST.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        entries.add(line)
    return entries


def first_nonempty_line(lines: list[str]) -> tuple[int, str] | None:
    for idx, line in enumerate(lines, start=1):
        if line.strip():
            return idx, line.strip()
    return None


def lint_titles(path: Path, lines: list[str]) -> list[LintIssue]:
    first = first_nonempty_line(lines)
    if first is None:
        return [LintIssue(path, 1, "file is empty; expected a '# Title' heading")]
    line_no, content = first
    if not content.startswith("# "):
        return [LintIssue(path, line_no, "first non-empty line must be a '# Title' heading")]
    return []


def lint_unlabeled_fences(
    path: Path, lines: list[str], allowlist: set[str]
) -> tuple[list[LintIssue], bool]:
    issues: list[LintIssue] = []
    rel = path.relative_to(REPO_ROOT).as_posix()
    in_fence = False
    saw_unlabeled_opening = False
    for line_no, line in enumerate(lines, start=1):
        stripped = line.strip()
        if not stripped.startswith("```"):
            continue
        if not in_fence:
            in_fence = True
            if stripped == "```":
                saw_unlabeled_opening = True
                if rel not in allowlist:
                    issues.append(
                        LintIssue(
                            path,
                            line_no,
                            "unlabeled code fence; specify a language like ```rust or ```text",
                        )
                    )
        else:
            in_fence = False
    return issues, saw_unlabeled_opening


def lint_links(path: Path, lines: list[str]) -> list[LintIssue]:
    issues: list[LintIssue] = []
    text = "\n".join(lines)
    for match in LINK_PATTERN.finditer(text):
        target = match.group(1).strip()
        if not target:
            continue
        if target.startswith("<") and target.endswith(">"):
            target = target[1:-1].strip()
        target = target.split("#", 1)[0].split("?", 1)[0]
        if not target:
            continue
        if "://" in target or target.startswith(("mailto:", "#", "/")):
            continue
        resolved = (path.parent / target).resolve()
        if resolved.exists():
            continue
        line_no = text[: match.start()].count("\n") + 1
        issues.append(LintIssue(path, line_no, f"broken relative link target: {target}"))
    return issues


def lint() -> list[LintIssue]:
    issues: list[LintIssue] = []
    allowlist = load_allowlist()
    stale_allowlist = set(allowlist)
    for path in iter_markdown_files():
        lines = path.read_text(encoding="utf-8", errors="ignore").splitlines()
        issues.extend(lint_titles(path, lines))
        fence_issues, saw_unlabeled = lint_unlabeled_fences(path, lines, allowlist)
        issues.extend(fence_issues)
        issues.extend(lint_links(path, lines))
        rel = path.relative_to(REPO_ROOT).as_posix()
        if saw_unlabeled:
            stale_allowlist.discard(rel)
    for rel in sorted(stale_allowlist):
        issues.append(
            LintIssue(
                REPO_ROOT / rel,
                1,
                "stale allowlist entry; file no longer contains unlabeled code fences",
            )
        )
    return issues


def main() -> int:
    issues = lint()
    if issues:
        print("Markdown lint failed:")
        for issue in issues:
            print(f"  - {issue.render()}")
        return 1
    print("Markdown lint passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
