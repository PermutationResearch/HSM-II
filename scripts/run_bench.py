#!/usr/bin/env python3
"""Build and run the deterministic Company OS performance workload."""

from __future__ import annotations

import argparse
import json
import os
import platform
import statistics
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path


BENCH_BINARY = "company-os-workflow-benchmark"
DEFAULT_SAMPLES = 30


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--ref", required=True)
    parser.add_argument("--mode", required=True)
    parser.add_argument(
        "--samples",
        type=int,
        default=int(os.environ.get("PERF_BENCH_SAMPLES", DEFAULT_SAMPLES)),
    )
    parser.add_argument(
        "--repo-root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="checkout to build and measure (defaults to this script's checkout)",
    )
    parser.add_argument(
        "--fixture",
        type=Path,
        help="fixture path (defaults to bench/fixtures/workflow.workflow.md in repo root)",
    )
    return parser.parse_args()


def normalized_arch() -> str:
    machine = platform.machine().lower()
    return {
        "x86_64": "X64",
        "amd64": "X64",
        "aarch64": "ARM64",
        "arm64": "ARM64",
    }.get(machine, platform.machine())


def target_directory(repo_root: Path, env: dict[str, str]) -> Path:
    configured = env.get("CARGO_TARGET_DIR")
    if not configured:
        return repo_root / "target"
    path = Path(configured)
    return path if path.is_absolute() else repo_root / path


def run_workload(repo_root: Path, fixture: Path, samples: int) -> list[float]:
    env = os.environ.copy()
    env.setdefault("RAYON_NUM_THREADS", "1")
    env.setdefault("TOKIO_WORKER_THREADS", "1")
    # Codex sandboxes cannot reach a user-global sccache daemon. Match the
    # repository's cargo-reliable wrapper without overriding a caller-supplied
    # CARGO_TARGET_DIR (CI shares that directory between base and head builds).
    if env.get("CODEX_SANDBOX"):
        env["RUSTC_WRAPPER"] = ""
        env["CARGO_BUILD_RUSTC_WRAPPER"] = ""

    subprocess.run(
        [
            "cargo",
            "build",
            "--locked",
            "--release",
            "--package",
            "company-os-core",
            "--bin",
            BENCH_BINARY,
        ],
        cwd=repo_root,
        env=env,
        check=True,
    )

    executable = target_directory(repo_root, env) / "release" / BENCH_BINARY
    if os.name == "nt":
        executable = executable.with_suffix(".exe")

    completed = subprocess.run(
        [str(executable), "--fixture", str(fixture), "--samples", str(samples)],
        cwd=repo_root,
        env=env,
        check=True,
        capture_output=True,
        text=True,
    )
    values = []
    for line in completed.stdout.splitlines():
        line = line.strip()
        if line:
            values.append(float(line))
    return values


def main() -> int:
    args = parse_args()
    if args.samples < 1:
        print("run_bench: --samples must be positive", file=sys.stderr)
        return 2

    repo_root = args.repo_root.resolve()
    fixture = (args.fixture or repo_root / "bench/fixtures/workflow.workflow.md").resolve()

    try:
        values = run_workload(repo_root, fixture, args.samples)
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        print(f"run_bench: workload failed: {error}", file=sys.stderr)
        return 1

    if len(values) != args.samples:
        print(
            f"run_bench: expected {args.samples} samples, received {len(values)}",
            file=sys.stderr,
        )
        return 1

    result = {
        "schema_version": 1,
        "git_sha": args.sha,
        "git_ref": args.ref,
        "measured_at": datetime.now(timezone.utc).isoformat(timespec="seconds").replace(
            "+00:00", "Z"
        ),
        "runner_os": platform.system(),
        "runner_arch": normalized_arch(),
        "mode": args.mode,
        "metrics": [
            {
                "name": "company_os.workflow_compile.latency_ns",
                "unit": "ns",
                "value": float(statistics.median(values)),
                "samples": len(values),
                "stddev": float(statistics.pstdev(values)),
                "higher_is_better": False,
            }
        ],
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {args.out}: {result['metrics'][0]['value']:.0f} ns median")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
