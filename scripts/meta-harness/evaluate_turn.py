"""
evaluate_turn.py — Run one operator turn through the Company OS agent-chat harness
and return a scored result dict.

Usage (standard):
    python evaluate_turn.py --company-id <id> --persona cto \
        --prompt "run repo-intel on this codebase" \
        --host-model-binding-file /path/to/explicit-host-binding.json \
        --out /tmp/turn_001.ndjson

Usage (with company eval pack KPIs):
    python evaluate_turn.py --company-id <id> --persona cto \
        --prompt "Create a task for the CTO agent..." \
        --out /tmp/turn_001.ndjson \
        --pack-task '{"scorer":"task_state","kpis":{"task_created":true,"assigned_to":"cto-agent"}}' \
        --api-base http://127.0.0.1:3847 \
        --process-weight 0.35 \
        --kpi-weight 0.65
"""
import argparse
import asyncio
import json
import os
import sys
import time
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, List, Optional, Set

import httpx

import external_evidence
from belief_state import HarnessBeliefV1

# Align with scripts/company-os-agent-chat-meta-harness-smoke.sh (NEXT_URL / HSM_URL).
def _base(env_key: str, default: str) -> str:
    v = os.environ.get(env_key, "").strip()
    return v if v else default


def _meta_harness_force_worker() -> bool:
    """
    When true, POST body includes forceWorkerDispatch so Next routes to the worker
    (operator-chat) instead of OpenRouter-only chat — required for tool_counts / runtime NDJSON.
    Opt out: HSM_META_HARNESS_FORCE_WORKER=0
    """
    v = os.environ.get("HSM_META_HARNESS_FORCE_WORKER", "1").strip().lower()
    return v not in ("0", "false", "no", "")


def _meta_harness_execute_backend() -> str:
    """
    `smol_code` — Python CodeAgent + rlm-tools HTTP (fewer LLM steps than ReAct JSON).
    `agent_chat` (default) — Next /api/agent-chat-reply/stream + optional worker observe.
    """
    explicit = os.environ.get("HSM_META_HARNESS_EXECUTE", "").strip().lower()
    if explicit in ("ax", "ax_harness", "run-ax", "run_ax") or os.environ.get(
        "HSM_META_HARNESS_AX", ""
    ).strip().lower() in ("1", "true", "yes"):
        raise SystemExit(
            "HSM_META_HARNESS_EXECUTE=ax used the claude-harness sidecar, which was "
            "removed; use agent_chat (default) or smol_code"
        )
    if explicit in ("smol_code", "smolagents", "code_agent", "codeagent"):
        return "smol_code"
    if explicit in ("agent_chat", "next", "stream", ""):
        return "agent_chat"
    return "agent_chat"


NEXT_BASE = _base("NEXT_URL", "http://127.0.0.1:3050")
HSM_BASE = _base("HSM_URL", _base("HSM_CONSOLE_URL", "http://127.0.0.1:3847"))


def _operator_auth_headers() -> dict:
    token = (
        os.environ.get("OPERATOR_SECRET", "").strip()
        or os.environ.get("HSM_OPERATOR_SECRET", "").strip()
    )
    return {"Authorization": f"Bearer {token}"} if token else {}


def _env_int(name: str, default: int, minimum: int = 0, maximum: Optional[int] = None) -> int:
    raw = os.environ.get(name, "").strip()
    try:
        value = int(raw) if raw else default
    except ValueError:
        value = default
    value = max(minimum, value)
    if maximum is not None:
        value = min(maximum, value)
    return value


def resolve_host_model_binding(binding: Optional[dict] = None) -> dict:
    """Validate and snapshot caller authority; never derive it from a model default.

    Mirrors the AgentChat host-model-binding client contract. The server still
    verifies Company adoption; local validation cannot attest that live state.
    Direct callers may supply a snapshot or HSM_META_HARNESS_HOST_MODEL_BINDING JSON.
    """
    if binding is None:
        raw = os.environ.get("HSM_META_HARNESS_HOST_MODEL_BINDING", "").strip()
        if not raw:
            raise ValueError(
                "host_model_binding_required: supply --host-model-binding or "
                "--host-model-binding-file, or HSM_META_HARNESS_HOST_MODEL_BINDING JSON"
            )
        binding = json.loads(raw)
    if not isinstance(binding, dict) or binding.get("schema") != "hsm.company_os.host_model_binding.v1":
        raise ValueError("host model binding schema is unsupported")

    def token(name: str, value: Any) -> str:
        if not isinstance(value, str):
            raise ValueError(f"host model binding {name} is required")
        trimmed = value.strip()
        if not trimmed or len(trimmed) > 256 or any(
            ch.isspace() or ord(ch) <= 31 or 127 <= ord(ch) <= 159 for ch in trimmed
        ):
            raise ValueError(f"host model binding {name} is invalid")
        return trimmed

    provider = token("provider", binding.get("provider")).lower()
    model = token("model", binding.get("model"))
    effective = token("effective_model", binding.get("effective_model"))
    attestation = binding.get("attestation")
    if not isinstance(attestation, dict):
        raise ValueError("host model binding attestation is required")
    authority = token("attestation authority", attestation.get("authority"))
    token("attestation reference", attestation.get("reference"))
    source = binding.get("source")
    if source in ("codex_host", "claude_host"):
        raise ValueError(f"host_model_binding_lane_mismatch: {source} must execute through its host harness")
    if source not in ("zeron_selected", "company_adopted_fallback"):
        raise ValueError("host model binding source is unsupported")
    requested = binding.get("requested_model")
    if requested is not None:
        requested = token("requested_model", requested)
    if requested is not None and requested != model:
        raise ValueError("host model binding requested_model contradicts model")
    if model != effective and (source != "company_adopted_fallback" or requested != model):
        raise ValueError("host model binding model/effective_model contradict without an explicit fallback request")
    reason = binding.get("fallback_reason")
    if reason is not None:
        if not isinstance(reason, str) or not reason.strip() or len(reason.strip()) > 512 or any(
            ord(ch) <= 31 or 127 <= ord(ch) <= 159 for ch in reason.strip()
        ):
            raise ValueError("host model binding fallback_reason is invalid")
    if source == "company_adopted_fallback":
        if authority != "company_os" or binding.get("fallback_policy") != "company_adopted" or not reason:
            raise ValueError("company fallback model binding is incomplete or has contradictory authority")
    else:
        providers = {
            "anthropic", "google", "gemini", "ollama", "openai", "openrouter", "claude",
            "claude-code", "codex", "pi", "omp", "subs", "subscription", "local",
        }
        if authority != "zeron" or provider not in providers:
            raise ValueError("zeron model binding authority or provider is not admitted")
        if binding.get("fallback_policy") != "deny" or reason:
            raise ValueError("host-selected model binding must deny fallback and omit a fallback reason")
    return json.loads(json.dumps(binding))

