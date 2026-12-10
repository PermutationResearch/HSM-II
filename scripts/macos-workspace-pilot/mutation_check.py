#!/usr/bin/env python3
"""Replay stored defects in a temporary copy without changing shared sources."""
import argparse
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from native_proof import save_report

HERE = Path(__file__).resolve().parent
NAMES = ("macos-pilot-result-check", "macos-pilot-child-spawn",
         "macos-pilot-private-peer", "macos-pilot-fresh-dns", "macos-pilot-lifecycle-control",
         "macos-pilot-bundle-missing", "macos-pilot-bundle-reviewed",
         "macos-pilot-escape-results", "macos-pilot-package-results",
         "macos-pilot-profile-deny-default", "macos-pilot-profile-homebrew-root",
         "macos-pilot-profile-network-wide")


def suite(root):
    result = subprocess.run([sys.executable, "-B", "-m", "unittest", "discover", "-s",
                             "scripts/macos-workspace-pilot", "-p", "test_*.py"],
                            cwd=root, capture_output=True, text=True, timeout=20, check=False)
    output = result.stdout + result.stderr
    count = re.search(r"Ran (\d+) tests?", output)
    if not count or int(count[1]) == 0:
        raise RuntimeError("suite executed no tests")
    return {"exit_code": result.returncode, "test_count": int(count[1]), "output": output}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output already exists")
    report = {"schema": "hsm.macos_workspace_pilot.mutations.v1", "mutations": []}
    with tempfile.TemporaryDirectory(prefix="hsm-mac-mutations-") as temporary:
        root = Path(temporary)
        target = root / "scripts/macos-workspace-pilot"
        shutil.copytree(HERE, target, ignore=shutil.ignore_patterns("__pycache__"))
        fixtures = root / 'tests/fixtures/macos-workspace-pilot'
        fixtures.parent.mkdir(parents=True)
        shutil.copytree(HERE.parents[1] / 'tests/fixtures/macos-workspace-pilot', fixtures)
        # test_boundary compares the profile read list with its Rust twin;
        # test_proxy runs the real fixture helper, which imports dns_fixture.
        for shared in ('src/harness/macos_workspace_baseline.rs', 'scripts/linux-workspace-pilot/dns_fixture.py'):
            (root / shared).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(HERE.parents[1] / shared, root / shared)
        report["baseline"] = suite(root)
        if report["baseline"]["exit_code"]:
            raise RuntimeError("baseline failed")
        for name in NAMES:
            definition = HERE.parents[1] / "tests/mutations" / name
            patch = definition / "defect.patch"
            subprocess.run(["git", "apply", "--check", str(patch)], cwd=root, check=True, capture_output=True)
            subprocess.run(["git", "apply", str(patch)], cwd=root, check=True, capture_output=True)
            result = suite(root)
            subprocess.run(["git", "apply", "-R", str(patch)], cwd=root, check=True, capture_output=True)
            caught = result["exit_code"] == 1 and bool(re.search(
                (definition / "expect").read_text().strip(), result["output"]))
            report["mutations"].append({"name": name, "caught": caught, **result})
        report["restored"] = suite(root)
    report["passed"] = not report["restored"]["exit_code"] and all(m["caught"] for m in report["mutations"])
    save_report(args.out, report)
    print(json.dumps({"passed": report["passed"], "mutations": len(NAMES), "report": str(args.out)}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
