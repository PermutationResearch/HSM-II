#!/usr/bin/env python3
"""Run one cascaded caller fixture through FluidVoice dictation and Company OS AgentChat.

The fixture can contain text or a relative audio file. This exercises the real
operator-dictation endpoint, the deployed AgentChat worker, and its existing
deterministic/judge verifiers. It is not a full-duplex speech-to-speech driver.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import mimetypes
import os
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

import httpx
from jsonschema import Draft202012Validator, FormatChecker

MAX_AUDIO_BYTES = 25 * 1024 * 1024
RUNNER_VERSION = "company-os-voice-caller-simulator.v1"


def load_fixture(path: Path) -> tuple[dict[str, Any], bytes, dict[str, Any]]:
    raw = path.read_bytes()
    fixture = json.loads(raw)
    schema_path = Path(__file__).resolve().parents[2] / "schemas" / "company_os_voice_caller_scenario.v1.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    if not isinstance(fixture, dict):
        raise ValueError("scenario fixture must be a JSON object")
    errors = sorted(Draft202012Validator(schema, format_checker=FormatChecker()).iter_errors(fixture), key=lambda e: list(e.absolute_path))
    if errors:
        details = "\n".join(f"{list(error.absolute_path)}: {error.message}" for error in errors)
        raise ValueError(f"scenario fixture does not match its schema:\n{details}")
    return fixture, raw, schema


def audio_path_for(fixture_path: Path, fixture: dict[str, Any]) -> Path | None:
    raw = fixture.get("audio_fixture")
    if raw is None:
        return None
    relative = Path(str(raw))
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError("audio_fixture must be a relative path below the scenario file directory")
    root = fixture_path.resolve().parent
    target = root / relative
    cursor = root
    for part in relative.parts:
        cursor = cursor / part
        if cursor.is_symlink():
            raise ValueError("audio_fixture paths must not contain symlinks")
    resolved = target.resolve(strict=True)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError("audio_fixture resolves outside the scenario directory") from error
    if not resolved.is_file():
        raise ValueError("audio_fixture must name a regular file")
    if resolved.stat().st_size == 0 or resolved.stat().st_size > MAX_AUDIO_BYTES:
        raise ValueError(f"audio_fixture must be between 1 and {MAX_AUDIO_BYTES} bytes")
    return resolved


def operator_headers() -> dict[str, str]:
    token = (os.environ.get("OPERATOR_SECRET") or os.environ.get("HSM_OPERATOR_SECRET") or "").strip()
    if not token:
        raise RuntimeError("OPERATOR_SECRET or HSM_OPERATOR_SECRET is required for /api/operator-dictation")
    return {"Authorization": f"Bearer {token}"}


def dictation_result(fixture: dict[str, Any], audio_path: Path | None, console_base: str) -> dict[str, Any]:
    console = console_base.rstrip("/")
    body: dict[str, Any] = {
        "companyId": fixture["company_id"],
        "context": fixture.get("context", ""),
        "destination": "agentchat",
        "persona": fixture["persona"],
    }
    with httpx.Client(timeout=180.0) as client:
        if audio_path is None:
            body["transcript"] = fixture["transcript"]
            response = client.post(f"{console}/api/operator-dictation", json=body, headers=operator_headers())
        else:
            mime = mimetypes.guess_type(audio_path.name)[0] or "audio/webm"
            with audio_path.open("rb") as stream:
                response = client.post(
                    f"{console}/api/operator-dictation",
                    data=body,
                    files={"audio": (audio_path.name, stream, mime)},
                    headers=operator_headers(),
                )
    if response.status_code >= 400:
        raise RuntimeError(f"operator-dictation returned HTTP {response.status_code}: {response.text[:1000]}")
    result = response.json()
    if not isinstance(result, dict) or not isinstance(result.get("transcript"), str) or not result["transcript"].strip():
        raise ValueError("operator-dictation response did not contain a non-empty transcript")
    if audio_path is None:
        result["sttProvider"] = "scenario_transcript"
        result["sttModel"] = "fixture"
    return result


def speech_to_speech_result(
    fixture: dict[str, Any], scenario_path: Path, out_dir: Path, api_base: str, console_base: str
) -> dict[str, Any]:
    """Invoke an installed live speech-to-speech caller adapter over a strict JSON protocol."""
    raw_command = (os.environ.get("HSM_SPEECH_TO_SPEECH_CALLER_COMMAND") or "").strip()
    if not raw_command:
        raise RuntimeError(
            "speech-to-speech requires HSM_SPEECH_TO_SPEECH_CALLER_COMMAND: "
            "a JSON argv array for the installed realtime caller adapter"
        )
    try:
        command = json.loads(raw_command)
    except json.JSONDecodeError as error:
        raise ValueError("HSM_SPEECH_TO_SPEECH_CALLER_COMMAND must be a JSON argv array") from error
    if not isinstance(command, list) or not command or not all(isinstance(part, str) and part for part in command):
        raise ValueError("HSM_SPEECH_TO_SPEECH_CALLER_COMMAND must be a non-empty JSON argv array")
    request = {
        "protocol": "hsm.company_os.voice_call_request.v1",
        "runtime_mode": "speech_to_speech",
        "scenario_path": str(scenario_path),
        "scenario": fixture,
        "api_base": api_base,
        "console_base": console_base,
        "artifacts_dir": str(out_dir),
        "operator_secret_env": "OPERATOR_SECRET",
    }
    completed = subprocess.run(
        command,
        input=json.dumps(request, ensure_ascii=False),
        capture_output=True,
        text=True,
        timeout=900,
        cwd=Path(__file__).resolve().parents[2],
        env=os.environ.copy(),
        check=False,
    )
    if completed.returncode != 0:
        raise RuntimeError(
            f"speech-to-speech caller adapter failed ({completed.returncode}): "
            f"{completed.stderr[-2000:]}"
        )
    try:
        response = json.loads(completed.stdout)
    except json.JSONDecodeError as error:
        raise ValueError("speech-to-speech adapter stdout must be one JSON object") from error
    if not isinstance(response, dict) or response.get("protocol") != "hsm.company_os.voice_call_result.v1":
        raise ValueError("speech-to-speech adapter returned an unsupported result protocol")
    result = response.get("result")
    if not isinstance(result, dict):
        raise ValueError("speech-to-speech adapter response requires a result object")
    for field in ("score", "finalized", "tool_calls", "latency_s", "trace", "kpi_evidence", "judge_provenance"):
        if field not in result:
            raise ValueError(f"speech-to-speech adapter result is missing {field!r}")
    if isinstance(result["score"], bool) or not isinstance(result["score"], (int, float)) or not 0 <= result["score"] <= 1:
        raise ValueError("speech-to-speech adapter score must be between 0 and 1")
    if not isinstance(result["finalized"], bool) or not isinstance(result["tool_calls"], int) or result["tool_calls"] < 0:
        raise ValueError("speech-to-speech adapter finalized/tool_calls evidence is invalid")
    if not isinstance(result["trace"], list):
        raise ValueError("speech-to-speech adapter trace must be an array of structured events")
    evidence = result["kpi_evidence"]
    if not isinstance(evidence, list) or not any(isinstance(row, dict) and row.get("category") == "deterministic" for row in evidence) or not any(isinstance(row, dict) and row.get("category") == "semantic" for row in evidence):
        raise ValueError("speech-to-speech adapter must provide both deterministic and semantic kpi_evidence")
    if not isinstance(result["judge_provenance"], dict) or not result["judge_provenance"]:
        raise ValueError("speech-to-speech adapter judge_provenance is required")
    result.setdefault("error", False)
    result["execute_backend"] = "speech_to_speech_adapter"
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenario", type=Path, help="hsm.company_os.voice_caller_scenario.v1 JSON fixture")
    parser.add_argument("--out-dir", type=Path, required=True, help="new local artifact directory; must not already exist")
    parser.add_argument("--api-base", default=os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847"))
    parser.add_argument("--console-base", default=os.environ.get("HSM_COMPANY_CONSOLE_URL") or os.environ.get("NEXT_URL") or "http://127.0.0.1:3050")
    parser.add_argument("--runtime-mode", choices=("cascaded", "speech_to_speech"), default="cascaded")
    args = parser.parse_args()

    try:
        scenario_path = args.scenario.resolve(strict=True)
        fixture, fixture_raw, _ = load_fixture(scenario_path)
        deterministic_kpis = {
            key: value for key, value in (fixture.get("kpis") or {}).items()
            if not str(key).startswith("judge_")
        }
        if not fixture.get("judge_rubric") or not fixture.get("expected") or not deterministic_kpis:
            raise ValueError("scenario requires judge_rubric, expected behavior, and deterministic KPI assertions")
        audio_path = audio_path_for(scenario_path, fixture)
        out_dir = args.out_dir.resolve()
        if out_dir.exists() or out_dir.is_symlink():
            raise ValueError("--out-dir already exists; choose a new artifact directory")

        out_dir.mkdir(parents=True, mode=0o700)
        api_base = args.api_base.rstrip("/")
        console_base = args.console_base.rstrip("/")
        if args.runtime_mode == "speech_to_speech":
            result = speech_to_speech_result(fixture, scenario_path, out_dir, api_base, console_base)
            trace_path = out_dir / "speech-to-speech-trace.json"
            result_path = out_dir / "speech-to-speech-result.json"
            trace_path.write_text(json.dumps(result["trace"], indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            trace_path.chmod(0o600)
            result["trace_sha256"] = hashlib.sha256(trace_path.read_bytes()).hexdigest()
            result.update({
                "scenario_schema": fixture["schema_version"],
                "scenario_id": fixture["case_id"],
                "runtime_mode": args.runtime_mode,
                "scenario_sha256": hashlib.sha256(fixture_raw).hexdigest(),
                "trace_path": str(trace_path),
                "runner_version": RUNNER_VERSION,
            })
            result_path.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            result_path.chmod(0o600)
            passed = result.get("score", 0) >= 0.7 and result.get("finalized") and not result.get("error")
            print(json.dumps({"verdict": "pass" if passed else "fail", "result": str(result_path), "trace": str(trace_path), "score": result.get("score"), "finalized": result.get("finalized")}, indent=2))
            return 0 if passed else 1

        dictation = dictation_result(fixture, audio_path, console_base)
        if audio_path is not None and (
            dictation.get("sttProvider") != "parakeet-redux"
            or dictation.get("sttModel") != "moondream/parakeet-redux"
        ):
            raise ValueError("audio scenario must use moondream/parakeet-redux server transcription")
        transcript = dictation["transcript"].strip()
        kpis = dict(fixture.get("kpis") or {})
        if fixture.get("expected") and "judge_expected" not in kpis:
            kpis["judge_expected"] = fixture["expected"]
        if fixture.get("judge_rubric") and "judge_rubric" not in kpis:
            kpis["judge_rubric"] = fixture["judge_rubric"]
        if "judge_rubric" in kpis:
            kpis.setdefault("judge_min_score", 0.7)

        task: dict[str, Any] = {"scorer": "composite", "kpis": kpis}
        trace_path = out_dir / "agentchat.ndjson"
        result_path = out_dir / "agentchat-result.json"
        dictation_path = out_dir / "dictation-result.json"
        dictation_path.write_text(json.dumps(dictation, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        dictation_path.chmod(0o600)

        evaluator = Path(__file__).with_name("evaluate_turn.py")
        script_env = os.environ.copy()
        script_env["HSM_URL"] = api_base
        cmd = [
            sys.executable,
            str(evaluator),
            "--company-id",
            str(fixture["company_id"]),
            "--persona",
            str(fixture["persona"]),
            "--prompt",
            transcript,
            "--out",
            str(trace_path),
            "--api-base",
            api_base,
            "--pack-task",
            json.dumps(task, ensure_ascii=False),
            "--process-weight",
            str(fixture.get("process_weight", 0.35)),
            "--kpi-weight",
            str(fixture.get("kpi_weight", 0.65)),
        ]
        if fixture.get("caller_id") or fixture.get("phone_call_id"):
            note = {
                "actor": "simulated_caller_fixture",
                "text": json.dumps({"caller_id": fixture.get("caller_id"), "phone_call_id": fixture.get("phone_call_id")}, sort_keys=True),
                "at": datetime.now(timezone.utc).isoformat(),
            }
            cmd.extend(["--extra-notes", json.dumps([note], ensure_ascii=False)])

        completed = subprocess.run(cmd, cwd=Path(__file__).resolve().parents[2], env=script_env, capture_output=True, text=True)
        if completed.returncode != 0:
            raise RuntimeError(f"AgentChat eval failed ({completed.returncode}): {completed.stderr[-2000:]}")
        result = json.loads(completed.stdout)
        result.update({
            "scenario_schema": fixture["schema_version"],
            "scenario_id": fixture["case_id"],
            "runtime_mode": "cascaded",
            "scenario_sha256": hashlib.sha256(fixture_raw).hexdigest(),
            **({"input_audio_sha256": hashlib.sha256(audio_path.read_bytes()).hexdigest()} if audio_path else {}),
            "dictation_transcript": transcript,
            "stt_provider": dictation.get("sttProvider"),
            "stt_model": dictation.get("sttModel"),
            "trace_path": str(trace_path),
            "runner_version": RUNNER_VERSION,
        })
        evidence = result.get("kpi_evidence")
        if not isinstance(evidence, list) or not any(isinstance(row, dict) and row.get("category") == "deterministic" for row in evidence) or not any(isinstance(row, dict) and row.get("category") == "semantic" for row in evidence):
            result["error"] = True
            result["message"] = "run did not produce both deterministic KPI evidence and semantic judge evidence"
        if not isinstance(result.get("judge_provenance"), dict) or not result["judge_provenance"]:
            result["error"] = True
            result["message"] = "run did not produce semantic judge provenance"
        result_path.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        result_path.chmod(0o600)
        if trace_path.exists():
            trace_path.chmod(0o600)
            result["trace_sha256"] = hashlib.sha256(trace_path.read_bytes()).hexdigest()
            result_path.write_text(json.dumps(result, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
            result_path.chmod(0o600)
        print(json.dumps({"verdict": "pass" if result.get("score", 0) >= 0.7 and not result.get("error") else "fail", "result": str(result_path), "trace": str(trace_path), "score": result.get("score"), "finalized": result.get("finalized")}, indent=2))
        return 0 if result.get("score", 0) >= 0.7 and not result.get("error") else 1
    except (OSError, UnicodeDecodeError, json.JSONDecodeError, ValueError, RuntimeError, httpx.HTTPError) as error:
        print(f"company_os_voice_caller_simulator: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
