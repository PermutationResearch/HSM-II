#!/usr/bin/env python3
"""
Approval-gated harness delta applier (Continual Harness M2).

Maps a validated filled delta into versioned policy JSON under
config/company_os_harness/. Does not edit TypeScript or Rust sources.

Agent-chat reads the active policy via HSM_COMPANY_OS_HARNESS_POLICY_PATH
(absolute path) or optional config/company_os_harness/active-policy.json when
run from a cwd that resolves that file (see company-console docs).
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

_MH = Path(__file__).resolve().parent
if str(_MH) not in sys.path:
    sys.path.insert(0, str(_MH))

from harness_delta_filled import PATCH_KEYS, validate_filled_delta

POLICY_SCHEMA = "hsm.company_os_harness_policy.v1"
REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_HARNESS_ROOT = REPO_ROOT / "config" / "company_os_harness"


def read_json(path: Path) -> Any:
    with path.open(encoding="utf-8") as f:
        return json.load(f)


def build_policy_payload(filled: dict[str, Any], source_filled: Path) -> dict[str, Any]:
    sections: list[str] = []
    for key in PATCH_KEYS:
        patch = filled.get(key)
        if not isinstance(patch, dict):
            continue
        text = patch.get("text")
        if isinstance(text, str) and text.strip():
            title = key.replace("_", " ").title()
            sections.append(f"## {title}\n{text.strip()}")
    addendum = "\n\n".join(sections) if sections else ""
    return {
        "schema": POLICY_SCHEMA,
        "written_at": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
        "source_filled_delta": str(source_filled.resolve()),
        "candidate_dir": filled.get("candidate_dir"),
        "refiner_tick_turn": filled.get("refiner_tick_turn"),
        "prompt_addendum": addendum,
        "patches_snapshot": {k: filled.get(k) for k in PATCH_KEYS},
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("filled_delta", type=Path, help="company_os_harness_delta_*.filled.json")
    parser.add_argument(
        "--harness-root",
        type=Path,
        default=DEFAULT_HARNESS_ROOT,
        help="Directory containing policies/ and optional active-policy.json",
    )
    parser.add_argument("--dry-run", action="store_true", help="Validate and print policy JSON to stdout only")
    parser.add_argument(
        "--activate",
        action="store_true",
        help="After write, copy the new policy to active-policy.json in harness-root (backs up prior)",
    )
    args = parser.parse_args()

    filled_path = args.filled_delta.resolve()
    harness_root = args.harness_root.resolve()
    policies_dir = harness_root / "policies"
    active_path = harness_root / "active-policy.json"

    try:
        filled = read_json(filled_path)
        if not isinstance(filled, dict):
            raise ValueError("filled delta must be a JSON object")
        errs = validate_filled_delta(filled)
        if errs:
            raise ValueError("filled delta validation failed:\n" + "\n".join(errs))

        policy = build_policy_payload(filled, filled_path)
        if args.dry_run:
            print(json.dumps(policy, indent=2, ensure_ascii=False))
            return 0

        policies_dir.mkdir(parents=True, exist_ok=True)
        stem = filled_path.stem.replace(".filled", "_filled")
        out_name = f"{stem}-{policy['written_at'].replace(':', '')}.json"
        out_path = policies_dir / out_name
        out_path.write_text(json.dumps(policy, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(out_path)

        if args.activate:
            history = harness_root / "history"
            history.mkdir(parents=True, exist_ok=True)
            if active_path.is_file():
                bak = history / f"active-pre-{datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ')}.json"
                shutil.copy2(active_path, bak)
                print(bak, file=sys.stderr)
            shutil.copy2(out_path, active_path)
            print(active_path, file=sys.stderr)
    except Exception as exc:
        print(f"company_os_delta_apply: {exc}", file=sys.stderr)
        return 1

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
