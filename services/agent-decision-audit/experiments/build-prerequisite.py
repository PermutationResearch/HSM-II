#!/usr/bin/env python3
"""Run the bounded synthetic build experiment; creates a new output directory."""

import argparse
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from decision_audit.build_sandbox import run_suite  # noqa: E402
from decision_audit.pack import AuditError, load_json  # noqa: E402


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("suite")
    parser.add_argument("--output-dir", required=True)
    args = parser.parse_args()
    try:
        report = run_suite(load_json(args.suite), args.output_dir)
    except (AuditError, OSError, KeyError, TypeError) as error:
        print(f"build-sandbox: {error}", file=sys.stderr)
        return 2
    print(json.dumps(report["summary"], indent=2))
    return 0 if all(row["passed"] for row in report["results"]
                    if row["variant"] == "prerequisite_gate") else 1


if __name__ == "__main__":
    raise SystemExit(main())
