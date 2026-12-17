#!/usr/bin/env python3
"""Prove critical result checks go red when removed, in an isolated source copy."""
import argparse
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from preflight import DEFAULT_MANIFEST, save_report

HERE = Path(__file__).resolve().parent
MUTATIONS = ["linux-pilot-native-host", "linux-pilot-network-verdict",
             "linux-pilot-dns-peer", "linux-pilot-dns-rebind"]


def suite(root):
    result = subprocess.run([sys.executable, "-m", "unittest", "discover", "-s",
                             "scripts/linux-workspace-pilot", "-p", "test_*.py"],
                            cwd=root, capture_output=True, text=True, timeout=30, check=False)
    output = result.stdout + result.stderr
    count = re.search(r"Ran (\d+) tests?", output)
    if not count or int(count[1]) == 0:
        raise RuntimeError("mutation suite did not execute tests")
    return {"exit_code": result.returncode, "test_count": int(count[1]), "output": output}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    report = {"schema": "hsm.linux_workspace_pilot.mutation.v1", "mutations": []}
    with tempfile.TemporaryDirectory(prefix="hsm-pilot-mutation-") as temporary:
        root = Path(temporary)
        target = root / "scripts/linux-workspace-pilot"
        shutil.copytree(HERE, target, ignore=shutil.ignore_patterns("__pycache__"))
        manifest = root / "infrastructure/linux-workspace-pilot/manifest.json"
        manifest.parent.mkdir(parents=True)
        shutil.copyfile(DEFAULT_MANIFEST, manifest)
        report["baseline"] = suite(root)
        if report["baseline"]["exit_code"] != 0:
            raise RuntimeError("baseline tests failed")
        for name in MUTATIONS:
            definition = HERE.parents[1] / "tests/mutations" / name
            patch = definition / "defect.patch"
            subprocess.run(["git", "apply", "--check", str(patch)], cwd=root, check=True, capture_output=True)
            subprocess.run(["git", "apply", str(patch)], cwd=root, check=True, capture_output=True)
            # Avoid timestamp/size-sensitive bytecode reuse between candidate runs.
            shutil.rmtree(target / "__pycache__", ignore_errors=True)
            result = suite(root)
            subprocess.run(["git", "apply", "-R", str(patch)], cwd=root, check=True, capture_output=True)
            caught = result["exit_code"] == 1 and bool(re.search((definition / "expect").read_text().strip(), result["output"]))
            report["mutations"].append({"name": name, "caught": caught, **result})
        shutil.rmtree(target / "__pycache__", ignore_errors=True)
        report["restored"] = suite(root)
    report["passed"] = (report["restored"]["exit_code"] == 0 and
                        all(m["caught"] for m in report["mutations"]))
    save_report(args.out, report)
    print(json.dumps({"passed": report["passed"], "mutations": len(MUTATIONS), "report": str(args.out)}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
