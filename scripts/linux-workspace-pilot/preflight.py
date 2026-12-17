#!/usr/bin/env python3
"""Read-only environment checks, never an operational security certification."""
import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_MANIFEST = ROOT / "infrastructure/linux-workspace-pilot/manifest.json"
DIGEST = re.compile(r"^sha256:[0-9a-f]{64}$")
DOCKER = ["docker", "--host", "unix:///var/run/docker.sock"]


def command(argv):
    """Return only successful output; failures never export stderr or environment."""
    try:
        result = subprocess.run(argv, capture_output=True, text=True, timeout=15, check=False)
        return result.stdout.strip() if result.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def digest_file(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def collect_facts(runtime=None):
    facts = {"platform": platform.system(), "architecture": platform.machine(),
             "kernel": platform.release(), "free_bytes": shutil.disk_usage(ROOT).free}
    facts["revision"] = command(["git", "-C", str(ROOT), "rev-parse", "HEAD"])
    # Paths/status only; never read diffs, remotes, process environments, or secret files.
    facts["dirty_paths"] = command(["git", "-C", str(ROOT), "status", "--porcelain"])
    facts["runtime_sha256"] = digest_file(runtime) if runtime else None
    if facts["platform"] != "Linux":
        return facts  # A Linux Docker VM cannot substitute for a native Linux host.
    release = {}
    for line in Path("/etc/os-release").read_text().splitlines():
        if "=" in line:
            key, value = line.split("=", 1)
            if key in {"ID", "VERSION_ID"}:
                release[key] = value.strip('"')
    facts["os_release"] = release
    facts["btf"] = Path("/sys/kernel/btf/vmlinux").is_file()
    facts["docker_version"] = command(DOCKER + ["version", "--format", "{{.Server.Version}}"])
    # Never print raw docker info/inspect: those may contain credentials.
    facts["docker_os"] = command(DOCKER + ["info", "--format", "{{.OSType}}"])
    facts["squid_version"] = command(["squid", "-v"])
    if facts["squid_version"]:
        facts["squid_version"] = facts["squid_version"].splitlines()[0]
    facts["tetragon_version"] = command(["tetragon", "--version"])
    if facts["tetragon_version"]:
        facts["tetragon_version"] = facts["tetragon_version"].splitlines()[0]
    facts["docker_user_chain"] = command(["iptables", "-S", "DOCKER-USER"])
    facts["docker_nft_tables"] = command(["nft", "list", "tables"])
    facts["listeners"] = command(["ss", "-H", "-lnt"])
    return facts


def evaluate(manifest, facts):
    checks = []

    def check(name, passed):
        checks.append({"name": name, "status": "passed" if passed else "blocked"})

    check("native_linux", facts.get("platform") == "Linux")
    host = manifest["host"]
    release = facts.get("os_release", {})
    check("supported_os", release.get("ID") == host["os"] and
          release.get("VERSION_ID") == host["version"])
    check("supported_architecture", facts.get("architecture") == host["architecture"])
    check("kernel_btf", facts.get("btf") is True)
    check("free_disk", facts["free_bytes"] >= manifest["minimum_free_bytes"])
    check("linux_docker", facts.get("docker_os") == "linux")
    for name in ("docker", "squid", "tetragon"):
        expected = manifest["versions"].get(name)
        check(f"pinned_{name}_version", bool(expected) and expected == facts.get(f"{name}_version"))
    # Verify a live chain, and refuse ambiguous Docker-native nftables leftovers.
    check("iptables_backend", manifest["docker_firewall_backend"] == "iptables" and
          bool(facts.get("docker_user_chain")) and facts.get("docker_nft_tables") is not None and
          "docker-bridges" not in facts["docker_nft_tables"])
    runtime = manifest["runtime"]
    check("runtime_revision", bool(runtime["revision"]) and runtime["revision"] == facts.get("revision"))
    check("runtime_artifact", bool(runtime["sha256"]) and
          runtime["sha256"] == facts.get("runtime_sha256"))
    image = manifest["probe_image"]
    check("pinned_probe_image", bool(image["reference"]) and
          bool(re.search(r"@sha256:[0-9a-f]{64}$", image["reference"])) and
          bool(DIGEST.fullmatch(image["id"] or "")))
    # Missing listeners are not evidence of correctly bound services.
    for port in manifest["loopback_ports"]:
        endpoints = []
        for line in (facts.get("listeners") or "").splitlines():
            columns = line.split()
            if len(columns) >= 4 and columns[3].rsplit(":", 1)[-1] == str(port):
                endpoints.append(columns[3].rsplit(":", 1)[0])
        check(f"loopback_port_{port}", bool(endpoints) and
              all(address in {"127.0.0.1", "[::1]", "::1"} for address in endpoints))
    return {"schema": "hsm.linux_workspace_pilot.preflight.v1",
            "status": "environment_ready" if all(c["status"] == "passed" for c in checks) else "blocked",
            "package_0_gate": "pending", "checks": checks, "facts": facts}


def save_report(path, report):
    # Never replace history or follow a report symlink.
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "w") as stream:
        json.dump(report, stream, indent=2)
        stream.write("\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest", type=Path, default=DEFAULT_MANIFEST)
    parser.add_argument("--runtime", type=Path, help="Reviewed native runtime artifact to hash; never executed")
    parser.add_argument("--out", type=Path, required=True, help="New evidence file; existing files are refused")
    args = parser.parse_args()
    try:
        manifest = json.loads(args.manifest.read_text())
        if manifest["schema"] != "hsm.linux_workspace_pilot.manifest.v1":
            raise ValueError("unsupported manifest")
        report = evaluate(manifest, collect_facts(args.runtime))
        report["recorded_at"] = datetime.now(timezone.utc).isoformat()
        report["manifest_sha256"] = digest_file(args.manifest)
        save_report(args.out, report)
        print(json.dumps({"status": report["status"], "package_0_gate": "pending",
                          "report": str(args.out), "blocked_checks":
                          [c["name"] for c in report["checks"] if c["status"] == "blocked"]}))
        return 0 if report["status"] == "environment_ready" else 2
    except (OSError, ValueError, KeyError, TypeError):
        parser.exit(1, "preflight failed: invalid manifest/artifact or evidence path; no report overwritten\n")


if __name__ == "__main__":
    raise SystemExit(main())