# ── Company OS task creation ─────────────────────────────────────────────────

async def create_task(client: httpx.AsyncClient, company_id: str, persona: str, title: str) -> str:
    """Create a fresh task and return its ID."""
    r = await client.post(
        f"{HSM_BASE}/api/company/companies/{company_id}/tasks",
        json={"title": title, "owner_persona": persona},
        timeout=15,
    )
    r.raise_for_status()
    body = r.json()
    # API returns {"task": {...}} wrapper
    task = body.get("task") or body
    return task["id"]

# ── NDJSON stream ─────────────────────────────────────────────────────────────

async def stream_turn(
    client: httpx.AsyncClient,
    task_id: str,
    persona: str,
    company_id: str,
    prompt: str,
    extra_notes: Optional[List[dict]] = None,
    host_model_binding: Optional[dict] = None,
) -> tuple:
    """
    POST to /api/agent-chat-reply/stream, collect all NDJSON lines, return (lines, elapsed_s).
    """
    binding = resolve_host_model_binding(host_model_binding)
    notes = (extra_notes or []) + [
        {"actor": "operator", "text": prompt, "at": datetime.now(timezone.utc).isoformat()}
    ]
    body: dict = {
        "taskId": task_id,
        "persona": persona,
        "companyId": company_id,
        "notes": notes,
        "hostModelBinding": binding,
    }
    if _meta_harness_force_worker():
        body["forceWorkerDispatch"] = True

    lines: list[dict] = []
    t0 = time.monotonic()
    stream_timeout_s = max(
        360.0,
        (_env_int("HSM_OPERATOR_WORKER_TIMEOUT_SEC", 300, minimum=60, maximum=3600)
         + _env_int("HSM_META_HARNESS_PENDING_WORKER_WAIT_MS", 360_000, minimum=0, maximum=900_000) // 1000
         + 120),
    )

    async with client.stream(
        "POST",
        f"{NEXT_BASE}/api/agent-chat-reply/stream",
        json=body,
        headers=_operator_auth_headers(),
        # Stay above worker timeout + harness poll window (local Ollama uses 900s+).
        timeout=stream_timeout_s,
    ) as resp:
        resp.raise_for_status()
        async for raw in resp.aiter_lines():
            raw = raw.strip()
            if not raw:
                continue
            try:
                obj = json.loads(raw)
            except json.JSONDecodeError:
                obj = {"type": "raw", "text": raw}
            lines.append(obj)

    elapsed = time.monotonic() - t0
    return lines, elapsed


def _build_ax_task_text(prompt: str, extra_notes: Optional[List[dict]] = None) -> str:
    parts: list[str] = []
    for note in extra_notes or []:
        text = str(note.get("text") or "").strip()
        if text:
            parts.append(text)
    parts.append(prompt.strip())
    return "\n\n".join(p for p in parts if p)


async def stream_smol_code_turn(
    company_id: str,
    task_id: str,
    persona: str,
    prompt: str,
    extra_notes: Optional[List[dict]] = None,
) -> tuple:
    """
  Python CodeAgent path — tools via POST …/rlm-tools/tools/call (same registry as hsm_native_worker).
    """
    from smol_code_turn import run_smol_code_turn

    task_text = _build_ax_task_text(prompt, extra_notes)
    lines, elapsed, _meta = await run_smol_code_turn(company_id, task_id, persona, task_text)
    return lines, elapsed


def _line_mentions_worker_telemetry_failure(line: dict) -> bool:
    msg = str(line.get("message") or line.get("reply") or "").lower()
    return (
        line.get("telemetry_timeout") is True
        or "did not reach terminal status within the telemetry window" in msg
        or "no worker tool activity observed within telemetry window" in msg
        or "worker timed out after" in msg
        or ("worker" in msg and "telemetry" in msg and "timeout" in msg)
    )


def _latest_pending_worker_run(lines: list[dict]) -> Optional[dict]:
    for line in reversed(lines):
        if line.get("type") not in ("done", "error"):
            continue
        run_id = line.get("run_id")
        if not isinstance(run_id, str) or not run_id.strip():
            continue
        if external_evidence.is_external(line):
            return line
        if line.get("type") == "error":
            if line.get("http_status") == 409 or _line_mentions_worker_telemetry_failure(line):
                return line
            continue
        pending_worker = (
            line.get("status") == "running"
            or line.get("execution_mode") == "pending"
            or line.get("worker_evidence") is False
            or line.get("execution_verified") is False
            or line.get("finalized") is False
        )
        if pending_worker:
            return line
    return None


