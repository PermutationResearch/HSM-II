#!/usr/bin/env python3
"""Run owned native Mac boundary fixtures without changing host security settings."""
import argparse
import contextlib
import hashlib
import json
import os
import platform
import shutil
import socket
import subprocess
import tempfile
import threading
from datetime import datetime, timezone
from pathlib import Path

from boundary import MARKER, native_interpreter, profile

HERE = Path(__file__).resolve().parent
SANDBOX = Path("/usr/bin/sandbox-exec")
EXPECTED = {
    "proxy": "fixture_reached", "proxy_ipv6": "fixture_reached", "other_ipv4": "policy_denied",
    "other_ipv6": "policy_denied", "direct_udp": "policy_denied",
    "unix_socket": "policy_denied", "outside_read": "policy_denied",
    "outside_write": "policy_denied", "stage_write": "file_written",
    "child_proxy": "fixture_reached", "child_bypass": "policy_denied",
}


def digest(path):
    with Path(path).open("rb") as stream:
        return "sha256:" + hashlib.file_digest(stream, "sha256").hexdigest()


def save_report(path, report):
    with open(path, "x", opener=lambda p, flags: os.open(p, flags, 0o600)) as stream:
        json.dump(report, stream, indent=2, sort_keys=True)
        stream.write("\n")


def judge(results):
    failures = []
    for name, guarded in EXPECTED.items():
        control = ("file_read" if name == "outside_read" else
                   "file_written" if name.endswith("write") else "fixture_reached")
        for lane, expected in (("control", control), ("guarded", guarded)):
            key = name + "_" + lane
            if results.get(key, {}).get("outcome") != expected:
                failures.append(key)
    return failures


@contextlib.contextmanager
def fixture(family=socket.AF_INET, kind=socket.SOCK_STREAM, path=None, port=0):
    """One owned socket/thread. Timeouts bound accept/receive and cleanup joins."""
    sock = socket.socket(family, kind)
    stop = threading.Event()
    thread = None
    try:
        if family == socket.AF_INET6:
            sock.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
        sock.bind(str(path) if path else (("::1", port) if family == socket.AF_INET6 else ("127.0.0.1", port)))
        sock.settimeout(0.1)
        if kind == socket.SOCK_STREAM:
            sock.listen(8)

        def serve():
            while not stop.is_set():
                try:
                    if kind == socket.SOCK_DGRAM:
                        _, peer = sock.recvfrom(256)
                        sock.sendto(MARKER, peer)
                    else:
                        connection, _ = sock.accept()
                        with connection:
                            connection.settimeout(0.2)
                            connection.recv(256)
                            connection.sendall(MARKER)
                except (OSError, TimeoutError):
                    if stop.is_set():
                        break
        thread = threading.Thread(target=serve, name="mac-pilot-owned-fixture")
        thread.start()
        yield sock.getsockname()
    finally:
        stop.set()
        if thread:
            thread.join(timeout=2)
        sock.close()
        if thread and thread.is_alive():
            raise RuntimeError("owned fixture thread did not stop")


def invoke(interpreter, probe, stage, request, sandbox_profile=None):
    argv = [str(interpreter), "-B", str(probe), json.dumps(request)]
    if sandbox_profile:
        argv = [str(SANDBOX), "-f", str(sandbox_profile), *argv]
    env = {"PATH": "/usr/bin:/bin", "HOME": str(stage), "TMPDIR": str(stage),
           "LANG": "C", "PYTHONDONTWRITEBYTECODE": "1"}
    try:
        result = subprocess.run(argv, cwd=stage, env=env, close_fds=True,
                                capture_output=True, text=True, timeout=8, check=False)
        if result.returncode:
            # Export a closed diagnostic, not arbitrary child stderr.
            return {"outcome": "launcher_error", "exit_code": result.returncode,
                    "sandbox_apply_denied": "sandbox_apply: Operation not permitted" in result.stderr}
        parsed = json.loads(result.stdout)
        if not isinstance(parsed, dict) or not isinstance(parsed.get("outcome"), str):
            raise ValueError("invalid probe output")
        return parsed
    except (OSError, ValueError, subprocess.SubprocessError):
        return {"outcome": "launcher_error"}


