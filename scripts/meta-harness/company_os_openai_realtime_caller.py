#!/usr/bin/env python3
"""OpenAI Realtime speech-to-speech caller for the Company OS voice harness.

Protocol: one ``hsm.company_os.voice_call_request.v1`` JSON object on stdin;
one ``hsm.company_os.voice_call_result.v1`` JSON object on stdout. Transcript
fixtures are synthesized to 24 kHz PCM, then sent as audio through a Realtime
WebSocket. The Realtime voice agent is a caller-facing delegate: all business
work is dispatched through the deployed Company OS AgentChat recipient.
"""

from __future__ import annotations

import asyncio
import base64
import hashlib
import json
import os
import sys
import time
import wave
from datetime import datetime, timezone
from pathlib import Path
from typing import Any
from urllib.parse import quote

import httpx
import websockets

PROTOCOL_IN = "hsm.company_os.voice_call_request.v1"
PROTOCOL_OUT = "hsm.company_os.voice_call_result.v1"
RUNNER_VERSION = "company-os-openai-realtime-caller.v1"
AUDIO_RATE = 24_000
MAX_AUDIO_BYTES = 25 * 1024 * 1024
CHUNK_BYTES = 32 * 1024


def secret() -> str:
    value = (os.environ.get("OPENAI_API_KEY") or "").strip()
    if not value:
        raise RuntimeError("OPENAI_API_KEY is required for the OpenAI Realtime caller")
    return value


async def make_audio_input(
    request: dict[str, Any], client: httpx.AsyncClient
) -> tuple[bytes, str, dict[str, Any]]:
    fixture = request["scenario"]
    if isinstance(fixture.get("transcript"), str):
        model = os.environ.get("HSM_OPENAI_TTS_MODEL", "gpt-4o-mini-tts").strip()
        voice = os.environ.get("HSM_OPENAI_TTS_VOICE", "coral").strip()
        response = await client.post(
            "https://api.openai.com/v1/audio/speech",
            headers={"Authorization": f"Bearer {secret()}"},
            json={
                "model": model,
                "voice": voice,
                "input": fixture["transcript"],
                "instructions": "Speak naturally as a caller in a short business phone conversation.",
                "response_format": "pcm",
            },
            timeout=180,
        )
        response.raise_for_status()
        audio = response.content
        if not audio or len(audio) > MAX_AUDIO_BYTES:
            raise ValueError("OpenAI TTS returned empty or over-limit caller audio")
        return audio, fixture["transcript"], {
            "provider": "openai",
            "model": model,
            "voice": voice,
            "format": "pcm_s16le",
            "sample_rate_hz": AUDIO_RATE,
            "sha256": hashlib.sha256(audio).hexdigest(),
        }

    scenario_path = Path(str(request["scenario_path"])).resolve(strict=True)
    raw_relative = fixture.get("audio_fixture")
    if not isinstance(raw_relative, str):
        raise ValueError("scenario requires transcript or audio_fixture")
    relative = Path(raw_relative)
    if relative.is_absolute() or ".." in relative.parts:
        raise ValueError("audio_fixture must remain below the scenario directory")
    source = (scenario_path.parent / relative).resolve(strict=True)
    try:
        source.relative_to(scenario_path.parent)
    except ValueError as error:
        raise ValueError("audio_fixture resolves outside its scenario directory") from error
    if source.is_symlink() or not source.is_file() or source.stat().st_size > MAX_AUDIO_BYTES:
        raise ValueError("audio_fixture must be a regular, bounded file")
    raw = source.read_bytes()
    if source.suffix.lower() == ".pcm":
        if len(raw) % 2:
            raise ValueError("raw PCM fixture must contain whole signed 16-bit samples")
        return raw, "", {
            "provider": "fixture",
            "format": "pcm_s16le",
            "sample_rate_hz": AUDIO_RATE,
            "sha256": hashlib.sha256(raw).hexdigest(),
        }
    if source.suffix.lower() == ".wav":
        import io

        try:
            with wave.open(io.BytesIO(raw), "rb") as audio_file:
                if audio_file.getnchannels() != 1 or audio_file.getsampwidth() != 2 or audio_file.getframerate() != AUDIO_RATE:
                    raise ValueError("WAV fixtures must be mono, signed 16-bit PCM at 24 kHz")
                pcm = audio_file.readframes(audio_file.getnframes())
        except wave.Error as error:
            raise ValueError(f"invalid PCM WAV fixture: {error}") from error
        if not pcm:
            raise ValueError("WAV fixture contains no audio frames")
        return pcm, "", {
            "provider": "fixture",
            "format": "pcm_s16le",
            "sample_rate_hz": AUDIO_RATE,
            "sha256": hashlib.sha256(raw).hexdigest(),
        }
    raise ValueError("audio_fixture must be raw 24 kHz mono 16-bit .pcm or .wav")


