#!/usr/bin/env python3
"""
Smolagents-inspired CodeAgent turn for meta-harness (Ollama / local 4B friendly).

The model writes Python that calls Company OS tools via rlm-tools HTTP bridge
(same registry as hsm_native_worker, without ReAct JSON per step).

Env:
  HSM_META_HARNESS_EXECUTE=smol_code   (via evaluate_turn.py)
  HSM_CODE_AGENT_MAX_STEPS=6
  HSM_CODE_AGENT_USE_SMOLAGENTS=1        optional; pip install smolagents litellm

Emits agent-chat-shaped NDJSON for score_turn.py.
"""
from __future__ import annotations

import argparse
import asyncio
import json
import os
import re
import sys
import time
from pathlib import Path
from typing import Any, Callable, Optional

import httpx

from company_os_code_tools import CompanyOsCodeTools, HSM_BASE, build_tools_namespace

_LIB = Path(__file__).resolve().parents[1] / "lib"
if str(_LIB) not in sys.path:
    sys.path.insert(0, str(_LIB))
from hsm_intel_context import build_intel_prefix  # noqa: E402

OLLAMA_URL = os.environ.get("OLLAMA_URL", "http://127.0.0.1:11434").rstrip("/")
def _chat_model() -> str:
    for key in ("HSM_AGENT_CHAT_MODEL", "OLLAMA_MODEL", "HSM_QWEN3_OLLAMA_CHAT"):
        val = os.environ.get(key, "").strip()
        if val and val != "qwen3.5:4b":
            return val
    return "qwen3.5:4b"


def _ollama_chat(system: str, user: str) -> str:
    import urllib.error
    import urllib.request

    body = json.dumps(
        {
            "model": _chat_model(),
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "stream": False,
            "options": {"temperature": 0.2, "num_predict": int(os.environ.get("HSM_OLLAMA_MAX_TOKENS", "2048"))},
        }
    ).encode()
    req = urllib.request.Request(
        f"{OLLAMA_URL}/api/chat",
        data=body,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    timeout = int(os.environ.get("OLLAMA_LATENCY_BUDGET_MS", "300000")) // 1000
    retries = int(os.environ.get("HSM_OLLAMA_CHAT_RETRIES", "3"))
    last_err: Optional[BaseException] = None
    for attempt in range(max(1, retries)):
        try:
            with urllib.request.urlopen(req, timeout=max(timeout, 60)) as resp:
                data = json.loads(resp.read().decode())
            msg = data.get("message") or {}
            content = (msg.get("content") or "").strip()
            if content:
                return content
            last_err = RuntimeError("Ollama returned empty content")
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError, RuntimeError) as exc:
            last_err = exc
            if attempt + 1 < retries:
                time.sleep(min(8, 2 * (attempt + 1)))
    raise RuntimeError(f"Ollama chat failed after {retries} attempt(s): {last_err}")


def _extract_python_blocks(text: str) -> list[str]:
    blocks = re.findall(r"```(?:python|py)?\s*([\s\S]*?)```", text, flags=re.IGNORECASE)
    if blocks:
        return [b.strip() for b in blocks if b.strip()]
    if "def " in text or "company_" in text or "finalize_response" in text:
        return [text.strip()]
    return []


def _run_python_sandbox(code: str, namespace: dict[str, Any]) -> str:
    import io
    import contextlib

    out = io.StringIO()
    ns = {"__builtins__": __builtins__, **namespace}
    try:
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            exec(code, ns, ns)  # noqa: S102 — harness-only local eval sandbox
        printed = out.getvalue()
        return printed.strip() or "ok"
    except Exception as exc:
        return f"EXEC_ERROR: {exc}"