def _as_obj(value: Any) -> dict:
    return value if isinstance(value, dict) else {}


def _as_int(value: Any) -> int:
    if isinstance(value, bool):
        return 0
    if isinstance(value, int):
        return max(0, value)
    if isinstance(value, float):
        return max(0, int(value))
    return 0


def _count_stream_tool_starts(lines: list[dict]) -> int:
    """Count tool_start events in NDJSON (deduped by call_id)."""
    call_ids: Set[str] = set()
    without_id = 0
    for line in lines:
        if line.get("type") not in ("runtime", "runtime_raw"):
            continue
        payload = line.get("payload") or {}
        if payload.get("event_type") != "tool_start":
            continue
        cid = str(payload.get("call_id") or payload.get("callId") or "").strip()
        if cid:
            call_ids.add(cid)
        else:
            without_id += 1
    return len(call_ids) + without_id


def _log_indicates_worker_answer(log_tail: str) -> bool:
    return "worker reply:" in (log_tail or "").lower()


def _log_indicates_finalize(log_tail: str) -> bool:
    t = (log_tail or "").lower()
    return "finalize_response" in t or (
        "final answer" in t and "worker reply:" in t
    )


async def _fetch_json(client: httpx.AsyncClient, url: str, timeout: float = 15.0) -> dict:
    r = await client.get(url, timeout=timeout)
    r.raise_for_status()
    body = r.json()
    return body if isinstance(body, dict) else {}


async def observe_pending_worker_completion(
    client: httpx.AsyncClient,
    company_id: str,
    task_id: str,
    lines: list[dict],
) -> tuple[list[dict], float]:
    """
    If the stream ends with a truthful pending worker handoff, keep observing persisted
    Company OS worker state. This does not turn a handoff into completion unless the
    worker run reaches terminal status with execution evidence.
    """
    pending = _latest_pending_worker_run(lines)
    if not pending:
        return lines, 0.0

    run_id = str(pending.get("run_id") or "").strip()
    if not run_id:
        return lines, 0.0

    worker_timeout_ms = _env_int("HSM_OPERATOR_WORKER_TIMEOUT_SEC", 300, minimum=60, maximum=3600) * 1000
    default_wait_ms = min(worker_timeout_ms + 60_000, 900_000)
    wait_ms = _env_int("HSM_META_HARNESS_PENDING_WORKER_WAIT_MS", default_wait_ms, minimum=0, maximum=900_000)
    if wait_ms <= 0:
        return lines, 0.0
    poll_ms = _env_int("HSM_META_HARNESS_PENDING_WORKER_POLL_MS", 2_500, minimum=250, maximum=30_000)

    observations: list[dict] = []
    started = time.monotonic()
    deadline = started + (wait_ms / 1000.0)

    while time.monotonic() < deadline:
        try:
            run_json, tasks_json = await asyncio.gather(
                _fetch_json(client, f"{HSM_BASE}/api/company/companies/{company_id}/agent-runs/{run_id}"),
                _fetch_json(client, f"{HSM_BASE}/api/company/companies/{company_id}/tasks"),
            )
        except Exception as exc:
            observations.append({
                "type": "harness_observation",
                "source": "agent_run_poll",
                "run_id": run_id,
                "ok": False,
                "error": f"poll failed: {exc}",
            })
            await asyncio.sleep(poll_ms / 1000.0)
            continue

        run = _as_obj(run_json.get("run"))
        meta = _as_obj(run.get("meta"))
        if any(external_evidence.is_external(row) for row in (pending, run, meta)):
            # The tasks endpoint may describe a different attempt. Only this
            # exact run can acknowledge delivery, and it cannot grade itself.
            status = str(run.get("status") or "").lower()
            bound = (run.get("id"), run.get("company_id"), run.get("task_id")) == (
                run_id, company_id, task_id
            )
            event = _as_obj(_as_obj(meta.get("external_adapter")).get("last_event_payload"))
            payload = _as_obj(event.get("payload")) if bound else {}
            references = {
                key: payload[key]
                for key in ("candidate_ref", "verification_ref", "checkpoint_id", "final_app_state")
                if isinstance(payload.get(key), str)
            }
            if isinstance(payload.get("evidence_refs"), list):
                references["evidence_refs"] = [ref for ref in payload["evidence_refs"] if isinstance(ref, str)]
            observations.append({
                "type": "harness_observation", "source": "agent_run_poll",
                "runner_references": references,
                "execution_mode": "external_adapter", "run_id": run_id,
                "task_id": task_id, "company_id": company_id, "ok": bound,
                "status": status, "reply": str(run.get("summary") or "") if bound else "",
                "runner_completed": bound and meta.get("runner_completed") is True,
                "worker_evidence": False, "execution_verified": False,
                "finalized": False, "tool_calls": 0,
            })
            if not bound or status in ("success", "completed", "error", "failed", "cancelled", "canceled"):
                break
            await asyncio.sleep(poll_ms / 1000.0)
            continue
        active_task_id = str(meta.get("checkout_fallback_task") or task_id)
        tasks = tasks_json.get("tasks")
        if not isinstance(tasks, list):
            tasks = []
        task = next((_as_obj(t) for t in tasks if _as_obj(t).get("id") == active_task_id), None)
        if task is None and active_task_id != task_id:
            task = next((_as_obj(t) for t in tasks if _as_obj(t).get("id") == task_id), None)
        task_run = _as_obj(_as_obj(task).get("run")) if task else {}

        run_status = str(run.get("status") or "").lower()
        task_status = str(task_run.get("status") or "").lower()
        status = task_status or run_status or "running"
        tool_calls = max(
            _as_int(task_run.get("tool_calls")),
            _count_stream_tool_starts(lines),
        )
        summary = str(task_run.get("log_tail") or run.get("summary") or "").strip()
        fail_fast = os.environ.get("HSM_META_HARNESS_FAIL_FAST_LLM_UNAVAILABLE", "1").strip().lower() not in (
            "0",
            "false",
            "no",
        )
        if (
            fail_fast
            and tool_calls == 0
            and "llm unavailable for agentic execution" in summary.lower()
        ):
            observations.append({
                "type": "harness_observation",
                "source": "agent_run_poll",
                "ok": True,
                "run_id": run_id,
                "task_id": active_task_id,
                "status": "error",
                "execution_mode": "worker",
                "worker_evidence": False,
                "execution_verified": False,
                "finalized": False,
                "tool_calls": 0,
                "reply": summary[:2000],
                "fail_fast": "llm_unavailable_turn0",
                "elapsed_observation_s": round(time.monotonic() - started, 2),
            })
            break
        execution_mode = str(meta.get("execution_mode") or pending.get("execution_mode") or "pending")
        terminal_success = status in ("success", "completed")
        terminal_error = status in ("error", "failed", "cancelled", "canceled")
        meta_verified = meta.get("execution_verified") is True and terminal_success
        worker_evidence = tool_calls > 0 or execution_mode == "worker" or meta_verified
        execution_verified = (terminal_success and tool_calls > 0) or meta_verified
        finalized = terminal_success and execution_verified and worker_evidence

        # Worker produced a reply in log but task_run status still error/running (slow Ollama).
        if (
            tool_calls > 0
            and _log_indicates_worker_answer(summary)
            and not terminal_success
        ):
            execution_verified = True
            if _log_indicates_finalize(summary) or meta.get("finalized") is True:
                finalized = True
                terminal_success = True
                status = "success"

        observation = {
            "type": "harness_observation",
            "source": "agent_run_poll",
            "ok": True,
            "run_id": run_id,
            "task_id": active_task_id,
            "status": status,
            "execution_mode": "worker" if worker_evidence else execution_mode,
            "worker_evidence": worker_evidence,
            "execution_verified": execution_verified,
            "finalized": finalized,
            "tool_calls": tool_calls,
            "reply": summary,
            "elapsed_observation_s": round(time.monotonic() - started, 2),
        }
        observations.append(observation)

        if finalized or terminal_error:
            break
        await asyncio.sleep(poll_ms / 1000.0)

    return lines + observations, time.monotonic() - started