def _event_summary(event: dict[str, Any]) -> dict[str, Any]:
    fields = (
        "event_id", "response_id", "item_id", "call_id", "name", "status",
        "status_details", "code", "param", "usage", "role", "type",
    )
    out = {key: event[key] for key in fields if key in event}
    out["type"] = event.get("type", "unknown")
    return out


def company_reply(lines: list[dict[str, Any]]) -> str:
    import kpi_verifier

    extracted = kpi_verifier._extract_final_answer(lines).strip()
    if extracted:
        return extracted
    for line in reversed(lines):
        if line.get("type") != "done":
            continue
        reply = line.get("reply")
        if isinstance(reply, str) and reply.strip() and not reply.lstrip().lower().startswith("worker reply:"):
            return reply.strip()
    return ""


async def _wait_for(
    socket: Any, acceptable: set[str], trace: list[dict[str, Any]], timeout: float = 45.0
) -> dict[str, Any]:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        raw = await asyncio.wait_for(socket.recv(), timeout=max(0.1, deadline - time.monotonic()))
        event = json.loads(raw)
        trace.append(_event_summary(event))
        if event.get("type") == "error":
            detail = event.get("error") if isinstance(event.get("error"), dict) else event
            raise RuntimeError(f"Realtime API error: {detail.get('message', 'unknown error')}")
        if event.get("type") in acceptable:
            return event
    raise TimeoutError(f"timed out waiting for Realtime events {sorted(acceptable)}")


async def _agent_turn(
    *, request: dict[str, Any], prompt: str, kpis: dict[str, Any],
    client: httpx.AsyncClient, tool_events: list[dict[str, Any]],
) -> dict[str, Any]:
    if not prompt.strip():
        raise ValueError("Realtime caller tool requires non-empty caller request text")
    script_dir = Path(__file__).resolve().parent
    sys.path.insert(0, str(script_dir))
    import evaluate_turn
    import kpi_verifier

    host_model_binding = evaluate_turn.resolve_host_model_binding(request.get("host_model_binding"))

    api_base = str(request["api_base"]).rstrip("/")
    console_base = str(request.get("console_base") or "http://127.0.0.1:3050").rstrip("/")
    evaluate_turn.HSM_BASE = api_base
    evaluate_turn.NEXT_BASE = console_base
    company_id = str(request["scenario"]["company_id"])
    persona = str(request["scenario"]["persona"])
    started = time.time()
    task_id = await evaluate_turn.create_task(
        client, company_id, persona,
        f"Realtime caller eval · {persona} · {datetime.now(timezone.utc).strftime('%H:%M:%S')}",
    )
    caller_meta = {
        "actor": "openai_realtime_simulated_caller",
        "text": json.dumps({
            "caller_id": request["scenario"].get("caller_id"),
            "phone_call_id": request["scenario"].get("phone_call_id"),
        }, sort_keys=True),
        "at": datetime.now(timezone.utc).isoformat(),
    }
    lines, elapsed = await evaluate_turn.stream_turn(
        client, task_id, persona, company_id, prompt, [caller_meta],
        host_model_binding=host_model_binding,
    )
    observed, extra_elapsed = await evaluate_turn.observe_pending_worker_completion(
        client, company_id, task_id, lines
    )
    if len(observed) > len(lines):
        lines = observed
        elapsed += extra_elapsed
    metrics = evaluate_turn.score_turn(lines, elapsed)
    metrics["task_id"] = task_id
    metrics["persona"] = persona
    metrics["ndjson_lines"] = len(lines)
    metrics["execute_backend"] = "agent_chat"
    metrics["company_os_trace"] = lines

    scorer_kpis = dict(kpis)
    fixture = request["scenario"]
    scorer_kpis.setdefault("judge_expected", fixture.get("expected", ""))
    scorer_kpis.setdefault("judge_rubric", fixture.get("judge_rubric", ""))
    scorer_kpis.setdefault("judge_min_score", 0.7)
    if metrics.get("execution_rejected"):
        kpi_score = 0.0
    else:
        kpi_score = await kpi_verifier.verify_kpis(
            client=client,
            api_base=api_base,
            company_id=company_id,
            run_start_ts=started,
            ndjson_lines=lines,
            scorer="composite",
            kpis=scorer_kpis,
        )
    metrics["kpi_score"] = round(kpi_score, 3)
    metrics["kpi_evidence"] = (
        [] if metrics.get("execution_rejected")
        else json.loads(json.dumps(kpi_verifier.LAST_SCORER_EVIDENCE))
    )
    metrics["judge_provenance"] = (
        {} if metrics.get("execution_rejected")
        else json.loads(json.dumps(kpi_verifier.LAST_JUDGE_PROVENANCE))
    )
    metrics["reply"] = company_reply(lines)
    process_weight = float(fixture.get("process_weight", 0.35))
    kpi_weight = float(fixture.get("kpi_weight", 0.65))
    total_weight = process_weight + kpi_weight or 1.0
    metrics["process_score"] = round(float(metrics.get("score", 0.0)), 3)
    metrics["score"] = round(
        (process_weight * metrics["process_score"] + kpi_weight * kpi_score) / total_weight, 3
    )
    metrics["task_id"] = task_id
    tool_events.append({
        "kind": "company_os_agent_turn",
        "task_id": task_id,
        "tool_calls": metrics.get("tool_calls", 0),
        "finalized": metrics.get("finalized", False),
        "score": metrics.get("score", 0.0),
    })
    return metrics