def _try_smolagents_run(
    task_prompt: str,
    namespace: dict[str, Any],
    tool_names: list[str],
) -> Optional[str]:
    if os.environ.get("HSM_CODE_AGENT_USE_SMOLAGENTS", "0").strip().lower() in ("0", "false", "no"):
        return None
    try:
        from smolagents import CodeAgent, LiteLLMModel  # type: ignore
    except ImportError:
        return None

    model_id = f"ollama_chat/{_chat_model()}"
    model = LiteLLMModel(
        model_id=model_id,
        api_base=OLLAMA_URL,
        num_ctx=int(os.environ.get("HSM_CODE_AGENT_NUM_CTX", "8192")),
    )
    tools = [namespace[k] for k in ("company_memory_search", "finalize_response", "company_tool") if k in namespace]
    agent = CodeAgent(
        tools=tools,
        model=model,
        max_steps=int(os.environ.get("HSM_CODE_AGENT_MAX_STEPS", "6")),
        additional_authorized_imports=["json"],
    )
    return str(agent.run(task_prompt))


def _smol_system_prompt(persona: str, allowed: list[str]) -> str:
    allowed_line = ", ".join(allowed[:25]) if allowed else "grep, read, list_directory, company_list_tasks, finalize_response"
    return f"""You are a Company OS code agent (persona={persona}).
Write Python code in ```python blocks. Use provided functions only — no network, no subprocess.

Available helpers:
  company_tool(name, arguments=dict)  — call an allowed rlm-tools name
  company_memory_search(query, limit=5)
  finalize_response(answer)           — REQUIRED when done
  stigmergic_note_create(text)

Allowed rlm-tools (use ONLY these names with company_tool): {allowed_line}

CRITICAL:
- Do NOT call skill slugs (repo-intel, validate-delivery, orchestrate-review) — they are not tools here.
- For codebase / repo questions: list_directory, grep, read, company_memory_search, then finalize_response.
- For company tasks: company_list_tasks, company_update_task, company_create_task, etc.

Rules:
- Prefer one code block that completes the task (loops/conditionals encouraged).
- Always call finalize_response(answer) with your final user-facing answer.
- Keep answers concise (bullets ok).
"""


def _run_smol_code_turn_sync(
    company_id: str,
    task_id: str,
    persona: str,
    prompt: str,
) -> tuple[list[dict], float, dict[str, Any]]:
    lines: list[dict] = []
    finalized = False
    t0 = time.monotonic()

    def on_tool(ev: str, tool_name: str, call_id: str) -> None:
        lines.append(
            {
                "type": "runtime",
                "payload": {
                    "event_type": ev,
                    "tool_name": tool_name,
                    "call_id": call_id,
                },
            }
        )
        nonlocal finalized
        if tool_name == "finalize_response" and ev == "tool_complete":
            finalized = True

    lines.append({"type": "phase", "phase": "smol_code_agent"})

    timeout = httpx.Timeout(float(os.environ.get("HSM_CODE_TOOL_CALL_TIMEOUT_SEC", "120")))
    with httpx.Client(timeout=timeout) as client:
        bridge = CompanyOsCodeTools(client, company_id, task_id, on_tool_event=on_tool)
        try:
            tool_list = bridge.list_tools()
        except Exception as exc:
            lines.append({"type": "error", "message": f"list_tools failed: {exc}"})
            tool_list = []
        allowed = [
            name
            for tool in tool_list
            if isinstance(tool, dict)
            and isinstance(name := tool.get("name"), str)
            and name
        ][:40]
        namespace = build_tools_namespace(bridge)

        system = _smol_system_prompt(persona, allowed)
        user = prompt.strip()
        skill = os.environ.get("HSM_META_HARNESS_SKILL_SLUG", "repo-intel").strip() or "repo-intel"
        root = os.environ.get("HSM_REPO_ROOT", os.environ.get("HSMII_HOME", "")).strip() or None
        intel = build_intel_prefix(skill, company_id, user, root)
        if intel:
            user = f"{intel}\n\n---\n\n{user}"

        smol_answer = _try_smolagents_run(user, namespace, allowed)
        if smol_answer:
            lines.append(
                {
                    "type": "done",
                    "ok": True,
                    "finalized": finalized or "finalize" in smol_answer.lower(),
                    "reply": smol_answer[:4000],
                    "execution_mode": "smol_code",
                    "worker_evidence": bridge.tool_calls > 0,
                    "execution_verified": bridge.tool_calls > 0,
                    "tool_calls": bridge.tool_calls,
                }
            )
            return lines, time.monotonic() - t0, {"tool_calls": bridge.tool_calls, "finalized": finalized}

        max_steps = int(os.environ.get("HSM_CODE_AGENT_MAX_STEPS", "6"))
        history = ""
        reply = ""
        for step in range(max_steps):
            try:
                reply = _ollama_chat(
                    system,
                    f"{user}\n\nPrevious output:\n{history[-3000:]}" if history else user,
                )
            except RuntimeError as exc:
                lines.append({"type": "error", "message": str(exc)[:2000]})
                break
            if not reply:
                lines.append({"type": "error", "message": "Ollama returned empty content"})
                break
            blocks = _extract_python_blocks(reply)
            if not blocks:
                history += f"\nAssistant (no code):\n{reply}\n"
                if finalized:
                    break
                continue
            for block in blocks:
                result = _run_python_sandbox(block, namespace)
                history += f"\n``` result:\n{result}\n"
            if finalized:
                break

        lines.append(
            {
                "type": "done",
                "ok": finalized or bridge.tool_calls > 0,
                "finalized": finalized,
                "reply": history[-2000:] if history else reply[:2000] if reply else "",
                "execution_mode": "smol_code",
                "worker_evidence": bridge.tool_calls > 0,
                "execution_verified": finalized and bridge.tool_calls > 0,
                "tool_calls": bridge.tool_calls,
            }
        )

    return lines, time.monotonic() - t0, {"tool_calls": bridge.tool_calls, "finalized": finalized}