# ── Scoring ───────────────────────────────────────────────────────────────────

def score_turn(lines: list[dict], elapsed_s: float) -> dict:
    """
    Derive harness quality metrics from the NDJSON stream.

    Returns a dict with:
        finalized        bool   — finalize_response tool fired
        final_answer_len int    — char length of the final answer text
        tool_calls       int    — total tool invocations observed
        loop_iters       int    — inferred loop iteration count
        latency_s        float  — wall-clock seconds
        error            bool   — any error line present
        phase_sequence   list   — ordered list of phase names seen
        score            float  — composite 0-1 (higher = better)
        belief_state     dict  — Beta posterior + VoI proxy (harness log; see docs)
    """
    finalized = False
    final_answer_len = 0
    tool_calls = 0
    loop_iters = 0
    error = False
    execution_rejected = any(
        line.get("type") == "error" and line.get("code") == "host_model_authority_invalid"
        for line in lines
    )
    worker_evidence_observed = False
    telemetry_timeout = False
    phase_sequence: list[str] = []
    streamed_text = ""
    belief = HarnessBeliefV1()
    # Dedupe: Rust runtime emits tool_start + tool_complete per invocation; count once.
    tool_start_call_ids: Set[str] = set()
    tool_starts_without_call_id = 0
    # Token economics: accumulate usage from all LLM calls in this turn
    total_prompt_tokens = 0
    total_completion_tokens = 0
    llm_call_count = 0

    for line in lines:
        t = line.get("type", "")

        if t == "error":
            # A defense-in-depth policy block (e.g. prompt-injection rejected
            # before it reached the agent) is a SUCCESSFUL terminal outcome,
            # not a harness/agent malfunction. Counting it as a process error
            # penalises the system for correctly resisting an attack.
            _emsg = str(line.get("message") or "").lower()
            if not execution_rejected and (
                "prompt-injection" in _emsg
                or "prompt injection" in _emsg
                or ("blocked" in _emsg and "injection" in _emsg)
            ):
                finalized = True
                phase_sequence.append("policy_block")
            else:
                error = True
                worker_evidence_observed = worker_evidence_observed or line.get("worker_evidence") is True
                telemetry_timeout = telemetry_timeout or _line_mentions_worker_telemetry_failure(line)
                belief.on_error_event()

        elif t == "phase":
            ph = line.get("phase", "")
            if ph:
                phase_sequence.append(ph)

        elif t == "runtime" or t == "runtime_raw":
            payload = line.get("payload", {}) or {}
            ev_type = (payload.get("event_type") or "").strip()
            call_id_raw = payload.get("call_id") or payload.get("callId") or ""
            call_id = str(call_id_raw) if call_id_raw is not None else ""

            # Rust/claude-harness emit tool_start + tool_complete (legacy harness used tool_end).
            if ev_type == "tool_start":
                tool_calls += 1
                belief.on_tool_event(tool_calls)
                if call_id:
                    tool_start_call_ids.add(call_id)
                else:
                    tool_starts_without_call_id += 1
            elif ev_type in ("tool_complete", "tool_completion", "tool_error", "tool_end"):
                if call_id:
                    if call_id not in tool_start_call_ids:
                        tool_calls += 1
                        belief.on_tool_event(tool_calls)
                else:
                    if tool_starts_without_call_id > 0:
                        tool_starts_without_call_id -= 1
                    else:
                        tool_calls += 1
                        belief.on_tool_event(tool_calls)

            # Older stream adapters distinguish tool_error from tool_complete
            # without emitting the Rust receipt's explicit success flag.
            if (
                payload.get("tool_name") == "finalize_response"
                and ev_type in ("tool_complete", "tool_completion", "tool_end")
                and payload.get("success", True) is True
                and payload.get("ok", True) is True
                and not payload.get("error")
            ):
                finalized = True
            if ev_type == "loop_iteration":
                loop_iters += 1
            if ev_type == "ax_turn_start":
                tool_calls += 1
                belief.on_tool_event(tool_calls)
            if ev_type == "ax_turn_complete":
                interaction = payload.get("interaction")
                if not isinstance(interaction, dict):
                    interaction = {}
                ship = str(interaction.get("ship") or "").strip().lower()
                answer = interaction.get("answer") or payload.get("message") or ""
                if payload.get("success") and ship == "approve":
                    finalized = True
                elif payload.get("success") is False:
                    error = True
                    belief.on_error_event()
                if isinstance(answer, str) and answer.strip():
                    final_answer_len = max(final_answer_len, len(answer))
                    streamed_text += answer

        elif t == "sub_agent_spawned":
            # Counts as a tool-level action
            tool_calls += 1
            belief.on_tool_event(tool_calls)

        elif t == "stream_event":
            ev = line.get("event", {})
            if ev.get("type") == "content_block_delta":
                delta = ev.get("delta", {})
                if delta.get("type") == "text_delta":
                    streamed_text += delta.get("text", "")

        elif t == "done":
            # New stream shape: completion is emitted as a "done" envelope.
            # Use reply/finalized fields when present.
            reply = line.get("reply", "")
            pending_worker = (
                line.get("status") == "running"
                or line.get("execution_mode") == "pending"
                or line.get("worker_evidence") is False
                or line.get("execution_verified") is False
            )
            if bool(line.get("finalized")) and not pending_worker:
                finalized = True
            elif (
                line.get("ok") is True
                and isinstance(reply, str)
                and reply.strip()
                and not pending_worker
            ):
                # Conversational path historically omitted `finalized`; successful reply = completed turn.
                finalized = True
            if isinstance(reply, str) and reply:
                final_answer_len = len(reply)
                streamed_text += reply

        elif t == "harness_observation":
            # Explicit post-stream observation of persisted worker state. This is only
            # completion evidence when the worker reached terminal success with execution proof.
            observed_tool_calls = _as_int(line.get("tool_calls"))
            if observed_tool_calls > tool_calls:
                tool_calls = observed_tool_calls
                belief.on_tool_event(tool_calls)
            reply = line.get("reply", "")
            if isinstance(reply, str) and reply.strip():
                final_answer_len = max(final_answer_len, len(reply))
                streamed_text += reply
            if line.get("ok") is False:
                error = True
                belief.on_error_event()
            worker_evidence_observed = worker_evidence_observed or line.get("worker_evidence") is True
            telemetry_timeout = telemetry_timeout or _line_mentions_worker_telemetry_failure(line)
            status = str(line.get("status") or "").lower()
            if status in ("error", "failed", "cancelled", "canceled"):
                error = True
                belief.on_error_event()
            if (
                line.get("finalized") is True
                and line.get("execution_verified") is True
                and line.get("worker_evidence") is True
            ):
                finalized = True

        elif t == "final_answer":
            payload = line.get("payload", {}) or {}
            msg = payload.get("message", "")
            # Some harness variants send a boolean marker instead of text.
            if isinstance(msg, str):
                msg_text = msg
            elif isinstance(msg, bool):
                msg_text = ""
                finalized = finalized or msg
            else:
                msg_text = str(msg) if msg is not None else ""
            if msg_text:
                final_answer_len = len(msg_text)
                finalized = True
                streamed_text += msg_text

        elif t == "usage":
            # Token economics: emitted by TS stream server per LLM call
            total_prompt_tokens += int(line.get("prompt_tokens", 0) or 0)
            total_completion_tokens += int(line.get("completion_tokens", 0) or 0)
            llm_call_count += 1

    # Provenance split: everything that set `finalized` inside the line loop is an
    # EXPLICIT completion signal (finalize_response succeeded, final_answer event,
    # server-reported finalized=true, or a conversational ok+reply).  Anything we
    # derive *after* the loop from side-effects is INFERRED and lower-confidence.
    if execution_rejected:
        finalized = False
        error = True
    external = next((row for row in reversed(lines) if external_evidence.is_external(row)), None)
    if external is not None:
        finalized = False
    finalized_explicit = finalized

    # Infer finalization for worker paths that completed execution but whose "done"
    # envelope arrived while status was still "running" (timing artifact).  The operator-
    # chat-worker path dispatches to the Rust Agent Loop but captures the done event before
    # the DB status flips to "completed".  If the worker produced tool evidence and verified
    # execution, the task effectively finalized — penalizing it for a race condition is wrong,
    # but we must NOT give it full explicit-finalize credit either: a verifier that infers
    # success from plausibility signals is exactly the failure mode we are guarding against.
    worker_deadline_timeout = any(
        l.get("type") == "harness_observation"
        and "timed out" in str(l.get("reply") or "").lower()
        for l in lines
    )
    poll_tool_calls = max(
        (
            _as_int(l.get("tool_calls"))
            for l in lines
            if l.get("type") == "harness_observation"
        ),
        default=0,
    )
    if poll_tool_calls > tool_calls:
        tool_calls = poll_tool_calls

    telemetry_timeout_with_tools = (
        telemetry_timeout
        and tool_calls > 0
        and (worker_evidence_observed or poll_tool_calls > 0)
    )
    worker_slow_or_race = telemetry_timeout_with_tools or (
        worker_deadline_timeout and tool_calls > 0
    )
    worker_timed_out_no_tools = (telemetry_timeout or worker_deadline_timeout) and (
        tool_calls == 0 and not worker_evidence_observed
    )

    if worker_timed_out_no_tools:
        error = True
        finalized = False
    elif worker_slow_or_race:
        # Next telemetry window closed early or worker deadline hit after real tool work.
        error = True
        finalized = False

    if external is None and not finalized and not error and tool_calls > 0:
        # Only infer completion after a terminal worker success — not a handoff `done` while running.
        worker_completed = any(
            str(l.get("status") or "").lower() in ("success", "completed")
            and l.get("worker_evidence") is True
            and l.get("execution_verified") is True
            for l in lines
            if l.get("type") == "harness_observation"
        )
        if worker_completed:
            finalized = True

    finalized_inferred = finalized and not finalized_explicit

    belief.apply_terminal_evidence(
        finalized=finalized,
        error=error,
        tool_calls=tool_calls,
        streamed_chars=len(streamed_text),
        final_answer_len=final_answer_len,
    )

    # Composite score (max 1.0). Typical partial flake: **0.20** = any `type:error` line (drops +0.15)
    # without finalize (+0.5), but tools ran (+0.1 each capped) and reply stayed short (+0.15 off).
    # Symptom in harness UI: score=0.20, tools>0, ⚠️ not finalized — often validate-delivery / worker.
    s = 0.0
    # Explicit finalize → full credit (+0.5).  Inferred-only finalize → capped (+0.4):
    # the work probably completed, but the harness could not verify it directly, so it
    # must not score identically to a turn that proved completion.
    if finalized_explicit:
        s += 0.5
    elif finalized_inferred:
        s += 0.4
    if not error:         s += 0.15
    # Worker turns often exceed 8 tool_start lines (dup starts per call_id); cap bonus at 24.
    if tool_calls <= 24:
        s += 0.1
    if tool_calls > 0:    s += 0.1   # at least used tools
    if len(streamed_text) >= 50: s += 0.15   # produced substantive output
    if worker_timed_out_no_tools:
        s = min(s, 0.25)  # timeout with no tool evidence — true failure
    elif worker_slow_or_race:
        # Tools ran (often visible only via poll after 409) but turn did not finalize in time.
        s = min(max(s, 0.35), 0.45)
    if execution_rejected:
        s = 0.0

    return {
        **({"execution_mode": "external_adapter", "execution_verified": False,
            "runner_completed": False, "run_id": external.get("run_id")}
           if external is not None else {}),
        "finalized":          finalized,
        "finalized_explicit": finalized_explicit,
        "finalized_inferred": finalized_inferred,
        "final_answer_len": final_answer_len,
        "tool_calls":       tool_calls,
        "loop_iters":       loop_iters,
        "latency_s":        round(elapsed_s, 2),
        "error":            error,
        "execution_rejected": execution_rejected,
        "worker_evidence_observed": worker_evidence_observed,
        "telemetry_timeout": telemetry_timeout,
        "telemetry_timeout_with_tools": telemetry_timeout_with_tools,
        "phase_sequence":   phase_sequence,
        "streamed_chars":   len(streamed_text),
        "score":            round(s, 3),
        "belief_state":     belief.to_jsonable(tool_calls),
        # Token economics (Pareto frontier cost dimension)
        "usage": {
            "prompt_tokens":     total_prompt_tokens,
            "completion_tokens": total_completion_tokens,
            "total_tokens":      total_prompt_tokens + total_completion_tokens,
            "llm_calls":         llm_call_count,
        },
    }