async def grade_spoken_delivery(
    *, reply: str, spoken: str, pcm: bytes, client: httpx.AsyncClient,
    api_base: str, company_id: str,
) -> tuple[float, list[dict[str, Any]], dict[str, Any]]:
    """Judge the caller-facing audio separately from the Company OS task outcome."""
    import kpi_verifier

    audio_present = len(pcm) >= AUDIO_RATE // 4 * 2 and len(pcm) % 2 == 0
    transcript_present = bool(spoken.strip())
    evidence = [
        {"name": "spoken_audio_present", "category": "deterministic", "score": float(audio_present)},
        {"name": "spoken_transcript_present", "category": "deterministic", "score": float(transcript_present)},
    ]
    if not audio_present or not transcript_present or not reply.strip():
        evidence.append({"name": "spoken_reply_faithfulness", "category": "semantic", "score": 0.0})
        return 0.0, evidence, {"tags": ["missing_audio_transcript_or_company_reply"]}
    score = await kpi_verifier.score_judge(
        [{"type": "final_answer", "payload": {"message": spoken}}],
        {
            "judge_expected": reply,
            "judge_rubric": (
                "Grade whether the spoken response faithfully conveys the Company OS result. "
                "It must state any pending approval, avoid invented actions or completions, "
                "and retain the answer's material outcome. Paraphrasing is allowed."
            ),
            "judge_min_score": 0.7,
        },
        client, api_base, company_id,
    )
    evidence.append({"name": "spoken_reply_faithfulness", "category": "semantic", "score": float(score)})
    return float(score), evidence, json.loads(json.dumps(kpi_verifier.LAST_JUDGE_PROVENANCE))


