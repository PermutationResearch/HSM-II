#!/usr/bin/env python3
"""Build a paired-runtime manifest from four completed release matrices.

The command copies no evidence and edits no matrix. All source matrices must
live below --bundle-root; their relative paths and byte digests are recorded in
one strict hsm.paired_runtime_release_bundle.v1 manifest.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

RUNTIMES = ("speech_to_speech", "cascaded")


def matrix_ref(root: Path, raw_path: str, runtime: str, side: str, task_pack_digest: str) -> dict[str, str]:
    source = Path(raw_path)
    if not source.is_absolute():
        source = Path.cwd() / source
    try:
        lexical = source.absolute()
        relative = lexical.relative_to(root)
    except (OSError, ValueError) as error:
        raise ValueError(f"{runtime}/{side} matrix must exist below --bundle-root") from error
    cursor = root
    for part in relative.parts:
        cursor = cursor / part
        if cursor.is_symlink():
            raise ValueError(f"{runtime}/{side} matrix path must not contain symlinks")
    resolved = lexical.resolve(strict=True)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"{runtime}/{side} matrix resolves outside --bundle-root") from error
    raw = resolved.read_bytes()
    matrix = json.loads(raw)
    provenance = matrix.get("provenance") if isinstance(matrix, dict) else None
    if not isinstance(provenance, dict) or provenance.get("task_pack_digest") != task_pack_digest:
        raise ValueError(f"{runtime}/{side} matrix task-pack digest does not match --task-pack-digest")
    if matrix.get("runtime_mode") != runtime:
        raise ValueError(f"{runtime}/{side} matrix must declare runtime_mode={runtime!r}")
    return {"path": relative.as_posix(), "sha256": hashlib.sha256(raw).hexdigest()}


def build_bundle(args: argparse.Namespace) -> dict[str, Any]:
    root = args.bundle_root.resolve(strict=True)
    runtimes: dict[str, Any] = {}
    for runtime in RUNTIMES:
        runtimes[runtime] = {
            "matrix": matrix_ref(
                root,
                getattr(args, f"{runtime}_matrix"),
                runtime,
                args.bundle_side,
                args.task_pack_digest,
            )
        }
    return {
        "schema_version": "hsm.paired_runtime_release_bundle.v1",
        "bundle_role": args.bundle_side,
        "candidate_id": args.bundle_id,
        "generated_at": datetime.now(timezone.utc).replace(microsecond=0).isoformat(),
        "task_pack_digest": args.task_pack_digest,
        "runtimes": runtimes,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle-root", type=Path, required=True, help="directory containing matrix artifacts")
    parser.add_argument("--bundle-side", choices=("candidate", "baseline"), required=True, help="records which source set this bundle identifies")
    parser.add_argument("--bundle-id", required=True, help="candidate or baseline revision label")
    parser.add_argument("--task-pack-digest", required=True, help="lowercase SHA-256 of the shared scenario pack")
    parser.add_argument("--speech-to-speech-matrix", required=True)
    parser.add_argument("--cascaded-matrix", required=True)
    parser.add_argument("--output", type=Path, required=True, help="manifest path, inside --bundle-root")
    args = parser.parse_args()
    if len(args.task_pack_digest) != 64 or any(ch not in "0123456789abcdef" for ch in args.task_pack_digest):
        parser.error("--task-pack-digest must be lowercase SHA-256")
    try:
        root = args.bundle_root.resolve(strict=True)
        output = args.output if args.output.is_absolute() else Path.cwd() / args.output
        output = output.resolve()
        try:
            output.relative_to(root)
        except ValueError as error:
            raise ValueError("--output must be inside --bundle-root") from error
        if output.exists() or output.is_symlink():
            raise ValueError("--output already exists; choose a new manifest path")
        bundle = build_bundle(args)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(bundle, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError) as error:
        print(f"paired runtime bundle: {error}", file=sys.stderr)
        return 2
    print(str(output))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
