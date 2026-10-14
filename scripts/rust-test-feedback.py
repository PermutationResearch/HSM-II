#!/usr/bin/env python3
"""Bound and measure Cargo library compilation separately from test execution."""

import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time


ROOT = Path(__file__).resolve().parent.parent
STANDALONE_MODULES = ("worker_intent", "model_config", "world_guardrails")


def positive_seconds(value):
    seconds = int(value)
    if seconds <= 0:
        raise argparse.ArgumentTypeError("timeout must be positive")
    return seconds


def run_phase(command, timeout, log, report, name):
    print(f"{name}: budget {timeout}s; log {log}", flush=True)
    started = time.monotonic()
    with log.open("w") as output:
        process = subprocess.Popen(
            command, cwd=ROOT, stdout=output, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        timed_out = False
        try:
            status = process.wait(timeout=timeout)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            timed_out = True
            # Cargo's disk watchdog creates another group inside this session.
            # TERM reaches the wrapper first, which forwards it to Cargo/rustc.
            os.killpg(process.pid, signal.SIGTERM)
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait()
            status = 124
    report[name] = {
        "seconds": round(time.monotonic() - started, 3),
        "exit_code": status, "timed_out": timed_out, "command": command,
    }
    print(f"{name}: {report[name]['seconds']}s, exit {status}", flush=True)
    return status


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    selection = parser.add_mutually_exclusive_group(required=True)
    selection.add_argument("--filter", help="libtest name substring; never silently empty")
    selection.add_argument("--full", action="store_true", help="explicitly run all library tests")
    target = parser.add_mutually_exclusive_group()
    target.add_argument("--package", default="hyper-stigmergy")
    target.add_argument("--module", choices=STANDALONE_MODULES,
                        help="compile an audited std-only source module without the root graph")
    parser.add_argument("--build-timeout", type=positive_seconds, default=600)
    parser.add_argument("--test-timeout", type=positive_seconds, default=120)
    parser.add_argument("--no-default-features", action="store_true")
    parser.add_argument("--features")
    parser.add_argument("--output", type=Path, help="new directory for logs and timing.json")
    parser.add_argument("--cargo-wrapper", type=Path, default=ROOT / "scripts/cargo-reliable.sh")
    args = parser.parse_args()
    if args.filter is not None and not args.filter.strip():
        parser.error("--filter must be nonempty; use --full for all tests")
    if args.module and (args.features or args.no_default_features):
        parser.error("standalone modules do not support Cargo feature selection")
    if args.output:
        directory = args.output.resolve()
        directory.mkdir(parents=True, exist_ok=False)
    else:
        directory = Path(tempfile.mkdtemp(prefix="hsm-rust-feedback-"))
    report = {"package": None if args.module else args.package, "module": args.module,
              "filter": args.filter, "status": "incomplete"}
    print(f"Evidence: {directory}", flush=True)
    try:
        command = ["bash", str(args.cargo_wrapper.resolve()), "test", "--locked",
                   "-p", args.package, "--lib", "--no-run", "--message-format=json"]
        if args.no_default_features:
            command.append("--no-default-features")
        if args.features:
            command.extend(["--features", args.features])
        if args.module:
            executable = directory / "module-tests"
            command = ["rustc", "--edition=2021", "--test",
                       str(ROOT / "src" / f"{args.module}.rs"),
                       "-C", "debuginfo=0", "-o", str(executable)]
        build_log = directory / "build.log"
        status = run_phase(command, args.build_timeout, build_log, report, "build")
        if status:
            report["status"] = "build_failed"
            return status
        executables = {str(executable)} if args.module else set()
        for line in build_log.read_text().splitlines():
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            if (event.get("reason") == "compiler-artifact"
                    and event.get("profile", {}).get("test")
                    and event.get("executable")):
                executables.add(event["executable"])
        if len(executables) != 1:
            report["status"] = "missing_or_ambiguous_test_binary"
            print(f"Expected one library test binary; found {len(executables)}", flush=True)
            return 1
        harness = [executables.pop()]
        if args.filter:
            harness.append(args.filter)
        listing = directory / "list.log"
        status = run_phase(harness + ["--list"], 30, listing, report, "list")
        if status:
            report["status"] = "list_failed"
            return status
        count = sum(line.endswith(": test") for line in listing.read_text().splitlines())
        report["selected_tests"] = count
        if count == 0:
            report["status"] = "empty_selection"
            print("No tests selected; refusing to report success", flush=True)
            return 1
        print(f"Selected {count} tests", flush=True)
        # Cargo supplies package cwd, runtime environment and dynamic library
        # paths. Keep that behavior rather than executing the artifact directly.
        # This phase includes Cargo's warm freshness check; a concurrent source
        # edit can trigger another build, still bounded by the execution budget.
        test_command = [arg for arg in command if arg not in
                        ("--no-run", "--message-format=json")]
        if args.filter:
            test_command.append(args.filter)
        test_command.extend(["--", "--nocapture"])
        if args.module:
            os.environ.setdefault("RUST_MIN_STACK", "8388608")
            test_command = harness + ["--nocapture"]
        status = run_phase(test_command, args.test_timeout,
                           directory / "tests.log", report, "tests")
        report["status"] = "passed" if status == 0 else "tests_failed"
        return status
    finally:
        (directory / "timing.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    raise SystemExit(main())