async def execute(request: dict[str, Any]) -> dict[str, Any]:
    if request.get("protocol") != PROTOCOL_IN or request.get("runtime_mode") != "speech_to_speech":
        raise ValueError(f"request protocol must be {PROTOCOL_IN} with runtime_mode=speech_to_speech")
    fixture = request.get("scenario")
    if not isinstance(fixture, dict):
        raise ValueError("scenario must be a JSON object")
    timeout = httpx.Timeout(120.0, connect=30.0)
    limits = httpx.Limits(max_connections=4, max_keepalive_connections=2)
    async with httpx.AsyncClient(timeout=timeout, limits=limits) as client:
        audio, fixture_transcript, audio_meta = await make_audio_input(request, client)
        model = (os.environ.get("HSM_OPENAI_REALTIME_MODEL") or "gpt-realtime-2.1").strip()
        instructions = (
            "You are the live voice interface for a Company OS agent. Always delegate the caller's "
            "business request through the company_agent_turn function before answering. Do not claim "
            "work was done unless the function result confirms it. Speak briefly and clearly, then "
            "relay the deployed agent's result without changing its meaning. If a human approval is "
            "required, clearly say the request is waiting for approval; never approve it yourself."
        )
        url = f"wss://api.openai.com/v1/realtime?model={quote(model, safe='-_.')}"
        trace: list[dict[str, Any]] = []
        output_audio: list[bytes] = []
        output_transcript: list[str] = []
        input_transcript = fixture_transcript
        tool_events: list[dict[str, Any]] = []
        company_results: list[dict[str, Any]] = []
        provider_usage: list[dict[str, Any]] = []
        pending_tts_usage: dict[str, Any] = {"provider": "openai", "model": os.environ.get("HSM_OPENAI_TTS_MODEL", "gpt-4o-mini-tts"), "usage": "not-returned-by-speech-endpoint"}
        tool_definition = {
            "type": "function",
            "name": "company_agent_turn",
            "description": "Send the caller's business request to the selected deployed Company OS persona and return its verified result.",
            "parameters": {
                "type": "object",
                "additionalProperties": False,
                "properties": {"request": {"type": "string", "minLength": 1, "maxLength": 50000}},
                "required": ["request"],
            },
        }
        async with websockets.connect(
            url,
            additional_headers={"Authorization": f"Bearer {secret()}"},
            open_timeout=30,
            close_timeout=10,
            ping_interval=20,
            max_size=20 * 1024 * 1024,
        ) as socket:
            await _wait_for(socket, {"session.created"}, trace, timeout=30)
            await socket.send(json.dumps({
                "type": "session.update",
                "session": {
                    "type": "realtime",
                    "model": model,
                    "instructions": instructions,
                    "output_modalities": ["audio"],
                    "audio": {
                        "input": {
                            "format": {"type": "audio/pcm", "rate": AUDIO_RATE},
                            "transcription": {"model": "gpt-4o-mini-transcribe"},
                            "turn_detection": None,
                        },
                        "output": {"format": {"type": "audio/pcm", "rate": AUDIO_RATE}, "voice": "marin"},
                    },
                    "tools": [tool_definition],
                    "tool_choice": "auto",
                },
            }))
            await _wait_for(socket, {"session.updated"}, trace, timeout=30)
            for offset in range(0, len(audio), CHUNK_BYTES):
                block = base64.b64encode(audio[offset:offset + CHUNK_BYTES]).decode("ascii")
                await socket.send(json.dumps({"type": "input_audio_buffer.append", "audio": block}))
            await socket.send(json.dumps({"type": "input_audio_buffer.commit"}))
            await socket.send(json.dumps({"type": "response.create"}))

            final_response = False
            handled_call_ids: set[str] = set()
            turn_deadline = time.monotonic() + 900
            while time.monotonic() < turn_deadline and not final_response:
                try:
                    raw = await asyncio.wait_for(socket.recv(), timeout=90)
                except asyncio.TimeoutError as error:
                    raise TimeoutError("Realtime response exceeded the 90 second idle limit") from error
                event = json.loads(raw)
                trace.append(_event_summary(event))
                kind = event.get("type")
                if kind == "error":
                    detail = event.get("error") if isinstance(event.get("error"), dict) else event
                    raise RuntimeError(f"Realtime API error: {detail.get('message', 'unknown error')}")
                if kind == "conversation.item.input_audio_transcription.completed":
                    input_transcript = str(event.get("transcript", ""))[:50000]
                    trace[-1]["transcript"] = input_transcript
                elif kind == "response.output_audio.delta":
                    output_audio.append(base64.b64decode(event.get("delta", ""), validate=True))
                elif kind == "response.output_audio_transcript.delta":
                    output_transcript.append(str(event.get("delta", "")))
                elif kind == "response.done":
                    response = event.get("response") if isinstance(event.get("response"), dict) else {}
                    if response.get("status") not in (None, "completed"):
                        raise RuntimeError(f"Realtime response ended with status {response.get('status')!r}")
                    usage = response.get("usage")
                    if isinstance(usage, dict):
                        provider_usage.append({"provider": "openai", "model": model, "usage": usage})
                    output = response.get("output") if isinstance(response.get("output"), list) else []
                    call = next((row for row in output if isinstance(row, dict) and row.get("type") == "function_call"), None)
                    if call:
                        call_id = str(call.get("call_id", ""))
                        if not call_id or call_id in handled_call_ids:
                            raise ValueError("Realtime returned a missing or duplicate function call id")
                        handled_call_ids.add(call_id)
                        if call.get("name") != "company_agent_turn":
                            raise ValueError(f"Realtime requested unsupported function {call.get('name')!r}")
                        if len(handled_call_ids) > 3:
                            raise ValueError("Realtime caller exceeded the three-turn tool-call limit")
                        arguments = json.loads(str(call.get("arguments", "{}")))
                        if not isinstance(arguments, dict) or not isinstance(arguments.get("request"), str):
                            raise ValueError("company_agent_turn arguments must contain request text")
                        agent_result = await _agent_turn(
                            request=request,
                            prompt=arguments["request"],
                            kpis=dict(fixture.get("kpis") or {}),
                            client=client,
                            tool_events=tool_events,
                        )
                        company_results.append(agent_result)
                        # Only the answer after the Company OS tool result is caller-facing evidence.
                        output_audio.clear()
                        output_transcript.clear()
                        safe_result = {
                            "task_id": agent_result.get("task_id"),
                            "reply": agent_result.get("reply", ""),
                            "finalized": agent_result.get("finalized", False),
                            "score": agent_result.get("score", 0.0),
                            "tool_calls": agent_result.get("tool_calls", 0),
                            "pending_human_approval": not bool(agent_result.get("finalized")),
                        }
                        await socket.send(json.dumps({
                            "type": "conversation.item.create",
                            "item": {
                                "type": "function_call_output",
                                "call_id": call_id,
                                "output": json.dumps(safe_result, ensure_ascii=False),
                            },
                        }))
                        await socket.send(json.dumps({"type": "response.create"}))
                    else:
                        final_response = True
            if not final_response:
                raise TimeoutError("Realtime voice response did not complete")

        if not company_results:
            raise RuntimeError("Realtime caller did not delegate work to Company OS")
        final_agent = company_results[-1]
        response_pcm = b"".join(output_audio)
        spoken = "".join(output_transcript).strip()
        delivery_score, delivery_evidence, delivery_provenance = await grade_spoken_delivery(
            reply=str(final_agent.get("reply") or ""), spoken=spoken, pcm=response_pcm,
            client=client, api_base=str(request["api_base"]).rstrip("/"),
            company_id=str(fixture["company_id"]),
        )
        out_dir = Path(str(request["artifacts_dir"])).resolve(strict=True)
        (out_dir / "caller-input.pcm").write_bytes(audio)
        (out_dir / "caller-input.pcm").chmod(0o600)
        (out_dir / "agent-output.pcm").write_bytes(response_pcm)
        (out_dir / "agent-output.pcm").chmod(0o600)
        result = {
            "score": min(float(final_agent.get("score", 0.0)), delivery_score),
            "process_score": float(final_agent.get("process_score", 0.0)),
            "kpi_score": float(final_agent.get("kpi_score", 0.0)),
            "finalized": bool(final_agent.get("finalized")) and delivery_score >= 0.7,
            "tool_calls": int(final_agent.get("tool_calls", 0)),
            "realtime_function_calls": len(handled_call_ids),
            "latency_s": round(float(final_agent.get("latency_s", 0.0)), 4),
            "trace": trace + tool_events,
            "kpi_evidence": [*final_agent.get("kpi_evidence", []), *delivery_evidence],
            "judge_provenance": {**final_agent.get("judge_provenance", {}), "spoken_delivery": delivery_provenance},
            "company_os_task_id": final_agent.get("task_id"),
            "company_os_reply": final_agent.get("reply", ""),
            "caller_transcript": input_transcript,
            "spoken_transcript": spoken,
            "input_audio": audio_meta,
            "input_audio_sha256": audio_meta["sha256"],
            "output_audio_path": str(out_dir / "agent-output.pcm"),
            "output_audio_sha256": hashlib.sha256(response_pcm).hexdigest(),
            "provider_attempts": [pending_tts_usage, *provider_usage],
            "usage": provider_usage,
            "runner_version": RUNNER_VERSION,
            "error": bool(final_agent.get("error")) or delivery_score < 0.7,
        }
        return {"protocol": PROTOCOL_OUT, "result": result}


async def main_async() -> int:
    raw = sys.stdin.read()
    if len(raw.encode("utf-8")) > 1_000_000:
        raise ValueError("caller request exceeds the 1 MB JSON limit")
    request = json.loads(raw)
    response = await execute(request)
    print(json.dumps(response, ensure_ascii=False))
    return 0


def main() -> int:
    try:
        return asyncio.run(main_async())
    except (OSError, httpx.HTTPError, json.JSONDecodeError, ValueError, RuntimeError, TimeoutError, websockets.WebSocketException) as error:
        message = str(error).replace(secret() if os.environ.get("OPENAI_API_KEY") else "\0", "[REDACTED]")
        print(f"company_os_openai_realtime_caller: {message}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