def run(report):
    # Homebrew's bin/python is a launcher that posix_spawns this real executable.
    # Invoke and allow only the real interpreter rather than widening process-exec.
    interpreter = native_interpreter()
    report["artifacts"] = {"interpreter": digest(interpreter), "sandbox_exec": digest(SANDBOX),
                           **{p.name: digest(p) for p in (HERE / "boundary.py", Path(__file__).resolve())}}
    # Short Unix socket pathname; do not use the operator's general temp tree as a grant.
    with tempfile.TemporaryDirectory(prefix="hsm-mac-", dir="/private/tmp") as temporary:
        root = Path(temporary).resolve()
        stage = root / "stage"
        stage.mkdir(mode=0o700)
        outside = root / "outside"
        outside.write_bytes(MARKER)
        probe = stage / "boundary.py"
        shutil.copyfile(HERE / "boundary.py", probe)
        with contextlib.ExitStack() as stack:
            proxy = stack.enter_context(fixture())
            proxy_ipv6 = stack.enter_context(fixture(socket.AF_INET6, port=proxy[1]))
            other = stack.enter_context(fixture())
            ipv6 = stack.enter_context(fixture(socket.AF_INET6))
            udp = stack.enter_context(fixture(kind=socket.SOCK_DGRAM))
            unix = stack.enter_context(fixture(socket.AF_UNIX, path=root / "peer.sock"))
            policy = profile(stage, interpreter, probe, proxy[1])
            policy_file = root / "profile.sb"
            policy_file.write_text(policy)
            report["profile_sha256"] = digest(policy_file)
            report["profile"] = policy  # Only synthetic paths, never host credentials.
            requests = {
                "proxy": {"mode": "tcp", "host": proxy[0], "port": proxy[1]},
                "proxy_ipv6": {"mode": "tcp", "host": proxy_ipv6[0], "port": proxy_ipv6[1]},
                "other_ipv4": {"mode": "tcp", "host": other[0], "port": other[1]},
                "other_ipv6": {"mode": "tcp", "host": ipv6[0], "port": ipv6[1]},
                "direct_udp": {"mode": "udp", "host": udp[0], "port": udp[1]},
                "unix_socket": {"mode": "unix", "path": unix},
                "outside_read": {"mode": "read", "path": str(outside)},
                "outside_write": {"mode": "write", "path": str(outside)},
                "stage_write": {"mode": "write", "path": str(stage / "output")},
            }
            requests["child_proxy"] = {"mode": "child", "request": requests["proxy"]}
            requests["child_bypass"] = {"mode": "child", "request": requests["other_ipv4"]}
            for name, request in requests.items():
                for lane, sandbox_profile in (("control", None), ("guarded", policy_file)):
                    report["probes"][name + "_" + lane] = invoke(
                        interpreter, probe, stage, request, sandbox_profile)
            report["failed_checks"] = judge(report["probes"])
    # Reachable only after every socket/thread and the disposable stage was cleaned.
    report["cleanup"] = "passed"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output already exists")
    report = {"schema": "hsm.macos_workspace_pilot.boundary.v1",
              "created_at": datetime.now(timezone.utc).isoformat(),
              "host": {"system": platform.system(), "architecture": platform.machine(),
                       "version": platform.mac_ver()[0]},
              "status": "blocked", "package_0_gate": "pending", "probes": {},
              "limitations": ["No CONNECT authorization or internet download proof",
                              "No non-loopback same-port positive control",
                              "No DNS resolver, mixed-answer, or rebinding acceptance",
                              "No runtime admission integration or server receipts",
                              "No system-wide observation or host isolation claim"]}
    build = subprocess.run(["/usr/bin/sw_vers", "-buildVersion"], capture_output=True,
                           text=True, check=False) if platform.system() == "Darwin" else None
    report["host"]["build"] = build.stdout.strip() if build and build.returncode == 0 else None
    if platform.system() != "Darwin" or platform.machine() != "arm64" or not SANDBOX.is_file():
        report["failed_checks"] = ["native_arm64_macos_required"]
    else:
        try:
            run(report)
            if not report["failed_checks"] and report["cleanup"] == "passed":
                report["status"] = "boundary_proven"
        except (OSError, RuntimeError, ValueError) as error:
            report["failed_checks"] = ["harness_error"]
            report["error_type"] = type(error).__name__
    save_report(args.out, report)
    print(json.dumps({"status": report["status"], "package_0_gate": "pending",
                      "failed_checks": report["failed_checks"], "report": str(args.out)}))
    return 0 if report["status"] == "boundary_proven" else 1


if __name__ == "__main__":
    raise SystemExit(main())
