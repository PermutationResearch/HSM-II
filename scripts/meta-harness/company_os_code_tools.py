"""
HTTP bridge for Smol-style CodeAgent turns — calls the same Rust tool registry as
hsm_native_worker via POST …/rlm-tools/tools/call (no ReAct JSON loop).

Uses sync httpx so exec() / smolagents never nest asyncio.run() on a shared AsyncClient.
"""
from __future__ import annotations

import json
import os
import uuid
from typing import Any, Callable, Optional

import httpx

HSM_BASE = os.environ.get("HSM_URL", os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847")).rstrip("/")

# Skill slugs the console dispatches — not rlm-tools names (calling these → 403).
_SKILL_SLUGS = frozenset(
    {
        "repo-intel",
        "orchestrate-review",
        "validate-delivery",
        "osiris-intel",
        "operator-chat",
    }
)

# Synthetic rlm-tools (worker terminal tools) — always allowed even if list cache is stale.
_ALWAYS_RLM_TOOLS = frozenset({"finalize_response", "stigmergic_note_create"})


def _auth_headers() -> dict[str, str]:
    token = (
        os.environ.get("HSM_COMPANY_API_BEARER", "").strip()
        or os.environ.get("HSM_COMPANY_API_BEARER_TOKEN", "").strip()
        or os.environ.get("OPERATOR_SECRET", "").strip()
        or os.environ.get("HSM_OPERATOR_SECRET", "").strip()
    )
    return {"Authorization": f"Bearer {token}"} if token else {}


def _disallowed_tool_message(tool: str, allowed: set[str]) -> str:
    sample = ", ".join(sorted(allowed)[:16])
    if tool in _SKILL_SLUGS:
        hint = (
            f"'{tool}' is a console skill slug, not an rlm-tools name. "
            "Use workspace tools (grep, read, list_directory) and company_* tools instead."
        )
    else:
        hint = f"Tool {tool!r} is not in the rlm-tools allowlist."
    return json.dumps(
        {
            "error": f"{hint} Allowed examples: {sample}",
            "forbidden": True,
            "ok": False,
        },
        ensure_ascii=False,
    )


class CompanyOsCodeTools:
    """Sync callable from generated Python inside the code-agent sandbox."""

    def __init__(
        self,
        client: httpx.Client,
        company_id: str,
        task_id: str,
        on_tool_event: Optional[Callable[[str, str, str], None]] = None,
    ) -> None:
        self.client = client
        self.company_id = company_id
        self.task_id = task_id
        self.on_tool_event = on_tool_event
        self.tool_calls = 0
        self._allowed: set[str] = set()

    def _base(self) -> str:
        return f"{HSM_BASE}/api/company/companies/{self.company_id}/tasks/{self.task_id}/rlm-tools"

    def list_tools(self) -> list[dict[str, Any]]:
        r = self.client.get(
            f"{self._base()}/tools/list",
            headers=_auth_headers(),
            timeout=30.0,
        )
        r.raise_for_status()
        body = r.json()
        tools = body.get("tools") if isinstance(body.get("tools"), list) else []
        self._allowed = {
            str(t.get("name")).strip()
            for t in tools
            if isinstance(t, dict) and isinstance(t.get("name"), str) and str(t.get("name")).strip()
        } | _ALWAYS_RLM_TOOLS
        return tools

    def call(self, name: str, arguments: Optional[dict[str, Any]] = None) -> str:
        tool = (name or "").strip()
        if not tool:
            return json.dumps({"error": "tool name required"})
        if self._allowed and tool not in self._allowed:
            err = _disallowed_tool_message(tool, self._allowed)
            if self.on_tool_event:
                self.on_tool_event("tool_error", tool, str(uuid.uuid4()))
            return err
        call_id = str(uuid.uuid4())
        if self.on_tool_event:
            self.on_tool_event("tool_start", tool, call_id)
        payload = {"name": tool, "arguments": arguments or {}}
        try:
            r = self.client.post(
                f"{self._base()}/tools/call",
                json=payload,
                headers=_auth_headers(),
                timeout=float(os.environ.get("HSM_CODE_TOOL_CALL_TIMEOUT_SEC", "120")),
            )
            if r.status_code == 403:
                err = _disallowed_tool_message(tool, self._allowed)
                if self.on_tool_event:
                    self.on_tool_event("tool_error", tool, call_id)
                return err
            r.raise_for_status()
            body = r.json()
            text = json.dumps(body, ensure_ascii=False)[:8000]
            self.tool_calls += 1
            if self.on_tool_event:
                self.on_tool_event("tool_complete", tool, call_id)
            return text
        except Exception as exc:
            err = json.dumps({"error": str(exc), "ok": False})
            if self.on_tool_event:
                self.on_tool_event("tool_error", tool, call_id)
            return err

    def memory_search(self, query: str, limit: int = 5) -> str:
        return self.call(
            "company_memory_search",
            {"query": query, "limit": limit},
        )

    def finalize(self, answer: str) -> str:
        return self.call(
            "finalize_response",
            {"answer": answer, "summary": answer[:500]},
        )

    def stigmergic_note(self, text: str) -> str:
        return self.call("stigmergic_note_create", {"text": text})


def build_tools_namespace(bridge: CompanyOsCodeTools) -> dict[str, Any]:
    """Sync helpers for exec() — no asyncio nesting."""

    def company_tool(name: str, arguments: dict | None = None) -> str:
        return bridge.call(name, arguments)

    def company_memory_search(query: str, limit: int = 5) -> str:
        return bridge.memory_search(query, limit=limit)

    def finalize_response(answer: str) -> str:
        return bridge.finalize(answer)

    def stigmergic_note_create(text: str) -> str:
        return bridge.stigmergic_note(text)

    return {
        "company_tool": company_tool,
        "company_memory_search": company_memory_search,
        "finalize_response": finalize_response,
        "stigmergic_note_create": stigmergic_note_create,
        "json": json,
    }
