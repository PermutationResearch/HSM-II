#!/usr/bin/env python3
"""
Apply a filled Company OS harness delta to a task-local overlay (M4).

Reads ``company_os_harness_delta_*.filled.json`` (or any filled delta JSON),
builds reversible overlay markdown from patch sections, and POSTs to
``POST /api/company/tasks/{task_id}/harness-overlay``.

Policy files are not edited directly — overlay is the safe runtime surface for
Continual Harness-style online refinement between turns.
"""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).parent))

from harness_delta_filled import PATCH_KEYS, validate_filled_delta  # noqa: E402


def _as_dict(v: Any) -> dict[str, Any] | None:
    return v if isinstance(v, dict) else None


def overlay_markdown_from_filled(delta: dict[str, Any]) -> str:
    """Compose task-local overlay text from filled delta patch sections."""
    lines: list[str] = [
        "# Continual harness overlay (from filled delta)",
        "",
        "Applied for the next worker turn(s). Review and clear when obsolete.",
        "",
    ]
    for key in PATCH_KEYS:
        patch = _as_dict(delta.get(key))
        if not patch:
            continue
        summary = str(patch.get("summary") or "").strip()
        text = str(patch.get("text") or "").strip()
        target = str(patch.get("target") or "").strip()
        if not summary and not text:
            continue
        lines.append(f"## {key}")
        if target:
            lines.append(f"Target: `{target}`")
        if summary:
            lines.append(summary)
        if text:
            lines.append("")
            lines.append(text)
        lines.append("")
    risk = delta.get("risk_notes")
    if isinstance(risk, list) and risk:
        lines.append("## Risk notes")
        for r in risk:
            if isinstance(r, str) and r.strip():
                lines.append(f"- {r.strip()}")
        lines.append("")
    plan = delta.get("verification_plan")
    if isinstance(plan, list) and plan:
        lines.append("## Verification plan")
        for p in plan:
            if isinstance(p, str) and p.strip():
                lines.append(f"- {p.strip()}")
        lines.append("")
    body = "\n".join(lines).strip()
    if len(body) < 40:
        raise ValueError("filled delta produced no overlay text (empty patches)")
    return body


def find_latest_filled(refiner_dir: Path) -> Path | None:
    candidates = sorted(refiner_dir.glob("company_os_harness_delta_*.filled.json"))
    if not candidates:
        candidates = sorted(refiner_dir.glob("*.filled.json"))
    return candidates[-1] if candidates else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--task-id", required=True, help="Task UUID for harness overlay")
    g = parser.add_mutually_exclusive_group(required=True)
    g.add_argument("--filled-delta", type=Path, help="Path to *.filled.json")
    g.add_argument(
        "--refiner-dir",
        type=Path,
        help="Candidate refiner/ directory; uses latest *.filled.json",
    )
    parser.add_argument(
        "--overlay-id",
        default="continual_harness_delta",
        help="Stable overlay_id stored in context_notes meta",
    )
    parser.add_argument("--dry-run", action="store_true", help="Print overlay text only")
    args = parser.parse_args()

    if args.filled_delta:
        delta_path = args.filled_delta.resolve()
    else:
        refiner_dir = args.refiner_dir.resolve()
        latest = find_latest_filled(refiner_dir)
        if not latest:
            print(f"no *.filled.json under {refiner_dir}", file=sys.stderr)
            return 1
        delta_path = latest

    if not delta_path.is_file():
        print(f"missing delta file: {delta_path}", file=sys.stderr)
        return 1

    delta = json.loads(delta_path.read_text(encoding="utf-8"))
    errs = validate_filled_delta(delta)
    if errs:
        print("delta validation failed:", file=sys.stderr)
        for e in errs:
            print(f"  - {e}", file=sys.stderr)
        return 1

    text = overlay_markdown_from_filled(delta)
    trace_id = str(delta.get("trace_id") or delta.get("source_trace_id") or "").strip()
    run_id = str(delta.get("source_run_id") or delta.get("run_id") or "").strip()
    meta = {
        "artifact_kind": "harness_policy_delta",
        "schema_version": "1",
        "source": "company_os_overlay_from_delta",
        "delta_path": str(delta_path),
        "overlay_id": args.overlay_id.strip(),
        "proposed_by": str(delta.get("proposed_by") or delta.get("author") or "continual_harness"),
    }
    if trace_id:
        meta["source_trace_id"] = trace_id
    if run_id:
        meta["source_run_id"] = run_id

    if args.dry_run:
        print(text)
        print("\n--- meta ---")
        print(json.dumps(meta, indent=2))
        return 0

    # Delegate to task overlay CLI (same auth contract).
    import subprocess

    cmd = [
        sys.executable,
        str(Path(__file__).parent / "company_os_task_overlay.py"),
        "--task-id",
        args.task_id,
        "--apply",
        "--text",
        text,
        "--overlay-id",
        args.overlay_id.strip(),
        "--meta-json",
        json.dumps(meta),
    ]
    env = os.environ.copy()
    proc = subprocess.run(cmd, cwd=str(REPO), env=env)
    return proc.returncode


if __name__ == "__main__":
    raise SystemExit(main())
