#!/usr/bin/env python3
"""Create a writable APEX task fixture with the deterministic verifier.

The Harbor cache is treated as immutable input.  This command copies one task
package into a caller-selected output directory and replaces only its verifier
entrypoint.  The resulting directory can be passed directly to ``harbor run``.
"""

from __future__ import annotations

import argparse
import json
import shutil
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERIFIER = ROOT / "scripts" / "apex_deterministic_verifier.py"
WRAPPER = '''#!/usr/bin/env python3
"""Harbor task verifier installed by scripts/apex_prepare_task.py."""
from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from apex_deterministic_verifier import expected_answer_from_task, main as verifier_main  # noqa: E402


def _task_id() -> str:
    try:
        config = json.loads(Path("/tests/grading_config.json").read_text())
        return str((config.get("metadata") or {}).get("task_id") or "task_unknown")
    except Exception:
        return "task_unknown"


if __name__ == "__main__":
    raise SystemExit(verifier_main([
        "--trajectory", "/logs/agent/trajectory.json",
        "--output-dir", "/logs/verifier",
        "--task-root", "/tests/..",
        "--task-id", _task_id(),
        "--expected", expected_answer_from_task(Path("/tests/..")),
    ]))
'''


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True, type=Path, help="cached/local task directory")
    parser.add_argument("--out", required=True, type=Path, help="new writable task directory")
    parser.add_argument("--force", action="store_true", help="replace an existing output directory")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    source = args.source.expanduser().resolve()
    out_arg = args.out.expanduser().absolute()
    out = out_arg.resolve()
    if not source.is_dir():
        raise SystemExit(f"source task is not a directory: {source}")
    if out_arg.is_symlink():
        raise SystemExit(f"refusing symlink output: {out_arg}")
    if out == source or out in source.parents or source in out.parents:
        raise SystemExit(f"source and output directories must not overlap: {source} and {out}")
    if out.exists():
        if not args.force:
            raise SystemExit(f"output already exists (use --force only if disposable): {out}")
        if not out.is_dir():
            raise SystemExit(f"refusing to replace non-directory output: {out}")
        shutil.rmtree(out)
    shutil.copytree(source, out)
    tests = out / "tests"
    tests.mkdir(parents=True, exist_ok=True)
    shutil.copy2(VERIFIER, tests / "apex_deterministic_verifier.py")
    (tests / "grade.py").write_text(WRAPPER, encoding="utf-8")
    (tests / "grade.py").chmod(0o755)
    metadata = {
        "schema": "hsm.apex.deterministic_task_fixture.v1",
        "source_task": str(source),
        "task_id": None,
        "verifier": "apex_deterministic_verifier.v1",
    }
    try:
        import tomllib

        task_config = tomllib.loads((out / "task.toml").read_text(encoding="utf-8"))
        metadata["task_id"] = ((task_config.get("metadata") or {}).get("task_id"))
    except Exception:
        pass
    (out / "deterministic_verifier.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"task": str(out), **metadata}, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
