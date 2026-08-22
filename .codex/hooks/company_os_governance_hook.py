#!/usr/bin/env python3
"""Thin Company OS authority/receipt adapter for agent tool hooks.

The hook classifies an attempted tool call, but never grants authority. In
``enforce`` mode only a Company OS admission response can allow execution.
Post-tool receipts are likewise accepted only when the server returns the
canonical ledger receipt identity.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import sys
from dataclasses import dataclass
from typing import Any
from urllib import error, parse, request


MAX_HOOK_INPUT_BYTES = 1_048_576
MAX_SUMMARY_CHARS = 2_048
DEFAULT_TIMEOUT_SECONDS = 2.0
VALID_MODES = {"off", "audit", "enforce"}

MUTATING_TOOLS = {
    "bash",
    "shell",
    "write",
    "edit",
    "multiedit",
    "notebookedit",
    "apply_patch",
    "computer",
}
COST_TOOL_MARKERS = (
    "imagegen",
    "llm",
    "model",
    "external_api",
    "browser",
    "web_search",
    "gpu",
)
COST_COMMAND_RE = re.compile(
    r"(?:^|[;&|]\s*)(?:cargo\s+(?:build|test|run)|npm\s+(?:run\s+build|test)|"
    r"pnpm\s+(?:build|test)|docker\s+(?:build|compose)|curl\b|ollama\s+run\b)",
    re.IGNORECASE,
)
VCS_COMMAND_RE = re.compile(
    r"(?:^|[;&|()]\s*)(?:command\s+)?(?:git|jj|jujutsu)(?:\s|$)", re.IGNORECASE
)
HIGH_STAKES_RE = re.compile(
    r"(?:skill(?:_|-)?(?:upsert|write|promot)|memory(?:_|-)?write|"
    r"self(?:_|-)?improvement(?:_|-)?apply|email(?:_|-)?approve|"
    r"protected(?:_|-)?assign|\bgit\s+push\b|\bjj\s+git\s+push\b)",
    re.IGNORECASE,
)
SECRET_KEY_RE = re.compile(
    r"(?:authorization|cookie|password|passwd|secret|token|api[_-]?key|credential)",
    re.IGNORECASE,
)
SECRET_VALUE_RE = re.compile(
    r"(?i)(bearer\s+)[^\s'\"]+|"
    r"\b(?:sk|hsmp|ghp|github_pat|xox[baprs])[-_][A-Za-z0-9._-]{8,}"
)


@dataclass(frozen=True)
class Effect:
    mutating: bool
    cost_incurring: bool
    vcs: bool
    high_stakes: bool

    @property
    def authority_required(self) -> bool:
        return self.mutating or self.cost_incurring or self.high_stakes

    def as_json(self) -> dict[str, bool]:
        return {
            "mutating": self.mutating,
            "cost_incurring": self.cost_incurring,
            "vcs": self.vcs,
            "high_stakes": self.high_stakes,
        }


class HookRefusal(RuntimeError):
    pass


def _truthy(value: str | None) -> bool:
    return (value or "").strip().lower() in {"1", "true", "yes", "on"}


def hook_mode() -> str:
    configured = os.environ.get("HSM_COMPANY_OS_HOOK_MODE")
    if configured is None:
        governed_context_present = any(
            os.environ.get(name, "").strip()
            for name in ("HSM_COMPANY_ID", "HSM_TASK_ID", "HSM_PRINCIPAL_TOKEN")
        )
        return "enforce" if governed_context_present else "audit"
    mode = configured.strip().lower()
    return mode if mode in VALID_MODES else "enforce"


def read_hook_input() -> dict[str, Any]:
    raw = sys.stdin.buffer.read(MAX_HOOK_INPUT_BYTES + 1)
    if len(raw) > MAX_HOOK_INPUT_BYTES:
        raise HookRefusal("hook input exceeds the bounded 1 MiB limit")
    try:
        value = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("hook input is not valid JSON") from exc
    if not isinstance(value, dict):
        raise HookRefusal("hook input must be a JSON object")
    return value


def canonical_digest(value: Any) -> str:
    encoded = json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=False
    ).encode("utf-8")
    return "sha256:" + hashlib.sha256(encoded).hexdigest()


def redact(value: Any, key: str = "") -> Any:
    if SECRET_KEY_RE.search(key):
        return "[REDACTED]"
    if isinstance(value, dict):
        return {str(k): redact(v, str(k)) for k, v in value.items()}
    if isinstance(value, list):
        return [redact(item) for item in value[:50]]
    if isinstance(value, str):
        return SECRET_VALUE_RE.sub(lambda m: (m.group(1) if m.lastindex else "") + "[REDACTED]", value)
    if value is None or isinstance(value, (bool, int, float)):
        return value
    return f"<{type(value).__name__}>"


def bounded_summary(tool_input: dict[str, Any]) -> str:
    rendered = json.dumps(
        redact(tool_input), sort_keys=True, separators=(",", ":"), ensure_ascii=False
    )
    return rendered[:MAX_SUMMARY_CHARS]


def classify(tool_name: str, tool_input: dict[str, Any]) -> Effect:
    lower_name = tool_name.strip().lower()
    command = tool_input.get("command")
    command = command if isinstance(command, str) else ""
    rendered = json.dumps(redact(tool_input), sort_keys=True, ensure_ascii=False)
    vcs = bool(VCS_COMMAND_RE.search(command))
    high_stakes = bool(HIGH_STAKES_RE.search(f"{tool_name} {command} {rendered}"))
    cost_incurring = any(marker in lower_name for marker in COST_TOOL_MARKERS) or bool(
        COST_COMMAND_RE.search(command)
    )
    mutating = lower_name in MUTATING_TOOLS or vcs
    return Effect(mutating, cost_incurring, vcs, high_stakes)


def call_id(data: dict[str, Any], tool_name: str, tool_input: dict[str, Any]) -> str:
    for key in ("tool_use_id", "tool_call_id", "call_id"):
        value = data.get(key)
        if isinstance(value, str) and value.strip():
            return value.strip()[:256]
    seed = {
        "session_id": data.get("session_id"),
        "tool_name": tool_name,
        "tool_input_digest": canonical_digest(tool_input),
    }
    return canonical_digest(seed)


def required_context() -> dict[str, str]:
    names = {
        "company_id": "HSM_COMPANY_ID",
        "task_id": "HSM_TASK_ID",
        "principal_token": "HSM_PRINCIPAL_TOKEN",
    }
    values = {key: os.environ.get(env_name, "").strip() for key, env_name in names.items()}
    missing = [env_name for key, env_name in names.items() if not values[key]]
    if missing:
        raise HookRefusal("missing governed hook context: " + ", ".join(missing))
    return values


def endpoint(kind: str, company_id: str) -> str:
    explicit = os.environ.get(f"HSM_COMPANY_OS_HOOK_{kind.upper()}_URL", "").strip()
    if explicit:
        return explicit
    base = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/")
    suffix = "admission" if kind == "admission" else "receipts"
    return f"{base}/api/company/companies/{company_id}/agent-hooks/{suffix}"


def post_json(url: str, payload: dict[str, Any], principal_token: str) -> dict[str, Any]:
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json",
        "X-HSM-Principal-Token": principal_token,
    }
    company_id = payload.get("company_id")
    if isinstance(company_id, str) and company_id:
        headers["X-HSM-Principal-Company-Id"] = company_id
    transport = (
        os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()
    if transport:
        headers["Authorization"] = f"Bearer {transport}"
    timeout_raw = os.environ.get("HSM_COMPANY_OS_HOOK_TIMEOUT_SECONDS", "")
    try:
        timeout = float(timeout_raw) if timeout_raw else DEFAULT_TIMEOUT_SECONDS
    except ValueError:
        timeout = DEFAULT_TIMEOUT_SECONDS
    timeout = min(max(timeout, 0.1), 10.0)
    req = request.Request(
        url,
        data=json.dumps(payload, separators=(",", ":")).encode("utf-8"),
        headers=headers,
        method="POST",
    )
    try:
        with request.urlopen(req, timeout=timeout) as response:
            raw = response.read(MAX_HOOK_INPUT_BYTES + 1)
            if len(raw) > MAX_HOOK_INPUT_BYTES:
                raise HookRefusal("Company OS hook response exceeds 1 MiB")
    except error.HTTPError as exc:
        raise HookRefusal(f"Company OS returned HTTP {exc.code}") from exc
    except (error.URLError, TimeoutError, OSError) as exc:
        raise HookRefusal(f"Company OS hook endpoint unavailable: {exc}") from exc
    try:
        parsed = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("Company OS returned invalid JSON") from exc
    if not isinstance(parsed, dict):
        raise HookRefusal("Company OS hook response must be an object")
    return parsed


def get_json(url: str, principal_token: str) -> dict[str, Any]:
    headers = {
        "Accept": "application/json",
        "X-HSM-Principal-Token": principal_token,
    }
    transport = (
        os.environ.get("HSM_COMPANY_API_BEARER_TOKEN")
        or os.environ.get("HSM_COMPANY_API_TOKEN")
        or ""
    ).strip()
    if transport:
        headers["Authorization"] = f"Bearer {transport}"
    req = request.Request(url, headers=headers, method="GET")
    try:
        with request.urlopen(req, timeout=DEFAULT_TIMEOUT_SECONDS) as response:
            raw = response.read(MAX_HOOK_INPUT_BYTES + 1)
            if len(raw) > MAX_HOOK_INPUT_BYTES:
                raise HookRefusal("Company OS context recovery exceeds 1 MiB")
    except error.HTTPError as exc:
        raise HookRefusal(f"Company OS context recovery returned HTTP {exc.code}") from exc
    except (error.URLError, TimeoutError, OSError) as exc:
        raise HookRefusal(f"Company OS context recovery unavailable: {exc}") from exc
    try:
        parsed = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("Company OS context recovery returned invalid JSON") from exc
    if not isinstance(parsed, dict):
        raise HookRefusal("Company OS context recovery must be an object")
    return parsed


def deny(reason: str, event_name: str = "PreToolUse") -> int:
    output = {
        "hookSpecificOutput": {
            "hookEventName": event_name,
            "permissionDecision": "deny",
            "permissionDecisionReason": f"Company OS governance guard: {reason}",
        }
    }
    print(json.dumps(output, separators=(",", ":")))
    return 0


def audit_warning(message: str) -> None:
    print(f"Company OS hook audit warning: {message}", file=sys.stderr)


def run_trauma_guard(data: dict[str, Any]) -> str | None:
    try:
        import trauma_guard
    except ImportError:
        return None
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if tool_name != "Bash" or not isinstance(tool_input, dict):
        return None
    command = tool_input.get("command")
    if not isinstance(command, str) or not command:
        return None
    match = trauma_guard.check_command(command, trauma_guard.load_traumas())
    if not match:
        return None
    trigger = match.get("trigger_event") if isinstance(match, dict) else None
    trigger = trigger if isinstance(trigger, dict) else {}
    return str(trigger.get("human_message") or "command matches an active trauma rule")


def pre_tool(data: dict[str, Any], mode: str) -> int:
    trauma_reason = run_trauma_guard(data)
    if trauma_reason:
        return deny(trauma_reason)
    if mode == "off":
        return 0

    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if not isinstance(tool_name, str) or not isinstance(tool_input, dict):
        raise HookRefusal("tool_name and tool_input are required")
    effect = classify(tool_name, tool_input)
    if not effect.authority_required:
        return 0

    context = required_context()
    payload = {
        "schema": "hsm.company_os.agent_hook.admission.v1",
        "company_id": context["company_id"],
        "task_id": context["task_id"],
        "task_lease_id": os.environ.get("HSM_TASK_LEASE_ID") or None,
        "call_id": call_id(data, tool_name, tool_input),
        "tool_name": tool_name,
        "effect": effect.as_json(),
        "input_digest": canonical_digest(tool_input),
        "input_summary": bounded_summary(tool_input),
        "session_id": data.get("session_id"),
    }
    response = post_json(endpoint("admission", context["company_id"]), payload, context["principal_token"])
    if response.get("allowed") is not True:
        raise HookRefusal(str(response.get("reason") or "Company OS denied admission"))
    if not isinstance(response.get("admission_id"), str) or not response["admission_id"].strip():
        raise HookRefusal("Company OS allowed without a ledger admission_id")
    budget = response.get("budget")
    if effect.cost_incurring and (not isinstance(budget, dict) or budget.get("allowed") is not True):
        raise HookRefusal("cost-incurring action lacks an affirmative budget admission")
    if effect.vcs:
        if response.get("execution_lane") != "vcs_broker":
            raise HookRefusal("direct VCS authority is forbidden; admission must require vcs_broker")
        raise HookRefusal("direct Git/Jujutsu execution is forbidden; route this operation through the VCS broker")
    if effect.high_stakes:
        verifier = response.get("verifier")
        if not isinstance(verifier, dict) or verifier.get("separate") is not True or not verifier.get("receipt_id"):
            raise HookRefusal("high-stakes action lacks a separate verifier receipt")
    return 0


def post_tool(data: dict[str, Any], mode: str) -> int:
    if mode == "off":
        return 0
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if not isinstance(tool_name, str) or not isinstance(tool_input, dict):
        raise HookRefusal("tool_name and tool_input are required")
    effect = classify(tool_name, tool_input)
    if not effect.authority_required and not _truthy(os.environ.get("HSM_COMPANY_OS_RECEIPT_ALL_TOOLS")):
        return 0
    context = required_context()
    result = data.get("tool_response", data.get("tool_result"))
    failed = bool(data.get("is_error")) or data.get("tool_error") is not None
    payload = {
        "schema": "hsm.company_os.agent_hook.receipt.v1",
        "company_id": context["company_id"],
        "task_id": context["task_id"],
        "task_lease_id": os.environ.get("HSM_TASK_LEASE_ID") or None,
        "call_id": call_id(data, tool_name, tool_input),
        "tool_name": tool_name,
        "effect": effect.as_json(),
        "input_digest": canonical_digest(tool_input),
        "outcome": "failure" if failed else "success",
        "result_digest": canonical_digest(result),
        "session_id": data.get("session_id"),
    }
    response = post_json(endpoint("receipt", context["company_id"]), payload, context["principal_token"])
    if response.get("recorded") is not True or not response.get("receipt_id"):
        raise HookRefusal("Company OS did not confirm an immutable tool receipt")
    if failed and response.get("repair") is not True:
        raise HookRefusal("failed tool receipt did not enter repair mode")
    if failed and int(response.get("consecutive_failures") or 0) >= 2 and not response.get("escalation_reason"):
        raise HookRefusal("consecutive failures lack escalation_reason")
    if failed:
        recovery_path = response.get("context_recovery_path")
        if not isinstance(recovery_path, str) or not recovery_path.startswith("/"):
            raise HookRefusal("failed tool receipt lacks a bounded Company OS context recovery path")
        base = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/") + "/"
        overview = get_json(parse.urljoin(base, recovery_path.lstrip("/")), context["principal_token"])
        recovered = json.dumps(
            redact(overview), sort_keys=True, separators=(",", ":"), ensure_ascii=False
        )[:8_192]
        print(json.dumps({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": "Company OS repair context: " + recovered,
            }
        }, separators=(",", ":")))
    return 0


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("phase", choices=("pre", "post"))
    args = parser.parse_args()
    mode = hook_mode()
    try:
        data = read_hook_input()
        return pre_tool(data, mode) if args.phase == "pre" else post_tool(data, mode)
    except HookRefusal as exc:
        if mode == "audit":
            audit_warning(str(exc))
            return 0
        if args.phase == "pre":
            return deny(str(exc))
        print(f"Company OS governance receipt failure: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
