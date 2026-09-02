#!/usr/bin/env python3
"""Validate stable structural invariants for explain artifacts."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path


VALID_SHAPES = {"concept", "diff", "idea", "recap"}


def validate_html(text: str) -> list[str]:
    errors: list[str] = []
    lowered = text.lower()

    if not re.search(r"<!doctype\s+html>", text, re.IGNORECASE):
        errors.append("missing HTML5 doctype")
    for label in ("Date", "Input shape", "Subject"):
        if not re.search(rf">\s*{re.escape(label)}\s*<", text):
            errors.append(f"missing visible metadata label: {label}")

    shape_match = re.search(
        r">\s*Input shape\s*<.*?>\s*(concept|diff|idea|recap)\s*<",
        text,
        re.IGNORECASE | re.DOTALL,
    )
    if not shape_match:
        errors.append("missing or invalid visible Input shape value")

    if not re.search(r"Composed\s+\d{4}-\d{2}-\d{2}\s+by\s+explain", text):
        errors.append("missing composition footer: Composed YYYY-MM-DD by explain")

    forbidden_tags = ("script", "form", "iframe", "object", "embed", "audio", "video")
    for tag in forbidden_tags:
        if re.search(rf"<{tag}\b", lowered):
            errors.append(f"forbidden HTML element: <{tag}>")

    if re.search(r"\son[a-z]+\s*=", lowered):
        errors.append("inline event handler is not allowed")

    external_loads = [
        r"<link\b[^>]*href\s*=\s*['\"]https?://",
        r"<(?:img|source|track)\b[^>]*src\s*=\s*['\"]https?://",
        r"url\(\s*['\"]?https?://",
        r"<base\b[^>]*href\s*=\s*['\"]https?://",
    ]
    if any(re.search(pattern, lowered) for pattern in external_loads):
        errors.append("external resource load detected")

    for attribute in ("class", "id"):
        for value in re.findall(rf"\b{attribute}\s*=\s*['\"]([^'\"]+)['\"]", text):
            if not value.isascii():
                errors.append(f"non-ASCII {attribute} value: {value!r}")

    return errors


def parse_frontmatter(text: str) -> tuple[dict[str, str], list[str]]:
    errors: list[str] = []
    if not text.startswith("---\n"):
        return {}, ["missing YAML frontmatter"]
    end = text.find("\n---\n", 4)
    if end == -1:
        return {}, ["unterminated YAML frontmatter"]

    fields: dict[str, str] = {}
    for line in text[4:end].splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        match = re.match(r"([a-z_]+):\s*(.+)$", line)
        if not match:
            errors.append(f"unsupported frontmatter line: {line}")
            continue
        fields[match.group(1)] = match.group(2).strip().strip("'\"")
    return fields, errors


def validate_markdown(text: str) -> list[str]:
    fields, errors = parse_frontmatter(text)
    for key in ("title", "date", "input_shape", "subject"):
        if not fields.get(key):
            errors.append(f"missing frontmatter field: {key}")
    if fields.get("input_shape") not in VALID_SHAPES:
        errors.append("input_shape must be concept, diff, idea, or recap")
    if fields.get("date") and not re.fullmatch(r"\d{4}-\d{2}-\d{2}", fields["date"]):
        errors.append("date must use YYYY-MM-DD")
    if re.search(r"<(?:script|form|iframe|style)\b", text, re.IGNORECASE):
        errors.append("embedded HTML is not allowed in markdown artifacts")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifact", type=Path)
    args = parser.parse_args()

    try:
        text = args.artifact.read_text(encoding="utf-8")
    except OSError as exc:
        print(f"error: cannot read {args.artifact}: {exc}", file=sys.stderr)
        return 2

    if args.artifact.suffix.lower() in {".html", ".htm"}:
        errors = validate_html(text)
    elif args.artifact.suffix.lower() in {".md", ".markdown"}:
        errors = validate_markdown(text)
    else:
        print("error: artifact must end in .html, .htm, .md, or .markdown", file=sys.stderr)
        return 2

    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1

    print(f"ok: {args.artifact}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