async def run_smol_code_turn(
    company_id: str,
    task_id: str,
    persona: str,
    prompt: str,
) -> tuple[list[dict], float, dict[str, Any]]:
    try:
        return await asyncio.to_thread(
            _run_smol_code_turn_sync,
            company_id,
            task_id,
            persona,
            prompt,
        )
    except Exception as exc:
        lines = [
            {"type": "error", "message": str(exc)[:2000]},
            {
                "type": "done",
                "ok": False,
                "finalized": False,
                "reply": "",
                "execution_mode": "smol_code",
                "worker_evidence": False,
                "execution_verified": False,
                "tool_calls": 0,
            },
        ]
        return lines, 0.0, {"tool_calls": 0, "finalized": False, "error": str(exc)}


async def main_async(args: argparse.Namespace) -> int:
    async with httpx.AsyncClient() as client:
        from evaluate_turn import create_task  # local import

        task_id = args.task_id
        if not task_id:
            task_id = await create_task(
                client, args.company_id, args.persona, f"smol-code · {args.persona}"
            )
        lines, elapsed, meta = await run_smol_code_turn(
            args.company_id, task_id, args.persona, args.prompt
        )
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    with out.open("w") as f:
        for row in lines:
            f.write(json.dumps(row) + "\n")
    print(
        json.dumps(
            {
                "elapsed_s": round(elapsed, 2),
                "ndjson_lines": len(lines),
                "tool_calls": meta.get("tool_calls", 0),
                "finalized": meta.get("finalized", False),
                "hsm_base": HSM_BASE,
            }
        ),
        file=sys.stderr,
    )
    return 0


def main() -> None:
    ap = argparse.ArgumentParser(description="Smol-style code agent meta-harness turn")
    ap.add_argument("--company-id", required=True)
    ap.add_argument("--persona", required=True)
    ap.add_argument("--prompt", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--task-id", default="")
    args = ap.parse_args()
    raise SystemExit(asyncio.run(main_async(args)))


if __name__ == "__main__":
    main()
