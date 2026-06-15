#!/usr/bin/env python3
"""
Task-local continual harness overlay (M4) — between turns, not mid-token.

Applies or clears reversible overlay text on a task via Company OS
`POST /api/company/tasks/{task_id}/harness-overlay`. The overlay is surfaced in
`GET .../llm-context` under **Task-local harness overlay (reversible)**.

Requires API auth (same bearer as other company API tools).
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

MAX_OVERLAY_TEXT_BYTES = 512 * 1024


def read_text_capped(path: Path) -> str:
    st = path.stat()
    if not path.is_file():
        raise ValueError(f"not a regular file: {path}")
    if st.st_size > MAX_OVERLAY_TEXT_BYTES:
        raise ValueError(f"overlay file too large: {path} ({st.st_size} bytes)")
    return path.read_text(encoding="utf-8")


def _base() -> str:
    return (os.environ.get("HSM_CONSOLE_URL") or os.environ.get("HSM_URL") or "http://127.0.0.1:3847").rstrip("/")


def _bearer() -> str:
    return (
        os.environ.get("HSM_COMPANY_API_BEARER")
        or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()


def _post(task_id: str, body: dict[str, Any]) -> tuple[int, str]:
    url = f"{_base()}/api/company/tasks/{task_id}/harness-overlay"
    data = json.dumps(body).encode("utf-8")
    token = _bearer()
    if not token:
        raise RuntimeError("Set HSM_COMPANY_API_BEARER (or HSM_COMPANY_API_BEARER_TOKEN) for authenticated POST")
    req = urllib.request.Request(
        url,
        data=data,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as resp:
            return resp.status, resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        return exc.code, exc.read().decode("utf-8", errors="replace")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task-id", required=True, help="Task UUID")
    g = parser.add_mutually_exclusive_group(required=True)
    g.add_argument("--apply", action="store_true", help="Append harness overlay note")
    g.add_argument("--clear", action="store_true", help="Remove harness overlay notes")
    parser.add_argument("--text", default="", help="Overlay markdown/text (apply)")
    parser.add_argument("--text-file", type=Path, default=None, help="Read overlay text from file (apply)")
    parser.add_argument("--overlay-id", default="", help="Optional stable id stored in meta.overlay_id")
    parser.add_argument("--meta-json", default="", help='Optional extra JSON object merged into meta, e.g. \'{"source":"refiner"}\'')
    parser.add_argument("--dry-run", action="store_true", help="Print JSON body only, do not POST")
    args = parser.parse_args()

    try:
        if args.clear:
            body: dict[str, Any] = {"clear": True}
            if args.overlay_id.strip():
                body["overlay_id"] = args.overlay_id.strip()
        else:
            text = args.text
            if args.text_file:
                text = read_text_capped(args.text_file)
            text = text.strip()
            if not text:
                raise ValueError("--text or non-empty --text-file required for apply")
            apply_obj: dict[str, Any] = {"text": text}
            if args.overlay_id.strip():
                apply_obj["overlay_id"] = args.overlay_id.strip()
            meta: dict[str, Any] = {
                "artifact_kind": "harness_overlay",
                "schema_version": "1",
            }
            if args.meta_json.strip():
                extra = json.loads(args.meta_json)
                if isinstance(extra, dict):
                    meta.update(extra)
            trace = (
                meta.get("source_trace_id")
                or meta.get("trace_id")
                or meta.get("source_run_id")
                or meta.get("run_id")
            )
            if not trace:
                meta["source_trace_id"] = f"overlay:{args.task_id}:{args.overlay_id.strip() or 'default'}"
            apply_obj["meta"] = meta
            body = {"apply": apply_obj}

        if args.dry_run:
            print(json.dumps(body, indent=2))
            return 0

        code, raw = _post(args.task_id, body)
        if code >= 400:
            print(f"HTTP {code}: {raw}", file=sys.stderr)
            return 1
        print(raw)
    except Exception as exc:
        print(f"company_os_task_overlay: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