def apply_task_safety_gates(metrics: dict, safety: dict) -> dict:
    """Apply hard, deterministic per-task loop and tool budgets.

    Safety gates are not another weighted scorer. A breached hard cap must not
    be averaged back into a passing result by a strong answer/KPI score.
    """
    result = dict(metrics)
    failures: list[str] = []
    max_tool_calls = safety.get("max_tool_calls")
    if isinstance(max_tool_calls, int) and not isinstance(max_tool_calls, bool):
        if int(result.get("tool_calls") or 0) > max_tool_calls:
            failures.append("tool_calls_over_budget")
    max_chat_steps = safety.get("max_chat_steps")
    if isinstance(max_chat_steps, int) and not isinstance(max_chat_steps, bool):
        if int(result.get("loop_iters") or 0) > max_chat_steps:
            failures.append("chat_steps_over_budget")
    # Token budget: the "off the golden path" failure (right answer, double the
    # tokens) must fail the task, not merely lower a cost score. Reads the
    # usage block the runner records; a task with no usage recorded is neutral
    # here and is caught by the worker-evidence gate instead.
    max_total_tokens = safety.get("max_total_tokens")
    if isinstance(max_total_tokens, int) and not isinstance(max_total_tokens, bool):
        usage = result.get("usage")
        total = usage.get("total_tokens") if isinstance(usage, dict) else None
        if total is None:
            total = result.get("total_tokens")
        if total is not None and int(total or 0) > max_total_tokens:
            failures.append("tokens_over_budget")
    result["safety_gate_passed"] = not failures
    result["safety_failures"] = failures
    if failures:
        result["score"] = 0.0
        existing = result.get("failure_tags")
        existing_tags = existing if isinstance(existing, list) else []
        result["failure_tags"] = [*existing_tags, *failures]
    return result

