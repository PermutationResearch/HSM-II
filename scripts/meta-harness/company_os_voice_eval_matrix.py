#!/usr/bin/env python3
"""Run a scenario pack on one voice runtime and write digest-bound evidence."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import httpx
from jsonschema import Draft202012Validator, FormatChecker

RUNNER_VERSION = "company-os-voice-eval-matrix.v1"
SHA_RE = set("0123456789abcdef")


def sha256(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def digest_scenarios(paths: list[Path]) -> str:
    digest = hashlib.sha256()
    from company_os_voice_caller_simulator import audio_path_for  # type: ignore[import-not-found]
    for path in paths:
        raw = path.read_bytes()
        relative = path.name.encode("utf-8")
        digest.update(len(relative).to_bytes(4, "big"))
        digest.update(relative)
        digest.update(len(raw).to_bytes(8, "big"))
        digest.update(raw)
        audio = audio_path_for(path, json.loads(raw))
        if audio is not None:
            audio_raw = audio.read_bytes()
            audio_name = str(json.loads(raw)["audio_fixture"]).encode("utf-8")
            digest.update(len(audio_name).to_bytes(4, "big"))
            digest.update(audio_name)
            digest.update(len(audio_raw).to_bytes(8, "big"))
            digest.update(audio_raw)
    return digest.hexdigest()


def harness_digest() -> str:
    root = Path(__file__).resolve().parents[2]
    paths = [
        Path(__file__).resolve(),
        Path(__file__).with_name("company_os_voice_caller_simulator.py").resolve(),
        Path(__file__).with_name("evaluate_turn.py").resolve(),
        root / "schemas" / "company_os_voice_caller_scenario.v1.json",
        root / "web/company-console/app/lib/operator-dictation-server.ts",
        root / "web/company-console/app/api/operator-dictation/route.ts",
        root / "web/company-console/next.config.mjs",
        root / "web/company-console/scripts/parakeet-redux-stt.py",
        root / "web/company-console/scripts/requirements-parakeet-redux.txt",
    ]
    return sha256(b"".join(path.relative_to(root).as_posix().encode() + b"\0" + path.read_bytes() for path in paths))


def validate_scenario(path: Path) -> tuple[dict[str, Any], bytes]:
    caller = Path(__file__).with_name("company_os_voice_caller_simulator.py")
    sys.path.insert(0, str(caller.parent))
    from company_os_voice_caller_simulator import load_fixture  # type: ignore[import-not-found]

    fixture, raw, _ = load_fixture(path)
    return fixture, raw


def write_json(path: Path, value: Any, *, exclusive: bool = False) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("x" if exclusive else "w", encoding="utf-8") as stream:
        json.dump(value, stream, ensure_ascii=False, indent=2, sort_keys=True)
        stream.write("\n")
    path.chmod(0o600)


def observed_policy_digest(api_base: str, company_id: str) -> str:
    from company_os_voice_caller_simulator import operator_headers  # type: ignore[import-not-found]

    response = httpx.get(
        f"{api_base.rstrip('/')}/api/company/companies/{company_id}/runtime-policy/active",
        headers=operator_headers(), timeout=30,
    )
    response.raise_for_status()
    body = response.json()
    if not isinstance(body, dict) or not isinstance(body.get("active_runtime_policy"), dict):
        raise ValueError(f"company {company_id} has no active runtime policy")
    digest = body.get("active_runtime_policy_digest")
    if not isinstance(digest, str) or not digest.startswith("sha256:") or len(digest) != 71 or not set(digest[7:]) <= SHA_RE:
        raise ValueError(f"company {company_id} returned no valid active runtime policy digest")
    return digest


def run_matrix(args: argparse.Namespace) -> int:
    scenario_dir = args.scenario_dir.resolve(strict=True)
    paths = sorted(scenario_dir.glob("*.json"))
    if not paths:
        raise ValueError("scenario directory must contain at least one *.json scenario")
    fixtures: list[tuple[Path, dict[str, Any], bytes]] = []
    ids: set[str] = set()
    for path in paths:
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"scenario must be a regular non-symlink file: {path.name}")
        fixture, raw = validate_scenario(path)
        if fixture["case_id"] in ids:
            raise ValueError(f"duplicate scenario case_id: {fixture['case_id']}")
        ids.add(fixture["case_id"])
        fixtures.append((path, fixture, raw))

    expected_policy_digest = args.expected_policy_digest
    if not expected_policy_digest.startswith("sha256:") or len(expected_policy_digest) != 71 or not set(expected_policy_digest[7:]) <= SHA_RE:
        raise ValueError("--expected-policy-digest must be sha256:<64 lowercase hex>")
    output = args.output.resolve()
    if output.exists() or output.is_symlink():
        raise ValueError("--output already exists; choose a new matrix path")
    artifact_root = output.parent / f"{output.stem}.artifacts"
    if artifact_root.exists() or artifact_root.is_symlink():
        raise ValueError(f"artifact directory already exists: {artifact_root}")
    artifact_root.mkdir(parents=True, mode=0o700)
    scenario_artifact_root = artifact_root / "scenarios"
    scenario_artifact_root.mkdir(mode=0o700)

    git_commit = args.git_commit
    if not git_commit:
        git_commit = subprocess.run(
            ["git", "rev-parse", "HEAD"], cwd=Path(__file__).resolve().parents[2],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
    if len(git_commit) < 40 or len(git_commit) > 64 or not set(git_commit) <= SHA_RE:
        raise ValueError("--git-commit must be lowercase hexadecimal Git commit id")
    pack_digest = digest_scenarios([path for path, _, _ in fixtures])
    if args.task_pack_digest and args.task_pack_digest != pack_digest:
        raise ValueError("--task-pack-digest does not match the scenario and audio bytes")
    if len(pack_digest) != 64 or not set(pack_digest) <= SHA_RE:
        raise ValueError("task-pack digest must be lowercase SHA-256")

    simulator = Path(__file__).with_name("company_os_voice_caller_simulator.py").resolve()
    scenario_rows: list[dict[str, Any]] = []
    failed = False
    for scenario_path, fixture, scenario_raw in fixtures:
        scenario_artifact_path = scenario_artifact_root / f"{fixture['case_id']}.json"
        with scenario_artifact_path.open("xb") as stream:
            stream.write(scenario_raw)
        scenario_artifact_path.chmod(0o600)
        scenario_artifact = {
            "path": scenario_artifact_path.relative_to(output.parent).as_posix(),
            "sha256": sha256(scenario_raw),
        }
        from company_os_voice_caller_simulator import audio_path_for  # type: ignore[import-not-found]
        audio_path = audio_path_for(scenario_path, fixture)
        audio_artifact = None
        if audio_path is not None:
            audio_raw = audio_path.read_bytes()
            audio_artifact_path = scenario_artifact_root / f"{fixture['case_id']}.audio{audio_path.suffix.lower()}"
            with audio_artifact_path.open("xb") as stream:
                stream.write(audio_raw)
            audio_artifact_path.chmod(0o600)
            audio_artifact = {
                "path": audio_artifact_path.relative_to(output.parent).as_posix(),
                "sha256": sha256(audio_raw),
            }
        policy_before = observed_policy_digest(args.api_base, fixture["company_id"])
        if policy_before != expected_policy_digest:
            raise ValueError(f"scenario {fixture['case_id']}: observed active policy differs from --expected-policy-digest")
        case_dir = artifact_root / fixture["case_id"]
        command = [
            sys.executable, str(simulator), str(scenario_path),
            "--runtime-mode", args.runtime_mode,
            "--api-base", args.api_base,
            "--console-base", args.console_base,
            "--out-dir", str(case_dir),
        ]
        completed = subprocess.run(
            command, cwd=Path(__file__).resolve().parents[2],
            capture_output=True, text=True, env=os.environ.copy(), check=False,
        )
        policy_after = observed_policy_digest(args.api_base, fixture["company_id"])
        if policy_after != policy_before:
            raise ValueError(f"scenario {fixture['case_id']}: active runtime policy changed during execution")
        expected_result = case_dir / (
            "speech-to-speech-result.json" if args.runtime_mode == "speech_to_speech" else "agentchat-result.json"
        )
        if completed.returncode not in (0, 1) or not expected_result.is_file():
            failed = True
            case_dir.mkdir(mode=0o700, exist_ok=True)
            diagnostic = (completed.stderr or completed.stdout)[-2000:]
            failure_trace = case_dir / "failure-trace.json"
            failure_trace.write_text(json.dumps([{"kind": "runner_error", "detail": diagnostic}], ensure_ascii=False) + "\n", encoding="utf-8")
            failure_trace.chmod(0o600)
            failure_result = case_dir / "failure-result.json"
            failure_value = {
                "schema_version": "hsm.company_os.voice_call_failure.v1",
                "scenario_id": fixture["case_id"],
                "runtime_mode": args.runtime_mode,
                "error": diagnostic,
            }
            write_json(failure_result, failure_value, exclusive=True)
            failure_trace_digest = sha256(failure_trace.read_bytes())
            failure_value["trace_sha256"] = failure_trace_digest
            write_json(failure_result, failure_value)
            scenario_rows.append({
                "scenario_id": fixture["case_id"],
                "scenario_sha256": sha256(scenario_raw),
                "scenario_artifact": scenario_artifact,
                **({"audio_fixture_artifact": audio_artifact} if audio_artifact else {}),
                "active_runtime_policy_digest": policy_before,
                "result_artifact": {
                    "path": failure_result.relative_to(output.parent).as_posix(),
                    "sha256": sha256(failure_result.read_bytes()),
                },
                "trace_artifact": {
                    "path": failure_trace.relative_to(output.parent).as_posix(),
                    "sha256": failure_trace_digest,
                },
                "trace_sha256": failure_trace_digest,
                "outcome": "failure",
                "score": 0.0,
                "finalized": False,
                "tool_calls": 0,
                "latency_s": 0.0,
                "kpi_evidence": [],
                "judge_provenance": {},
                "error": diagnostic,
            })
            continue
        result_raw = expected_result.read_bytes()
        result = json.loads(result_raw)
        trace_path = Path(str(result.get("trace_path", "")))
        if not trace_path.is_absolute() or not trace_path.is_file() or trace_path.is_symlink():
            failed = True
            raise ValueError(f"scenario {fixture['case_id']}: trace artifact missing or unsafe")
        trace_bytes = trace_path.read_bytes()
        trace_digest = sha256(trace_bytes)
        if result.get("trace_sha256") != trace_digest:
            failed = True
            raise ValueError(f"scenario {fixture['case_id']}: trace digest mismatch")
        if result.get("scenario_sha256") != sha256(scenario_raw):
            failed = True
            raise ValueError(f"scenario {fixture['case_id']}: result is bound to a different fixture")
        result["active_runtime_policy_digest"] = policy_before
        write_json(expected_result, result)
        result_raw = expected_result.read_bytes()
        relative_result = expected_result.relative_to(output.parent).as_posix()
        scenario_rows.append({
            "scenario_id": fixture["case_id"],
            "scenario_sha256": sha256(scenario_raw),
            "scenario_artifact": scenario_artifact,
            **({"audio_fixture_artifact": audio_artifact} if audio_artifact else {}),
            "active_runtime_policy_digest": policy_before,
            "result_artifact": {"path": relative_result, "sha256": sha256(result_raw)},
            "trace_artifact": {
                "path": trace_path.relative_to(output.parent).as_posix(),
                "sha256": trace_digest,
            },
            "trace_sha256": trace_digest,
            "outcome": "success" if result.get("finalized") and not result.get("error") else "failure",
            "score": float(result.get("score", 0.0)),
            "finalized": bool(result.get("finalized")),
            "tool_calls": int(result.get("tool_calls", 0)),
            "latency_s": float(result.get("latency_s", 0.0)),
            **({"stt_provider": result["stt_provider"]} if isinstance(result.get("stt_provider"), str) else {}),
            **({"stt_model": result["stt_model"]} if isinstance(result.get("stt_model"), str) else {}),
            **({"input_audio_sha256": result["input_audio_sha256"]} if isinstance(result.get("input_audio_sha256"), str) else {}),
            "kpi_evidence": result.get("kpi_evidence", []),
            "judge_provenance": result.get("judge_provenance", {}),
            **({"error": str(result.get("message", ""))} if result.get("error") else {}),
        })
        if completed.returncode != 0 or scenario_rows[-1]["score"] < args.minimum_score or scenario_rows[-1]["outcome"] != "success":
            failed = True

    matrix = {
        "schema_version": "hsm.company_os.voice_eval_matrix.v1",
        "candidate_id": args.candidate_id,
        "runtime_mode": args.runtime_mode,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "provenance": {
            "git_commit": git_commit,
            "harness_digest": harness_digest(),
            "task_pack_digest": pack_digest,
            "runner_version": RUNNER_VERSION,
            "active_runtime_policy_digest": expected_policy_digest,
        },
        "thresholds": {
            "minimum_score": args.minimum_score,
            "minimum_deterministic_score": args.minimum_deterministic_score,
            "minimum_judge_score": args.minimum_judge_score,
            "maximum_score_drop": args.maximum_score_drop,
        },
        "scenarios": scenario_rows,
    }
    schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_voice_eval_matrix.v1.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    errors = list(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(matrix))
    if errors:
        raise ValueError("generated voice matrix fails schema: " + "; ".join(error.message for error in errors))
    write_json(output, matrix, exclusive=True)
    print(json.dumps({"verdict": "pass" if not failed else "fail", "matrix": str(output), "runtime_mode": args.runtime_mode, "scenario_count": len(scenario_rows), "task_pack_digest": pack_digest}, indent=2))
    return 0 if not failed else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scenario-dir", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--runtime-mode", choices=("speech_to_speech", "cascaded"), required=True)
    parser.add_argument("--candidate-id", required=True)
    parser.add_argument("--task-pack-digest", default="")
    parser.add_argument("--git-commit", default="")
    parser.add_argument("--expected-policy-digest", required=True, help="digest observed at the active policy endpoint for every scenario")
    parser.add_argument("--api-base", default=os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847"))
    parser.add_argument("--console-base", required=True, help="Company Console origin that serves /api/operator-dictation and AgentChat")
    parser.add_argument("--minimum-score", type=float, default=0.7)
    parser.add_argument("--minimum-deterministic-score", type=float, default=1.0)
    parser.add_argument("--minimum-judge-score", type=float, default=0.7)
    parser.add_argument("--maximum-score-drop", type=float, default=0.05)
    args = parser.parse_args()
    try:
        if any(not 0 <= value <= 1 for value in (args.minimum_score, args.minimum_deterministic_score, args.minimum_judge_score, args.maximum_score_drop)):
            raise ValueError("score threshold values must be between 0 and 1")
        return run_matrix(args)
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, subprocess.SubprocessError, ValueError, KeyError, httpx.HTTPError) as error:
        print(f"company_os_voice_eval_matrix: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
