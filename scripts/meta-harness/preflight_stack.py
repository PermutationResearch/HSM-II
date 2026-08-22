"""Verify Company OS + agent-chat runtime before a live meta-harness run."""
from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request


def _get(url: str, timeout: float = 5.0) -> dict:
    req = urllib.request.Request(url)
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return json.loads(resp.read().decode())


def preflight_stack() -> None:
    next_base = os.environ.get("NEXT_URL", "http://127.0.0.1:3050").rstrip("/")
    hsm_base = os.environ.get("HSM_URL", os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847")).rstrip("/")
    provider = os.environ.get("HSM_AGENT_CHAT_PROVIDER", "").strip().lower()
    backend = os.environ.get("HSM_EXECUTE_WORKER_BACKEND", "").strip().lower()
    execute = os.environ.get("HSM_META_HARNESS_EXECUTE", "agent_chat").strip().lower()
    bridge = os.environ.get("HSM_MEMORY_RERANK_BRIDGE", "").strip()

    errors: list[str] = []
    warnings: list[str] = []

    try:
        _get(f"{next_base}/api/agent-chat-runtime")
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
        errors.append(f"Next not reachable at {next_base}: {e}")

    try:
        _get(f"{hsm_base}/api/company/health")
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
        errors.append(f"hsm_console not reachable at {hsm_base}: {e}")

    expected_model = (
        os.environ.get("HSM_AGENT_CHAT_MODEL", "").strip()
        or os.environ.get("OLLAMA_MODEL", "").strip()
        or os.environ.get("HSM_QWEN3_OLLAMA_CHAT", "").strip()
    )

    if execute in ("ax", "ax_harness", "run-ax", "run_ax"):
        harness = os.environ.get("HSM_CLAUDE_HARNESS_URL", "http://127.0.0.1:3848").rstrip("/")
        try:
            _get(f"{harness}/health")
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
            errors.append(f"claude-harness not reachable at {harness} (HSM_META_HARNESS_EXECUTE=ax): {e}")
        warnings.append(
            "HSM_META_HARNESS_EXECUTE=ax uses demo Ax signature — eval-pack KPIs (company_task_*) need agent_chat."
        )
    else:
        if provider == "ollama" and backend and backend != "hsm_native_worker":
            warnings.append(
                f"HSM_EXECUTE_WORKER_BACKEND={backend} on Ollama often scores ~0.09 (0 tools). "
                "Prefer hsm_native_worker (default in config/qwen3-ollama.env)."
            )
        try:
            runtime = _get(f"{next_base}/api/agent-chat-runtime")
            worker = runtime.get("worker") or {}
            chat = runtime.get("chat") or {}
            integrations = runtime.get("integrations") or {}
            unified = runtime.get("unifiedStack") or ""
            model = worker.get("ollama_model") or chat.get("model") or "?"
            print(
                f"[preflight] agent-chat runtime: provider={chat.get('provider')} "
                f"model={model} worker_providers={worker.get('llm_providers')} "
                f"integrations={integrations}",
                file=sys.stderr,
            )
            if unified:
                print(f"[preflight] unifiedStack: {unified}", file=sys.stderr)
            if expected_model and model != "?" and model != expected_model:
                errors.append(
                    f"Runtime model '{model}' != harness expected '{expected_model}'. "
                    "Restart stack: bash scripts/company-os-harness.sh up"
                )
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
            warnings.append(f"Could not read /api/agent-chat-runtime: {e}")

    if execute in ("smol_code", "smolagents", "code_agent", "codeagent"):
        try:
            _get(f"{hsm_base}/api/company/health")
            print(
                f"[preflight] smol_code path: tools via {hsm_base}/api/company/.../rlm-tools "
                f"(model={expected_model or '?'})",
                file=sys.stderr,
            )
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError):
            pass

    if bridge == "1" and provider == "ollama":
        warnings.append(
            "HSM_MEMORY_RERANK_BRIDGE=1 loads embedding on GPU — set 0 for eval "
            "(config/qwen3-ollama.env default)."
        )

    if os.environ.get("HSM_CLAUDE_HARNESS", "").strip() == "1":
        harness = os.environ.get("HSM_CLAUDE_HARNESS_URL", "http://127.0.0.1:3848").rstrip("/")
        try:
            _get(f"{harness}/health")
            print(
                f"[preflight] Ax sidecar OK at {harness} "
                f"(model={os.environ.get('HSM_AX_MODEL', expected_model or '?')})",
                file=sys.stderr,
            )
        except (urllib.error.URLError, TimeoutError, json.JSONDecodeError) as e:
            warnings.append(f"Ax sidecar not reachable at {harness}: {e}")

    for w in warnings:
        print(f"[preflight] warn: {w}", file=sys.stderr)
    if errors:
        for err in errors:
            print(f"[preflight] error: {err}", file=sys.stderr)
        sys.exit(1)

    print(
        "[preflight] stack OK "
        f"(execute={execute or 'agent_chat'} backend={backend or 'auto'} provider={provider or '?'})",
        file=sys.stderr,
    )