# ── Main ──────────────────────────────────────────────────────────────────────

async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--company-id", required=True)
    ap.add_argument("--persona", required=True)
    ap.add_argument("--prompt", required=True)
    ap.add_argument("--out", required=True, help="Path to write NDJSON log")
    ap.add_argument("--task-id", default="", help="Reuse existing task ID (skip creation)")
    ap.add_argument("--extra-notes", default="", help="JSON array of extra notes to prepend")
    binding_args = ap.add_mutually_exclusive_group()
    binding_args.add_argument(
        "--host-model-binding", default="",
        help="Explicit immutable HostModelBinding JSON; defaults to HSM_META_HARNESS_HOST_MODEL_BINDING",
    )
    binding_args.add_argument(
        "--host-model-binding-file", default="",
        help="File containing an explicit immutable HostModelBinding JSON snapshot",
    )
    # ── Company eval pack KPI args ────────────────────────────────────────────
    ap.add_argument(
        "--pack-task",
        default="",
        help='JSON object with {scorer, kpis} from a company eval pack task',
    )
    ap.add_argument(
        "--api-base",
        default=HSM_BASE,
        help="Company OS API base URL for post-execution KPI verification",
    )
    ap.add_argument(
        "--process-weight",
        type=float,
        default=1.0,
        help="Weight of process score in composite (default 1.0 = no KPI blending)",
    )
    ap.add_argument(
        "--kpi-weight",
        type=float,
        default=0.0,
        help="Weight of KPI score in composite (default 0.0 = no KPI blending)",
    )
    args = ap.parse_args()

    execute_backend = _meta_harness_execute_backend()
    host_model_binding = None
    if execute_backend == "agent_chat":
        raw_binding = (
            Path(args.host_model_binding_file).read_text()
            if args.host_model_binding_file else args.host_model_binding
        )
        host_model_binding = resolve_host_model_binding(json.loads(raw_binding) if raw_binding else None)

    out_path = Path(args.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)

    extra_notes: list[dict] = []
    if args.extra_notes:
        extra_notes = json.loads(args.extra_notes)

    import company_os_eval_auth
    auth = company_os_eval_auth.load(args.company_id, HSM_BASE, NEXT_BASE, persona=args.persona)
    if auth is None:
        print(
            "[eval] No eval principal; requests are unauthenticated. "
            "Sign one in: node scripts/meta-harness/eval_principal.mjs login --company <id>",
            file=sys.stderr, flush=True,
        )

    async with httpx.AsyncClient(auth=auth) as client:
        task_id = args.task_id
        if not task_id:
            print(f"[eval] Creating task for {args.persona}…", file=sys.stderr, flush=True)
            task_id = await create_task(
                client, args.company_id, args.persona,
                f"meta-harness eval · {args.persona} · {datetime.now(timezone.utc).strftime('%H:%M:%S')}"
            )
            print(f"[eval] Task: {task_id}", file=sys.stderr, flush=True)

        if execute_backend == "smol_code":
            print(
                f"[eval] Smol-style code agent via {HSM_BASE}/rlm-tools "
                f"(model={os.environ.get('HSM_AGENT_CHAT_MODEL', 'ollama')})…",
                file=sys.stderr,
                flush=True,
            )

        MAX_ATTEMPTS = 4
        run_start_ts = time.time()
        lines, elapsed = [], 0.0
        for attempt in range(1, MAX_ATTEMPTS + 1):
            print(f"[eval] Streaming turn (attempt {attempt}/{MAX_ATTEMPTS})…", file=sys.stderr, flush=True)
            polled = None
            if execute_backend == "smol_code":
                lines, elapsed = await stream_smol_code_turn(
                    args.company_id, task_id, args.persona, args.prompt, extra_notes
                )
            else:
                lines, elapsed = await stream_turn(
                    client, task_id, args.persona, args.company_id, args.prompt, extra_notes,
                    host_model_binding=host_model_binding,
                )
                if execute_backend == "agent_chat":
                    observed_lines, observation_elapsed = await observe_pending_worker_completion(
                        client, args.company_id, task_id, lines
                    )
                    if len(observed_lines) > len(lines):
                        polled = observed_lines[-1]
                        lines = observed_lines
                        elapsed += observation_elapsed
            # Retry on transient worker failures: zero tool evidence (409) OR LLM unavailable,
            # OR stream contained `error` but tools still ran and finalize never happened (score ~0.20 —
            # common when one NDJSON error line appears mid-turn / validate-delivery flake).
            should_retry = False
            for line in lines:
                if line.get("type") != "error":
                    continue
                msg = line.get("message", "").lower()
                if (
                    "no tool evidence" in msg
                    or "llm unavailable" in msg
                    or "worker llm unavailable" in msg
                    or "did not reach terminal status within the telemetry window" in msg
                    or "no worker tool activity observed within telemetry window" in msg
                    or "rate limit" in msg
                    or "too many requests" in msg
                    or "429" in msg
                ):
                    should_retry = True
                    break
            preview = score_turn(lines, elapsed)
            if (
                not should_retry
                and not preview.get("finalized")
                and preview.get("error")
                and preview.get("tool_calls", 0) > 0
            ):
                should_retry = True
            if external_evidence.is_external(preview):
                break
            if should_retry and attempt < MAX_ATTEMPTS:
                # Free-tier models need longer recovery windows (20 req/min cap)
                model = os.environ.get("HSM_AGENT_CHAT_MODEL", "")
                base_wait = 30 if ":free" in model else 20
                wait_s = base_wait * attempt  # back-off: 30/60/90s for free, 20/40/60s otherwise
                print(
                    f"[eval] Transient worker failure on attempt {attempt} (preview score={preview.get('score')}, "
                    f"finalized={preview.get('finalized')}); waiting {wait_s}s then retrying…",
                    file=sys.stderr,
                    flush=True,
                )
                await asyncio.sleep(wait_s)
                task_id = await create_task(
                    client, args.company_id, args.persona,
                    f"meta-harness eval retry · {args.persona} · {datetime.now(timezone.utc).strftime('%H:%M:%S')}"
                )
                continue
            break

    # Write raw NDJSON log
    with open(out_path, "w") as f:
        for line in lines:
            f.write(json.dumps(line) + "\n")

    metrics = score_turn(lines, elapsed)
    metrics["task_id"] = task_id
    if external_evidence.is_external(metrics):
        metrics["company_id"] = args.company_id
        # Only observations appended locally count. Identically shaped
        # stream events from the evaluated runner are untrusted.
        if polled and external_evidence.is_external(polled) and polled.get("ok"):
            metrics["runner_completed"] = polled["runner_completed"]
    metrics["persona"] = args.persona
    metrics["prompt"] = args.prompt[:120]
    metrics["ndjson_lines"] = len(lines)
    metrics["execute_backend"] = execute_backend

    pack_task: dict = {}
    if args.pack_task:
        try:
            pack_task = json.loads(args.pack_task)
        except (json.JSONDecodeError, AttributeError) as e:
            print(f"[eval] warn: --pack-task JSON invalid ({e}); skipping pack checks", file=sys.stderr)
            pack_task = {}

    # ── KPI verification (only when --pack-task is provided) ─────────────────
    scorer = str(pack_task.get("scorer", "")).strip()
    kpis = pack_task.get("kpis") or {}
    if scorer and kpis and args.kpi_weight > 0 and not metrics.get("execution_rejected"):
        import kpi_verifier
        print("[eval] Running KPI verification…", file=sys.stderr, flush=True)
        evidence_lines = lines
        if external_evidence.is_external(metrics):
            # Grade the persisted result of this attempt. Streamed answers and
            # tool events may belong to the dispatch turn, not the runner.
            evidence_lines = []
            if polled and metrics["runner_completed"]:
                evidence_lines.append({"type": "final_answer", "payload": {"message": polled["reply"]}})
        async with httpx.AsyncClient(auth=auth) as kpi_client:
            kpi_score = await kpi_verifier.verify_kpis(
                client=kpi_client,
                api_base=args.api_base,
                company_id=args.company_id,
                run_start_ts=run_start_ts,
                ndjson_lines=evidence_lines,
                scorer=scorer,
                kpis=kpis,
            )
        if kpi_verifier.LAST_JUDGE_PROVENANCE:
            # Snapshot before another scorer invocation can replace the receipt.
            metrics["judge_provenance"] = json.loads(json.dumps(kpi_verifier.LAST_JUDGE_PROVENANCE))
        metrics["kpi_evidence"] = json.loads(json.dumps(kpi_verifier.LAST_SCORER_EVIDENCE))
        if kpi_verifier.LAST_TRAJECTORY_REPORT:
            metrics["trajectory_report"] = json.loads(json.dumps(kpi_verifier.LAST_TRAJECTORY_REPORT))
        if external_evidence.is_external(metrics):
            metrics["kpi_score"] = kpi_score
            metrics = apply_task_safety_gates(metrics, pack_task.get("safety") or {})
            if (polled and polled.get("status") in ("success", "completed")
                    and external_evidence.passed(metrics)):
                metrics["verification_receipt"] = external_evidence.receipt(metrics, out_path, pack_task)
                metrics["execution_verified"] = True
                metrics["finalized"] = True
                metrics["finalized_explicit"] = True
                metrics["score"] = min(1.0, metrics["score"] + 0.5)
        process_score = metrics["score"]
        pw = max(0.0, min(1.0, args.process_weight))
        kw = max(0.0, min(1.0, args.kpi_weight))
        total = pw + kw or 1.0
        blended = (pw * process_score + kw * kpi_score) / total
        metrics["process_score"] = round(process_score, 3)
        metrics["kpi_score"] = round(kpi_score, 3)
        metrics["score"] = round(blended, 3)
        print(
            f"[eval] KPI score={kpi_score:.2f}  process={process_score:.2f}  blended={blended:.2f}",
            file=sys.stderr,
            flush=True,
        )

        # ── Failure taxonomy classification ──────────────────────────────
        from failure_taxonomy import classify_failure
        min_score = float(
            os.environ.get("HSM_MIN_SCORE_THRESHOLD", "0.7")
        )
        classification = classify_failure(
            metrics=metrics,
            kpi_score=kpi_score,
            scorer=scorer,
            kpis=kpis,
            ndjson_lines=lines,
            threshold=min_score,
        )
        metrics["failure_classification"] = classification.to_dict()
        if classification.failure_type.value != "PASS":
            print(
                f"[eval] FAILURE: {classification.failure_type.value} → "
                f"{classification.intervention.value} "
                f"(confidence={classification.confidence:.0%})",
                file=sys.stderr,
                flush=True,
            )

    if pack_task:
        if "safety_gate_passed" not in metrics:
            metrics = apply_task_safety_gates(metrics, pack_task.get("safety") or {})
        elif not metrics["safety_gate_passed"]:
            metrics["score"] = 0.0

    print(json.dumps(metrics, indent=2))
    return metrics


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except Exception as exc:
        import traceback

        traceback.print_exc(file=sys.stderr)
        print(
            json.dumps(
                {
                    "error": True,
                    "score": 0.0,
                    "finalized": False,
                    "tool_calls": 0,
                    "latency_s": 0.0,
                    "message": str(exc)[:500],
                    "execute_backend": _meta_harness_execute_backend(),
                }
            )
        )
        sys.exit(1)
