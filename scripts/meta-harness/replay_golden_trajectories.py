"""
replay_golden_trajectories.py — Offline replay of recorded tool trajectories against golden packs.

Layout under the golden directory (default: eval-packs/golden):

    <pack>.yaml                                       eval pack with kpis.tool_trajectory tasks
    trajectories/<pack>/<task label>/pass/*.ndjson    recordings that must conform
    trajectories/<pack>/<task label>/reject/*.ndjson  recordings that must deviate

Every tool_trajectory task needs at least one pass recording. Each reject
recording carries an expectation line naming the deviation it must produce:

    {"type": "golden_expectation", "first_deviation": {"kind": "out_of_order", "step": "task"}}

so a checker that accepts everything, or rejects for the wrong reason, fails
the gate. Recordings go through the scorer's own tool-call extraction and
check_trajectory. No network, no model calls.

Usage:
    python3 scripts/meta-harness/replay_golden_trajectories.py [--golden-dir DIR]

Exit 0 when every recording behaves as filed, 1 otherwise.
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

from golden_trajectory import check_trajectory
from kpi_verifier import _extract_tool_calls
from pack_loader import load_pack

DEFAULT_GOLDEN_DIR = Path(__file__).resolve().parents[2] / "eval-packs" / "golden"


def _read_ndjson(path: Path) -> tuple[list[dict], dict | None]:
    lines: list[dict] = []
    expectation = None
    for n, raw in enumerate(path.read_text().splitlines(), start=1):
        if not raw.strip():
            continue
        try:
            line = json.loads(raw)
        except json.JSONDecodeError as e:
            raise ValueError(f"line {n}: invalid JSON ({e.msg})") from None
        if not isinstance(line, dict):
            raise ValueError(f"line {n}: expected a JSON object")
        if line.get("type") == "golden_expectation":
            expectation = line.get("first_deviation") or {}
        lines.append(line)
    return lines, expectation


def _replay(path: Path, spec: dict, must_pass: bool) -> tuple[bool, str]:
    """Return (behaved as filed, detail). The detail names the first offending step."""
    try:
        lines, expectation = _read_ndjson(path)
    except ValueError as e:
        return False, str(e)
    tool_calls = _extract_tool_calls(lines)
    if not tool_calls:
        return False, "recording has no tool_start events"
    first = check_trajectory(tool_calls, spec)["first_deviation"]
    if must_pass:
        return (True, "") if first is None else (False, f"deviation: {first['message']}")
    if not expectation or "kind" not in expectation:
        return False, 'reject recording needs a {"type": "golden_expectation", "first_deviation": {"kind": ...}} line'
    if first is None:
        return False, f"expected a {expectation['kind']} deviation, but the recording conforms"
    want = {k: expectation[k] for k in ("kind", "step", "index") if k in expectation}
    got = {k: first[k] for k in want}
    if got != want:
        return False, f"expected first deviation {want}, got {got} ({first['message']})"
    return True, f"rejected: {first['message']}"


def replay(golden_dir: Path) -> tuple[list[str], int]:
    """Replay every recording under golden_dir. Returns (failures, recordings replayed)."""
    failures: list[str] = []
    replayed = 0
    golden_tasks = 0
    traj_root = golden_dir / "trajectories"
    packs = sorted(golden_dir.glob("*.yaml"))
    if not packs:
        return [f"{golden_dir}: no golden packs (*.yaml)"], 0

    for pack_path in packs:
        try:
            pack = load_pack(pack_path)
        except (ValueError, EnvironmentError) as e:
            failures.append(f"{pack_path.name}: {e}")
            continue
        tasks = {t["label"]: t for t in pack["tasks"] if "tool_trajectory" in t["kpis"]}
        golden_tasks += len(tasks)
        pack_dir = traj_root / pack_path.stem
        for label, task in tasks.items():
            spec = task["kpis"]["tool_trajectory"]
            task_dir = pack_dir / label
            pass_files = sorted((task_dir / "pass").glob("*.ndjson"))
            if not pass_files:
                failures.append(f"{pack_path.stem}/{label}: no recordings in {task_dir / 'pass'}")
            for must_pass, files in ((True, pass_files), (False, sorted((task_dir / "reject").glob("*.ndjson")))):
                for path in files:
                    replayed += 1
                    ok, detail = _replay(path, spec, must_pass)
                    rel = path.relative_to(traj_root)
                    print(f"  {'ok  ' if ok else 'FAIL'}  {rel}" + (f"  ({detail})" if detail else ""))
                    if not ok:
                        failures.append(f"{rel}: {detail}")
        if pack_dir.is_dir():
            for orphan in sorted(p.name for p in pack_dir.iterdir() if p.is_dir() and p.name not in tasks):
                failures.append(f"{pack_path.stem}/{orphan}: recordings for a task with no tool_trajectory")

    stems = {p.stem for p in packs}
    if traj_root.is_dir():
        for orphan in sorted(p.name for p in traj_root.iterdir() if p.is_dir() and p.name not in stems):
            failures.append(f"trajectories/{orphan}: no golden pack {orphan}.yaml")
    if golden_tasks == 0 and not failures:
        failures.append(f"{golden_dir}: no task declares kpis.tool_trajectory")
    return failures, replayed


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--golden-dir", type=Path, default=DEFAULT_GOLDEN_DIR)
    args = parser.parse_args(argv)

    started = time.monotonic()
    print(f"golden trajectories: {args.golden_dir}")
    failures, replayed = replay(args.golden_dir)
    elapsed = time.monotonic() - started
    if failures:
        sys.stdout.flush()  # keep the per-recording lines above the summary when piped
        print(f"\n{len(failures)} golden trajectory failure(s) in {replayed} recording(s):", file=sys.stderr)
        for failure in failures:
            print(f"  {failure}", file=sys.stderr)
        return 1
    print(f"{replayed} recording(s) replayed, all as filed ({elapsed:.2f}s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
