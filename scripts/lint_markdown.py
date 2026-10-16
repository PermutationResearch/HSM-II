#!/usr/bin/env python3
"""Lint project Markdown hygiene for docs and documentation trees."""

from __future__ import annotations

import argparse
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
FENCE_PATTERN = re.compile(r"^(`{3,}|~{3,})(.*)$")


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
    in_html_comment = False
    for idx, line in enumerate(lines, start=1):
        content = line.strip()
        if in_html_comment:
            if "-->" in content:
                in_html_comment = False
            continue
        if content.startswith("<!--"):
            if "-->" not in content[4:]:
                in_html_comment = True
            continue
        if content:
            return idx, content
    return None


def lint_titles(path: Path, lines: list[str]) -> list[LintIssue]:
    first = first_nonempty_line(lines)
    if first is None:
        return [LintIssue(path, 1, "file is empty; expected a '# Title' heading")]
    line_no, content = first
    if content == "---":
        closing_index = next(
            (
                index
                for index in range(line_no, len(lines))
                if lines[index].strip() == "---"
            ),
            None,
        )
        if closing_index is None:
            return [
                LintIssue(
                    path,
                    line_no,
                    "unterminated YAML frontmatter; expected a closing '---'",
                )
            ]
        content_first = first_nonempty_line(lines[closing_index + 1 :])
        if content_first is None:
            return [
                LintIssue(
                    path,
                    closing_index + 2,
                    "expected a '# Title' heading after YAML frontmatter",
                )
            ]
        relative_line_no, content = content_first
        line_no = closing_index + 1 + relative_line_no
    if not content.startswith("# "):
        return [
            LintIssue(
                path,
                line_no,
                "first content line must be a '# Title' heading",
            )
        ]
    return []


def lint_unlabeled_fences(
    path: Path, lines: list[str], allowlist: set[str]
) -> tuple[list[LintIssue], bool]:
    issues: list[LintIssue] = []
    rel = path.relative_to(REPO_ROOT).as_posix()
    opening_marker: str | None = None
    saw_unlabeled_opening = False
    for line_no, line in enumerate(lines, start=1):
        stripped = line.strip()
        match = FENCE_PATTERN.match(stripped)
        if match is None:
            continue
        marker, info = match.groups()
        if opening_marker is None:
            opening_marker = marker
            if not info.strip():
                saw_unlabeled_opening = True
                if rel not in allowlist:
                    issues.append(
                        LintIssue(
                            path,
                            line_no,
                            "unlabeled code fence; specify a language like ```rust or ```text",
                        )
                    )
        elif (
            marker[0] == opening_marker[0]
            and len(marker) >= len(opening_marker)
            and not info.strip()
        ):
            opening_marker = None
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


def lint(paths: list[Path] | None = None) -> list[LintIssue]:
    issues: list[LintIssue] = []
    allowlist = load_allowlist()
    files = iter_markdown_files() if paths is None else paths
    # A narrow invocation cannot establish whether an unselected allowlist
    # entry is stale. Preserve that check for the selected files only.
    selected = {path.relative_to(REPO_ROOT).as_posix() for path in files}
    stale_allowlist = set(allowlist) if paths is None else allowlist & selected
    for path in files:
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "files", nargs="*", type=Path,
        help="Markdown files inside the repository; defaults to docs/ and documentation/",
    )
    args = parser.parse_args()
    paths = []
    for requested in args.files:
        path = requested.resolve()
        if not path.is_relative_to(REPO_ROOT):
            parser.error(f"file must be inside the repository: {requested}")
        if not path.is_file() or path.suffix.lower() != ".md":
            parser.error(f"expected an existing Markdown file: {requested}")
        if path not in paths:
            paths.append(path)
    issues = lint(paths if args.files else None)
    if issues:
        print("Markdown lint failed:")
        for issue in issues:
            print(f"  - {issue.render()}")
        return 1
    print("Markdown lint passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
