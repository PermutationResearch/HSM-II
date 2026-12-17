#!/usr/bin/env python3
"""Replay Rust admission defects in a source copy, through the gated Cargo runner."""
import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MUTATIONS = ["workspace-admission-identity", "workspace-admission-freshness"]


def harness(destination):
    package = destination / "crates/company-os-core"
    package.mkdir(parents=True)
    shutil.copytree(ROOT / "crates/company-os-core/src/workspace_security", package / "src/workspace_security")
    (package / "src/lib.rs").write_text("pub mod workspace_security;\n")
    (package / "tests").mkdir()
    shutil.copyfile(ROOT / "crates/company-os-core/tests/workspace_security.rs", package / "tests/workspace_security.rs")
    fixture = destination / "tests/fixtures/workspace-security/contracts.json"
    fixture.parent.mkdir(parents=True)
    shutil.copyfile(ROOT / "tests/fixtures/workspace-security/contracts.json", fixture)
    production = tomllib.loads((ROOT / "crates/company-os-core/Cargo.toml").read_text())
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    lines = ['[package]', 'name = "workspace-security-proof"', 'version = "0.0.0"', 'edition = "2021"',
             '[lib]', 'name = "company_os_core"', '[workspace]', '[dependencies]']
    for name, prefix in (("serde", "1."), ("serde_json", "1."), ("sha2", "0.10."), ("uuid", "1.")):
        versions = {p["version"] for p in lock if p["name"] == name and p["version"].startswith(prefix)}
        if len(versions) != 1:
            raise RuntimeError("proof requires one unambiguous production-locked dependency version")
        entry = production["dependencies"][name]
        features = entry.get("features", []) if isinstance(entry, dict) else []
        lines.append(f'{name} = {{ version = "={versions.pop()}", features = {json.dumps(features)} }}')
    manifest = package / "Cargo.toml"
    manifest.write_text("\n".join(lines) + "\n")
    return manifest


def suite(manifest):
    command = ["bash", str(ROOT / "scripts/cargo-reliable.sh"), "test", "--manifest-path", str(manifest),
               "--offline", "--test", "workspace_security", "--color", "never"]
    environment = {**os.environ, "HSM_CARGO_ENGINE": "cargo", "RUSTC_WORKSPACE_WRAPPER": "",
                   "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER": ""}
    result = subprocess.run(command, cwd=ROOT, env=environment, capture_output=True, text=True, timeout=600, check=False)
    return {"exit_code": result.returncode, "output": result.stdout + result.stderr}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True, help="New private evidence file, never overwritten")
    args = parser.parse_args()
    if args.out.exists() or args.out.is_symlink():
        parser.exit(1, "refusing to overwrite evidence\n")
    report = {"schema": "hsm.workspace_security.rust_mutation.v1", "mutations": [], "passed": False}
    with tempfile.TemporaryDirectory(prefix="workspace-security-proof-") as temporary:
        work = Path(temporary)
        manifest = harness(work)
        report["baseline"] = suite(manifest)
        if report["baseline"]["exit_code"] == 0 and "3 passed; 0 failed" in report["baseline"]["output"]:
            for name in MUTATIONS:
                definition = ROOT / "tests/mutations" / name
                patch = definition / "defect.patch"
                subprocess.run(["git", "apply", "--check", str(patch)], cwd=work, capture_output=True, check=True)
                subprocess.run(["git", "apply", str(patch)], cwd=work, capture_output=True, check=True)
                try:
                    result = suite(manifest)
                finally:
                    subprocess.run(["git", "apply", "-R", str(patch)], cwd=work, capture_output=True, check=True)
                result["caught"] = (result["exit_code"] == 101 and
                                    "workspace_admission_matches_shared_fixtures ... FAILED" in result["output"] and
                                    bool(re.search((definition / "expect").read_text().strip(), result["output"])))
                report["mutations"].append({"name": name, **result})
            report["restored"] = suite(manifest)
            report["passed"] = (report["restored"]["exit_code"] == 0 and
                                all(row["caught"] for row in report["mutations"]))
    with args.out.open("x") as stream:
        json.dump(report, stream, indent=2)
        stream.write("\n")
    args.out.chmod(0o600)
    print(json.dumps({"passed": report["passed"], "mutations": len(report["mutations"]), "report": str(args.out)}))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
