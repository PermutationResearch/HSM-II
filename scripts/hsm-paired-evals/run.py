#!/usr/bin/env python3
"""Prepare or run the paired HSM benchmark with private, out-of-repo evidence."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import codex_readiness
from connector import serve
from evidence import assess
from fixtures import (
    ARMS,
    FILES,
    PROMPTS,
    RESEARCH,
    check_fresh,
    prepare,
    run_root,
    workspace,
    write_json,
)
from sandbox import check, require_sandbox

RUNNER = Path(__file__).resolve()


def binary(name):
    resolved = shutil.which(name)
    if not resolved:
        raise ValueError(f"Executable not found: {name}.")
    return Path(resolved).absolute()


def connector_options(root, case, arm, node):
    return {
        "command": sys.executable,
        "args": [str(RUNNER), "serve", str(root), case, arm, "--node", str(node)],
    }


def ready(root, case, model, codex, node):
    work = check_fresh(root, case, "codex")
    return codex_readiness.check(
        codex,
        model=model,
        work=work,
        path=next(iter(FILES[case])),
        **connector_options(root, case, "codex", node),
    )


def calibrate(root, node, *, record=False):
    require_sandbox()
    for arm in (*ARMS, "reference"):
        work = workspace(root, RESEARCH, arm)
        result = check(work, node)
        if not result["completed"] or result["tests_executed"] != 1:
            raise ValueError(f"{arm} calibration must complete and execute one test.")
        if arm == "reference":
            expected = result["exit_code"] == 0
        else:
            expected = (
                result["exit_code"] == 1
                and "AssertionError" in result["output"]
                and "live Research series" in result["output"]
            )
        if record:
            write_json(work.parent / "calibration.json", result)
        if not expected:
            raise ValueError(
                f"{arm} calibration did not produce the expected Research outcome."
            )


def trial_command(root, case, arm, model, executable, node, work, options):
    if arm == "codex":
        return [
            str(executable),
            "exec",
            "--json",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            *options,
            "-m",
            model,
            "-c",
            'model_reasoning_effort="medium"',
            "-s",
            "read-only",
            "-C",
            str(work),
            "--skip-git-repo-check",
            "-o",
            str(work.parent / "final.txt"),
            "-",
        ]
    mcp = {"mcpServers": {"hsm_eval": connector_options(root, case, arm, node)}}
    return [
        str(executable),
        "-p",
        "--restricted",
        "--strict-mcp-config",
        "--mcp-config",
        json.dumps(mcp),
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--tools",
        "",
        "--allowedTools",
        "mcp__hsm_eval__*",
        "--permission-mode",
        "default",
        "--model",
        model,
        "--max-budget-usd",
        "0.80",
    ]


def run_trial(root, case, arm, model, executable, node, options, receipt):
    work = check_fresh(root, case, arm)
    if arm == "codex" and (
        not receipt or receipt.get("ready") is not True or receipt.get("model") != model
    ):
        raise ValueError("Codex readiness must pass for the exact trial model.")
    command = trial_command(root, case, arm, model, executable, node, work, options)
    trial = work.parent
    started = time.monotonic()
    with (
        (trial / "stream.jsonl").open("x") as out,
        (trial / "stderr.txt").open("x") as err,
    ):
        try:
            result = subprocess.run(
                command,
                cwd=work,
                input=PROMPTS[case],
                text=True,
                stdout=out,
                stderr=err,
                timeout=240,
                check=False,
            )
            status = result.returncode
        except subprocess.TimeoutExpired:
            status = 124
    write_json(
        trial / "run.json",
        {
            "requested_model": model,
            "exit_code": status,
            "seconds": round(time.monotonic() - started, 1),
            "readiness": receipt,
        },
    )
    return assess(root, work, case, arm, model, node)


def run_pair(root, args):
    node = binary(args.node)
    executables = {"codex": binary(args.codex), "claude": binary(args.claude)}
    models = {"codex": args.codex_model, "claude": args.claude_model}
    for case in FILES:
        for arm in ARMS:
            check_fresh(root, case, arm)
    calibrate(root, node, record=True)
    # Qualify every Codex fixture before launching either vendor's model.
    ready_pairs = {
        case: ready(root, case, models["codex"], executables["codex"], node)
        for case in FILES
    }
    results = []
    for case in FILES:
        for arm in ARMS:
            options, receipt = ready_pairs[case] if arm == "codex" else ([], None)
            outcome = run_trial(
                root, case, arm, models[arm], executables[arm], node, options, receipt
            )
            results.append({"case": case, "harness": arm, **outcome})
            print(f"{case} / {arm}: {outcome['status']}", flush=True)
    write_json(root / "results.json", results)
    return (
        2
        if any(r["status"] == "incomplete" for r in results)
        else int(any(r["status"] == "failed" for r in results))
    )


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    prep = commands.add_parser(
        "prepare", help="Create a private run directory without using a model"
    )
    prep.add_argument("--output-parent", type=Path, default=Path(tempfile.gettempdir()))
    replay = commands.add_parser(
        "calibrate", help="Verify the historical red and green Research fixtures"
    )
    probe = commands.add_parser(
        "readiness", help="Check Codex without starting a model turn"
    )
    run = commands.add_parser("run", help="Run and grade the three paired tasks")
    broker = commands.add_parser("serve", help=argparse.SUPPRESS)
    for cmd in (replay, probe, run, broker):
        cmd.add_argument("run_dir", type=Path)
        cmd.add_argument("--node", default="node")
    for cmd in (probe, run):
        cmd.add_argument("--codex", default="codex")
        cmd.add_argument("--codex-model", required=True)
    for cmd in (probe, broker):
        cmd.add_argument("case", choices=FILES)
    broker.add_argument("arm", choices=ARMS)
    run.add_argument("--claude", default="claude")
    run.add_argument(
        "--claude-model",
        required=True,
        help="Full Claude model ID, as reported by Claude Code",
    )
    run.add_argument(
        "--confirm-spend",
        action="store_true",
        help="Authorize the six live model turns",
    )
    args = parser.parse_args()
    if args.command == "run" and not args.confirm_spend:
        parser.error("Live evals require --confirm-spend.")
    try:
        if args.command == "prepare":
            print(prepare(args.output_parent))
            return 0
        root = run_root(args.run_dir)
        if args.command == "calibrate":
            for arm in ARMS:
                check_fresh(root, RESEARCH, arm)
            calibrate(root, binary(args.node))
            print(
                "Research calibration passed: two expected failures and one shipped pass."
            )
        elif args.command == "readiness":
            _, receipt = ready(
                root, args.case, args.codex_model, binary(args.codex), binary(args.node)
            )
            print(json.dumps(receipt))
        elif args.command == "serve":
            serve(workspace(root, args.case, args.arm), args.case, binary(args.node))
        else:
            return run_pair(root, args)
        return 0
    except (
        ValueError,
        OSError,
        subprocess.SubprocessError,
        codex_readiness.ReadinessError,
    ) as error:
        print(f"HSM paired eval: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
