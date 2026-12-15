#!/usr/bin/env python3
"""Thin Company OS authority/receipt adapter for agent tool hooks.

The hook classifies an attempted tool call, but never grants authority. In
``enforce`` mode only a Company OS admission response can allow execution.
Post-tool receipts are likewise accepted only when the server returns the
canonical ledger receipt identity.
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import sys
import tempfile
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any
from urllib import error, parse, request


MAX_HOOK_INPUT_BYTES = 1_048_576
MAX_SUMMARY_CHARS = 2_048
DEFAULT_TIMEOUT_SECONDS = 2.0
VALID_MODES = {"off", "audit", "enforce"}
ACTION_SCHEMA = "hsm.company_os.run_capability_action.v1"
RUN_GRANT_HEADER = "X-HSM-Run-Capability-Grant"
RUN_SIGNATURE_HEADER = "X-HSM-Run-Capability-Signature"
OMP_BOUNDED_MCP_WRAPPER = "omp_bounded_mcp_eval"
WRAPPER_AWAITING_TRANSPORT = "awaiting_nested_transport"
WRAPPER_TRANSPORT_AUTHORIZED = "nested_transport_authorized"
NATIVE_ACTION_DIAGNOSTIC_SCHEMA = "hsm.company_os.native_action_diagnostic.v1"
NATIVE_ACTION_DENIAL_REF_SCHEMA = "hsm.company_os.native_action_denial_ref.v1"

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
            for name in (
                "HSM_COMPANY_ID",
                "HSM_TASK_ID",
                "HSM_PRINCIPAL_TOKEN",
                "HSM_COMPANY_OS_RUN_GRANT",
                "HSM_COMPANY_OS_RUN_GRANT_SIGNATURE",
                "HSM_COMPANY_OS_RUN_ID",
            )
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


def _decode_run_grant(payload: str) -> dict[str, Any]:
    try:
        raw = base64.urlsafe_b64decode(payload + ("=" * (-len(payload) % 4)))
        claims = json.loads(raw)
    except (ValueError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("run capability grant payload is malformed") from exc
    if not isinstance(claims, dict) or claims.get("schema") != "hsm.company_os.run_capability_grant.v1":
        raise HookRefusal("run capability grant schema is unsupported")
    return claims


RUN_GRANT_FILE_SCHEMA = "hsm.company_os.run_grant_file.v1"


def renewed_run_grant(path: str, company_id: str, run_id: str) -> dict[str, str] | None:
    """The grant the parent session renewed for exactly this run, if configured.

    Same contract as services/company-os-mcp-server/src/run-grant-file.ts. A
    configured file that is unsafe or names another run refuses; it never falls
    back to the admission grant silently.
    """
    path = path.strip()
    if not path:
        return None
    grant_path = Path(path)
    if not grant_path.is_absolute():
        raise HookRefusal("run grant file path must be absolute")
    try:
        stat = grant_path.lstat()
    except OSError as exc:
        raise HookRefusal("run grant file is unavailable") from exc
    if (
        grant_path.is_symlink()
        or not grant_path.is_file()
        or stat.st_mode & 0o077
        or stat.st_uid != os.getuid()
        or stat.st_size > 16 * 1024
    ):
        raise HookRefusal("run grant file must be a private regular file owned by this user")
    try:
        grant = json.loads(grant_path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("run grant file is not valid JSON") from exc
    if (
        not isinstance(grant, dict)
        or grant.get("schema") != RUN_GRANT_FILE_SCHEMA
        or grant.get("company_id") != company_id
        or grant.get("run_id") != run_id
        or not isinstance(grant.get("payload"), str)
        or not grant["payload"]
        or not isinstance(grant.get("signature"), str)
        or not grant["signature"]
    ):
        raise HookRefusal("run grant file does not match this company and run")
    return {"payload": grant["payload"], "signature": grant["signature"]}


def run_capability_context() -> dict[str, Any]:
    names = {
        "payload": "HSM_COMPANY_OS_RUN_GRANT",
        "signature": "HSM_COMPANY_OS_RUN_GRANT_SIGNATURE",
        "company_id": "HSM_COMPANY_ID",
        "run_id": "HSM_COMPANY_OS_RUN_ID",
        "workspace_root": "HSM_COMPANY_OS_NATIVE_ACTION_WORKSPACE_ROOT",
        "state_dir": "HSM_COMPANY_OS_NATIVE_ACTION_STATE_DIR",
    }
    values = {key: os.environ.get(env_name, "").strip() for key, env_name in names.items()}
    missing = [env_name for key, env_name in names.items() if not values[key]]
    if missing:
        raise HookRefusal("missing run-capability hook context: " + ", ".join(missing))
    renewed = renewed_run_grant(
        os.environ.get("HSM_COMPANY_OS_RUN_GRANT_FILE", ""),
        values["company_id"],
        values["run_id"],
    )
    if renewed is not None:
        values.update(renewed)
    claims = _decode_run_grant(values["payload"])
    if claims.get("company_id") != values["company_id"] or claims.get("run_id") != values["run_id"]:
        raise HookRefusal("run capability grant contradicts the hook tenant or run")
    if claims.get("delegable") is not False:
        raise HookRefusal("run capability grant must be non-delegable")
    if claims.get("workspace_roots") != [values["workspace_root"]]:
        raise HookRefusal("run capability grant contradicts the admitted workspace root")
    try:
        uuid.UUID(values["company_id"])
        uuid.UUID(values["run_id"])
    except ValueError as exc:
        raise HookRefusal("run-capability hook tenant or run is not a UUID") from exc
    state_dir = Path(values["state_dir"])
    try:
        stat = state_dir.lstat()
    except OSError as exc:
        raise HookRefusal("native-action state directory is unavailable") from exc
    if state_dir.is_symlink() or not state_dir.is_dir() or stat.st_mode & 0o077:
        raise HookRefusal("native-action state directory must be a private regular directory")
    return {**values, "claims": claims, "state_path": state_dir}


def _absolute_target(value: str, cwd: str) -> str:
    path = Path(value).expanduser()
    if not path.is_absolute():
        path = Path(cwd) / path
    return str(path.resolve(strict=False))


# apply_patch file headers, including a rename's `*** Move to:` destination.
PATCH_TARGET_RE = re.compile(
    r"^\*\*\* (?:(?:Add|Update|Delete) File|Move to): (.+?)\s*$", re.MULTILINE
)


def _targets(tool_name: str, tool_input: dict[str, Any], cwd: str) -> list[str]:
    values: list[str] = []
    for key in ("path", "file_path", "filepath", "directory", "cwd"):
        value = tool_input.get(key)
        if isinstance(value, str) and value.strip():
            values.append(_absolute_target(value.strip(), cwd))
    paths = tool_input.get("paths")
    if isinstance(paths, list):
        values.extend(
            _absolute_target(value.strip(), cwd)
            for value in paths[:64]
            if isinstance(value, str) and value.strip()
        )
    patch_keys = ["patch", "patch_text"]
    if tool_name == "apply_patch":
        # Codex CLI (rust-v0.160.0) sends the patch body as `command`. Shell
        # tools use `command` too, so only apply_patch parses it as a patch.
        patch_keys.insert(0, "command")
    for key in patch_keys:
        patch_text = tool_input.get(key)
        if isinstance(patch_text, str):
            for match in PATCH_TARGET_RE.finditer(patch_text):
                values.append(_absolute_target(match.group(1).strip(), cwd))
    return list(dict.fromkeys(values))[:64]


def _canonical_mcp_tool(tool_name: str) -> str:
    if tool_name.startswith("mcp__company_os__"):
        name = tool_name.removeprefix("mcp__company_os__")
        return name if name.startswith("company_os_") else "company_os_" + name
    if tool_name.startswith("mcp__company_os_"):
        return tool_name.removeprefix("mcp__")
    return tool_name


def _omp_xdev_company_os_call(
    tool_name: str, tool_input: dict[str, Any]
) -> tuple[str, dict[str, Any]] | None:
    if tool_name.strip().lower() != "write":
        return None
    path = tool_input.get("path")
    content = tool_input.get("content")
    if not isinstance(path, str) or not isinstance(content, str):
        return None
    suffix = path.removeprefix("xd://mcp__company_os_")
    if (
        suffix == path
        or not suffix
        or not all(ch.isascii() and (ch.isalnum() or ch in "_-") for ch in suffix)
    ):
        return None
    try:
        arguments = json.loads(content)
    except json.JSONDecodeError:
        return None
    if not isinstance(arguments, dict):
        return None
    return "company_os_" + suffix, arguments


def _omp_xdev_tool_name(path: str) -> str | None:
    """The virtual device an OMP ``write`` to ``xd://<name>`` invokes.

    Mirrors OMP's own device resolver (everything after the scheme is the
    name; ``/``, ``?`` and ``#`` are refused) and the desktop harness
    normalizer, so both classifiers name the same tool for the same call.
    """
    trimmed = path.strip()
    if len(trimmed) < 5 or trimmed[:5].lower() != "xd://":
        return None
    name = trimmed[5:]
    if (
        not name
        or len(name) > 128
        or any(ch in "/?#" or ch.isspace() or ord(ch) < 0x20 or ord(ch) == 0x7F for ch in name)
    ):
        return None
    return name


def _omp_xdev_write(
    tool_name: str, tool_input: dict[str, Any]
) -> tuple[str, dict[str, Any]] | None:
    """A ``write`` to a virtual device that is not a Company OS call.

    Returns the device name and the exact receipt-bound arguments: the tool
    input minus OMP's per-call intent string ``i``, matching the harness.
    """
    if tool_name.strip().lower() != "write":
        return None
    path = tool_input.get("path")
    if not isinstance(path, str) or not isinstance(tool_input.get("content"), str):
        return None
    name = _omp_xdev_tool_name(path)
    if name is None:
        return None
    arguments = {
        key: value
        for key, value in tool_input.items()
        if not (key == "i" and isinstance(value, str))
    }
    return name, arguments

def _omp_eval_company_os_call(
    tool_name: str, tool_input: dict[str, Any]
) -> tuple[str, dict[str, Any]] | None:
    if tool_name.strip().lower() != "eval" or tool_input.get("language") != "py":
        return None
    code = tool_input.get("code")
    if not isinstance(code, str) or "cells" in tool_input:
        return None

    def invocation(
        assignment_line: str, sink_line: str
    ) -> tuple[str, dict[str, Any], str] | None:
        # OMP 19.6 exposes MCP methods in eval as async server namespaces.
        assignment = re.fullmatch(
            r"([A-Za-z_][A-Za-z0-9_]*) = "
            r"(?:(?:await )?tool\.((?:mcp__company_os_|company_os_)[A-Za-z0-9_]+)"
            r"|await company_os\.([a-z][a-z0-9_]*))\((.*)\)",
            assignment_line,
        )
        sink = re.fullmatch(r"(?:display|print)\(([A-Za-z_][A-Za-z0-9_]*)\)", sink_line)
        if assignment is None or sink is None or assignment.group(1) != sink.group(1):
            return None
        raw_tool = assignment.group(2) or "company_os_" + assignment.group(3)
        argument_source = assignment.group(4)
        try:
            arguments = {} if not argument_source else json.loads(argument_source)
        except json.JSONDecodeError:
            return None
        if not isinstance(arguments, dict):
            return None
        return _canonical_mcp_tool(raw_tool), arguments, raw_tool

    lines = code.strip().splitlines()
    if len(lines) == 2:
        parsed = invocation(lines[0], lines[1])
        return None if parsed is None else parsed[:2]
    if len(lines) != 5 or lines[0] != "try:":
        return None
    if not lines[1].startswith("    ") or not lines[2].startswith("    "):
        return None
    assignment_line = lines[1][4:]
    sink_line = lines[2][4:]
    if assignment_line.strip() != assignment_line or sink_line.strip() != sink_line:
        return None
    exception = re.fullmatch(r"except Exception as ([A-Za-z_][A-Za-z0-9_]*):", lines[3])
    if exception is None or not lines[4].startswith("    "):
        return None
    parsed = invocation(assignment_line, sink_line)
    if parsed is None:
        return None
    canonical_tool, arguments, raw_tool = parsed
    error_variable = exception.group(1)
    expected_log = (
        f'print("{raw_tool} unavailable:", type({error_variable}).__name__, '
        f"str({error_variable})[:300])"
    )
    if lines[4][4:] != expected_log:
        return None
    return canonical_tool, arguments


def _omp_eval_acp_command(tool_input: dict[str, Any]) -> str | None:
    cells_value = tool_input.get("cells")
    if isinstance(cells_value, list):
        cells = cells_value
    elif isinstance(tool_input.get("code"), str):
        cells = [tool_input]
    else:
        return None
    lines: list[str] = []
    for cell in cells:
        if not isinstance(cell, dict):
            continue
        code = cell.get("code")
        if not isinstance(code, str) or not code:
            continue
        language = cell.get("language")
        language = language if isinstance(language, str) and language else "?"
        title = cell.get("title")
        heading = f"[{language}] {title}" if isinstance(title, str) and title else f"[{language}]"
        lines.extend((heading, code))
    return "\n".join(lines) if lines else None


def _omp_direct_company_os_call(
    tool_name: str, tool_input: dict[str, Any]
) -> tuple[str, dict[str, Any]] | None:
    canonical_tool = _canonical_mcp_tool(tool_name.strip())
    if not tool_name.strip().startswith("mcp__company_os_"):
        return None
    arguments = dict(tool_input)
    if isinstance(arguments.get("i"), str):
        # OMP adds `i` as its human-readable tool intent annotation. It is
        # transport metadata, not an argument sent to the Company OS MCP tool.
        arguments.pop("i")
    return canonical_tool, arguments


def _canonical_mcp_call(
    tool_name: str, tool_input: dict[str, Any]
) -> tuple[str, dict[str, Any] | None]:
    wrapped = (
        _omp_xdev_company_os_call(tool_name, tool_input)
        or _omp_eval_company_os_call(tool_name, tool_input)
        or _omp_direct_company_os_call(tool_name, tool_input)
    )
    if wrapped is not None:
        return wrapped
    canonical_tool = _canonical_mcp_tool(tool_name.strip())
    arguments = tool_input if canonical_tool.startswith("company_os_") else None
    return canonical_tool, arguments


def native_action_intent(data: dict[str, Any], context: dict[str, Any]) -> dict[str, Any]:
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if not isinstance(tool_name, str) or not tool_name.strip() or not isinstance(tool_input, dict):
        raise HookRefusal("tool_name and tool_input are required")
    lower = tool_name.strip().lower()
    # OMP is deliberately launched from a private directory so Bun cannot
    # autoload the repository's .env into MCP children. Resolve relative tool
    # paths from the separately verified admitted root, never that process cwd.
    cwd_value = (
        context.get("workspace_root")
        or data.get("cwd")
        or tool_input.get("cwd")
        or os.getcwd()
    )
    cwd = _absolute_target(cwd_value, os.getcwd()) if isinstance(cwd_value, str) else os.getcwd()
    action_id = str(
        uuid.uuid5(
            uuid.UUID(context["run_id"]),
            "hsm.native-action.v1\0" + call_id(data, tool_name, tool_input),
        )
    )
    kind = "unsupported"
    targets: list[str] = []
    command = None
    egress_domain = None
    canonical_tool, mcp_arguments = _canonical_mcp_call(tool_name, tool_input)
    is_mcp = canonical_tool.startswith("company_os_") or lower.startswith("mcp__")
    native_tool = lower
    xdev_write = None if is_mcp else _omp_xdev_write(tool_name, tool_input)
    if is_mcp:
        kind = "mcp"
        if mcp_arguments is not None:
            command = canonical_digest(mcp_arguments)
    elif xdev_write is not None:
        # An OMP `write` to `xd://<name>` invokes the virtual device `<name>`;
        # it is that (unsupported) native tool, not a file write to a path
        # that does not exist. The harness types the same call the same way
        # and verifies the denial receipt against this digest.
        native_tool, xdev_arguments = xdev_write
        command = canonical_digest(xdev_arguments)
    elif lower == "todo":
        todo_arguments = dict(tool_input)
        if isinstance(todo_arguments.get("i"), str):
            todo_arguments.pop("i")
        command = canonical_digest(todo_arguments)
    elif lower == "eval":
        command = _omp_eval_acp_command(tool_input)
        if command is not None:
            kind = "shell"
    elif lower in {"read", "grep", "glob", "find", "ls", "lsp", "search_files"}:
        kind = "file_read"
        targets = _targets(lower, tool_input, cwd) or [cwd]
    elif lower in {"edit", "write", "multiedit", "apply_patch", "notebookedit", "notebook"}:
        kind = "file_write"
        targets = _targets(lower, tool_input, cwd)
    elif lower in {"bash", "shell", "exec_command", "python"}:
        kind = "shell"
        value = tool_input.get("command", tool_input.get("cmd"))
        command = value if isinstance(value, str) else None
    elif any(marker in lower for marker in ("browser", "web_search", "web_fetch")):
        kind = "browser"
        value = tool_input.get("url") or tool_input.get("uri")
        if isinstance(value, str):
            egress_domain = parse.urlparse(value).hostname
    elif any(marker in lower for marker in ("task", "subagent", "spawn_agent")):
        kind = "subagent"
    return {
        "schema": ACTION_SCHEMA,
        "action_id": action_id,
        "grant_payload": context["payload"],
        "grant_signature": context["signature"],
        "kind": kind,
        # Native (non-MCP) tools are judged against the grant's signed
        # native-tool ceiling, whose vocabulary is lowercase; harness spellings
        # differ per CLI (Claude Code sends `Read`, codex `read_file`). MCP
        # tool identities keep their exact canonical name.
        "tool_name": canonical_tool if is_mcp else native_tool,
        "targets": targets,
        "command": command,
        "egress_domain": egress_domain,
        "risk_score": 0.0,
    }


def _capability_endpoint(context: dict[str, Any], action_id: str | None = None) -> str:
    base = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/")
    root = (
        f"{base}/api/company/companies/{context['company_id']}"
        f"/agent-runs/{context['run_id']}/capability-actions"
    )
    return f"{root}/{action_id}/settle" if action_id else f"{root}/authorize"


def _bounded_http_error_code(exc: error.HTTPError) -> str | None:
    try:
        raw = exc.read(MAX_SUMMARY_CHARS + 1)
        parsed = json.loads(raw[:MAX_SUMMARY_CHARS])
    except (OSError, UnicodeDecodeError, json.JSONDecodeError):
        return None
    code = parsed.get("error") if isinstance(parsed, dict) else None
    if not isinstance(code, str) or not re.fullmatch(r"[a-z0-9_]{1,128}", code):
        return None
    return code


def post_capability_json(url: str, payload: dict[str, Any], context: dict[str, Any]) -> dict[str, Any]:
    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json",
        RUN_GRANT_HEADER: context["payload"],
        RUN_SIGNATURE_HEADER: context["signature"],
    }
    timeout_raw = os.environ.get("HSM_COMPANY_OS_HOOK_TIMEOUT_SECONDS", "")
    try:
        timeout = float(timeout_raw) if timeout_raw else DEFAULT_TIMEOUT_SECONDS
    except ValueError:
        timeout = DEFAULT_TIMEOUT_SECONDS
    req = request.Request(
        url,
        data=json.dumps(payload, separators=(",", ":")).encode("utf-8"),
        headers=headers,
        method="POST",
    )
    try:
        with request.urlopen(req, timeout=min(max(timeout, 0.1), 10.0)) as response:
            raw = response.read(MAX_HOOK_INPUT_BYTES + 1)
    except error.HTTPError as exc:
        code = _bounded_http_error_code(exc)
        detail = f" ({code})" if code else ""
        raise HookRefusal(
            f"Company OS capability authority returned HTTP {exc.code}{detail}"
        ) from exc
    except (error.URLError, TimeoutError, OSError) as exc:
        raise HookRefusal(f"Company OS capability authority unavailable: {exc}") from exc
    if len(raw) > MAX_HOOK_INPUT_BYTES:
        raise HookRefusal("Company OS capability response exceeds 1 MiB")
    try:
        parsed = json.loads(raw)
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HookRefusal("Company OS capability authority returned invalid JSON") from exc
    if not isinstance(parsed, dict):
        raise HookRefusal("Company OS capability response must be an object")
    return parsed


def _state_file(context: dict[str, Any], data: dict[str, Any]) -> Path:
    tool_name = data.get("tool_name") if isinstance(data.get("tool_name"), str) else ""
    tool_input = data.get("tool_input") if isinstance(data.get("tool_input"), dict) else {}
    key = call_id(data, tool_name, tool_input)
    return _state_file_for_call_id(context, key)


def _state_file_for_call_id(context: dict[str, Any], tool_call_id: str) -> Path:
    return context["state_path"] / (
        hashlib.sha256(tool_call_id.encode()).hexdigest() + ".json"
    )


def _semantic_action_digest(intent: dict[str, Any]) -> str:
    return canonical_digest(
        {
            "kind": intent["kind"],
            "tool_name": intent["tool_name"],
            "targets": intent["targets"],
            "command": intent["command"],
            "egress_domain": intent["egress_domain"],
            "risk_score": intent["risk_score"],
        }
    )


def _diagnostic_identity(value: str) -> str:
    return "sha256:" + hashlib.sha256(value.encode("utf-8")).hexdigest()


def _append_native_action_diagnostic(
    context: dict[str, Any], phase: str, **fields: Any
) -> None:
    """Append a bounded, secret-free cross-process guard diagnostic when enabled."""
    configured = os.environ.get(
        "HSM_COMPANY_OS_NATIVE_ACTION_DIAGNOSTIC_LOG", ""
    ).strip()
    if not configured:
        return
    event = {
        "schema": NATIVE_ACTION_DIAGNOSTIC_SCHEMA,
        "phase": phase[:64],
        "run_id": context["run_id"],
        "state_dir_identity": _diagnostic_identity(str(context["state_path"])),
        **fields,
    }
    encoded = (
        json.dumps(event, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
        + "\n"
    ).encode("utf-8")
    if len(encoded) > 16_384:
        return
    try:
        descriptor = os.open(configured, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
        try:
            os.write(descriptor, encoded)
        finally:
            os.close(descriptor)
    except OSError:
        # Diagnostics must never weaken or block the authority decision itself.
        return


def _write_state(path: Path, state: dict[str, Any]) -> None:
    descriptor, temporary = tempfile.mkstemp(prefix=".native-action.", dir=path.parent)
    try:
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            json.dump(state, handle, sort_keys=True, separators=(",", ":"))
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temporary, 0o600)
        os.replace(temporary, path)
    finally:
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass


def _read_state(path: Path, unavailable_message: str) -> dict[str, Any]:
    try:
        if path.is_symlink() or not path.is_file():
            raise OSError("state path is not a regular file")
        state = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        raise HookRefusal(unavailable_message) from exc
    if not isinstance(state, dict) or state.get("schema") != ACTION_SCHEMA:
        raise HookRefusal(unavailable_message)
    return state


def _active_parent_tool_use_ids(data: dict[str, Any]) -> list[str]:
    raw = data.get("active_parent_tool_use_ids")
    if raw is None:
        return []
    if not isinstance(raw, list) or any(
        not isinstance(value, str) or not value.strip() or len(value.strip()) > 256
        for value in raw
    ):
        raise HookRefusal("active parent tool-call identities are malformed")
    return [value.strip() for value in raw]


def _active_wrapper_candidates(
    context: dict[str, Any], intent: dict[str, Any]
) -> list[tuple[Path, dict[str, Any]]]:
    semantic_digest = _semantic_action_digest(intent)
    candidates: list[tuple[Path, dict[str, Any]]] = []
    for path in sorted(context["state_path"].glob("*.json")):
        if not re.fullmatch(r"[a-f0-9]{64}\.json", path.name):
            raise HookRefusal("native-action state directory contains an unexpected entry")
        state = _read_state(path, "active wrapper authorization state is unreadable")
        if (
            state.get("wrapper_kind") != OMP_BOUNDED_MCP_WRAPPER
            or state.get("wrapper_status") != WRAPPER_AWAITING_TRANSPORT
            or state.get("settled") is not False
        ):
            continue
        if (
            state.get("tool_name") == intent["tool_name"]
            and state.get("semantic_action_digest") == semantic_digest
        ):
            candidates.append((path, state))
    _append_native_action_diagnostic(
        context,
        "wrapper_candidates",
        canonical_tool=intent["tool_name"],
        semantic_action_digest=semantic_digest,
        candidate_count=len(candidates),
        candidates=[
            {
                "state_file": path.name,
                "action_id": state.get("action_id"),
                "wrapper_kind": state.get("wrapper_kind"),
                "wrapper_status": state.get("wrapper_status"),
            }
            for path, state in candidates[:8]
        ],
        state_files=[path.name for path in sorted(context["state_path"].glob("*.json"))[:16]],
    )
    return candidates


def _nested_parent_alias(
    data: dict[str, Any], context: dict[str, Any], intent: dict[str, Any],
    *, server_transport: bool = False,
) -> tuple[Path, dict[str, Any]] | None:
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if not isinstance(tool_name, str) or not isinstance(tool_input, dict):
        return None
    xdev_transport = _omp_xdev_company_os_call(tool_name, tool_input)
    direct_transport = _omp_direct_company_os_call(tool_name, tool_input)
    if xdev_transport is None and direct_transport is None:
        return None
    parent_ids = _active_parent_tool_use_ids(data)
    if direct_transport is not None and not parent_ids:
        # Unlike the legacy xdev transport, the direct MCP form is also a
        # valid independent top-level call. Alias it only when the extension
        # proves the bounded eval wrapper is actively on the call stack.
        return None
    current_id = call_id(data, tool_name, tool_input)
    if parent_ids:
        if len(parent_ids) != 1:
            raise HookRefusal("nested Company OS transport requires exactly one active parent")
        parent_id = parent_ids[0]
        if parent_id == current_id:
            raise HookRefusal("nested Company OS transport cannot alias itself")
        parent_path = _state_file_for_call_id(context, parent_id)
        parent = _read_state(
            parent_path, "active parent authorization is unavailable or unreadable"
        )
    else:
        candidates = _active_wrapper_candidates(context, intent)
        if not candidates:
            return None
        if len(candidates) != 1:
            raise HookRefusal("nested Company OS transport matches multiple active wrappers")
        parent_path, parent = candidates[0]
    if parent.get("alias_parent_state_file") is not None:
        raise HookRefusal("nested Company OS transport cannot alias another alias")
    if parent.get("wrapper_kind") != OMP_BOUNDED_MCP_WRAPPER:
        raise HookRefusal("nested Company OS transport parent is not a bounded wrapper")
    if parent.get("wrapper_status") != WRAPPER_AWAITING_TRANSPORT:
        raise HookRefusal("active parent authorization already has a nested transport")
    if parent.get("settled") is not False:
        raise HookRefusal("active parent authorization is already settled")
    semantic_digest = _semantic_action_digest(intent)
    if (
        parent.get("tool_name") != intent["tool_name"]
        or parent.get("semantic_action_digest") != semantic_digest
    ):
        raise HookRefusal("nested Company OS transport does not match active parent action")
    alias_path = _state_file(context, data)
    alias = {
        "schema": ACTION_SCHEMA,
        "action_id": parent["action_id"],
        "call_action_id": intent["action_id"],
        "binding_digest": parent["binding_digest"],
        "authorization_receipt_id": parent.get("authorization_receipt_id"),
        "server_transport": server_transport,
        "tool_name": intent["tool_name"],
        "semantic_action_digest": semantic_digest,
        "alias_parent_state_file": parent_path.name,
        "settled": False,
    }
    if alias_path.exists():
        existing = _read_state(alias_path, "nested native-action alias state is unreadable")
        if existing != alias:
            raise HookRefusal("nested tool-call identity was already bound to another action")
    else:
        _write_state(
            parent_path,
            {
                **parent,
                "wrapper_status": WRAPPER_TRANSPORT_AUTHORIZED,
                "nested_alias_state_file": alias_path.name,
                "server_transport": server_transport,
            },
        )
        _write_state(alias_path, alias)
    return alias_path, alias


def _is_local_only_omp_tool(data: dict[str, Any]) -> bool:
    """Tools that only update OMP's in-process presentation state.

    These calls do not touch the workspace, network, subprocesses, or Company
    OS records, so creating a governed native-action receipt for them invents
    a side effect that never happened. Keep this allowlist deliberately exact.
    """
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    return (
        isinstance(tool_name, str)
        and tool_name.strip().lower() == "todo"
        and isinstance(tool_input, dict)
    )


def run_capability_pre_tool(
    data: dict[str, Any], *, server_transport: bool = False
) -> dict[str, Any]:
    if server_transport:
        # This is a receipt link for an independently admitted MCP call.
        # It must never create an authorization for an unmatched transport.
        if not isinstance(data.get("tool_input"), dict) or not isinstance(
            data.get("tool_name"), str
        ) or _omp_xdev_company_os_call(data["tool_name"], data["tool_input"]) is None:
            raise HookRefusal("server transport requires an exact Company OS MCP call")
    if _is_local_only_omp_tool(data):
        return {"allowed": True, "local_only": True}
    context = run_capability_context()
    intent = native_action_intent(data, context)
    tool_name = data.get("tool_name") if isinstance(data.get("tool_name"), str) else ""
    tool_input = data.get("tool_input") if isinstance(data.get("tool_input"), dict) else {}
    _append_native_action_diagnostic(
        context,
        "pre_intent",
        source_tool_name=tool_name[:128],
        tool_input_shape=[
            {
                "key": str(key)[:128],
                "type": type(value).__name__,
            }
            for key, value in sorted(tool_input.items(), key=lambda item: str(item[0]))[:32]
        ],
        call_id_identity=_diagnostic_identity(call_id(data, tool_name, tool_input)),
        call_action_id=intent["action_id"],
        canonical_tool=intent["tool_name"],
        command_digest=intent["command"],
        semantic_action_digest=_semantic_action_digest(intent),
        bounded_wrapper=_omp_eval_company_os_call(tool_name, tool_input) is not None,
        nested_transport=_omp_xdev_company_os_call(tool_name, tool_input) is not None,
        active_parent_count=len(_active_parent_tool_use_ids(data)),
    )
    aliased = _nested_parent_alias(data, context, intent, server_transport=server_transport)
    if aliased is not None:
        alias_path, state = aliased
        _append_native_action_diagnostic(
            context,
            "pre_alias_reused",
            call_action_id=intent["action_id"],
            action_id=state["action_id"],
            canonical_tool=intent["tool_name"],
            semantic_action_digest=state["semantic_action_digest"],
            alias_state_file=alias_path.name,
            parent_state_file=state["alias_parent_state_file"],
        )
        return {
            "allowed": True,
            "action_id": state["action_id"],
            "binding_digest": state["binding_digest"],
            "authorization_receipt_id": state.get("authorization_receipt_id"),
        }
    if server_transport:
        return {"passthrough": True}
    response = post_capability_json(_capability_endpoint(context), intent, context)
    decision = response.get("decision")
    digest = response.get("binding_digest")
    if decision == "deny":
        action_id = response.get("action_id")
        receipt_event_id = response.get("receipt_event_id")
        if (
            action_id != intent["action_id"]
            or not isinstance(digest, str)
            or not re.fullmatch(r"sha256:[a-f0-9]{64}", digest)
            or not isinstance(receipt_event_id, str)
            or len(receipt_event_id) > 128
        ):
            raise HookRefusal("Company OS denial lacks an exact immutable receipt reference")
        denial_reason = str(
            response.get("reason") or "Company OS denied the exact native action"
        )
        approval_request_id = response.get("approval_request_id")
        if isinstance(approval_request_id, str) and 0 < len(approval_request_id) <= 64:
            denial_reason = (
                f"{denial_reason}; doorbell: approval request {approval_request_id} now awaits"
                " a human decision in Company OS - once a separate operator approves, re-run"
                " this exact tool call once (the grant is one-shot and expires in minutes)"
            )
        return {
            "allowed": False,
            "reason": denial_reason[:MAX_SUMMARY_CHARS],
            "denial_ref": {
                "schema": NATIVE_ACTION_DENIAL_REF_SCHEMA,
                "decision": "deny",
                "company_id": context["company_id"],
                "run_id": context["run_id"],
                "action_id": action_id,
                "binding_digest": digest,
                "receipt_event_id": receipt_event_id,
            },
        }
    if decision != "allow":
        reason = str(response.get("reason") or "Company OS denied the exact native action")
        if decision == "require_approval" and isinstance(digest, str):
            reason = f"{reason}; approval binding {digest}"
            approval_request_id = response.get("approval_request_id")
            if isinstance(approval_request_id, str) and 0 < len(approval_request_id) <= 64:
                reason = (
                    f"{reason}; doorbell: approval request {approval_request_id} now awaits a"
                    " human decision in Company OS - once a separate operator approves, re-run"
                    " this exact tool call once (the grant is one-shot and expires in minutes)"
                )
        raise HookRefusal(reason)
    if not isinstance(digest, str) or not digest.startswith("sha256:"):
        raise HookRefusal("Company OS allowed without an exact action binding digest")
    state = {
        "schema": ACTION_SCHEMA,
        "action_id": intent["action_id"],
        "call_action_id": intent["action_id"],
        "binding_digest": digest,
        "authorization_receipt_id": response.get("receipt_event_id"),
        "tool_name": intent["tool_name"],
        "semantic_action_digest": _semantic_action_digest(intent),
        "alias_parent_state_file": None,
        "wrapper_kind": (
            OMP_BOUNDED_MCP_WRAPPER
            if _omp_eval_company_os_call(data["tool_name"], data["tool_input"]) is not None
            else None
        ),
        "wrapper_status": (
            WRAPPER_AWAITING_TRANSPORT
            if _omp_eval_company_os_call(data["tool_name"], data["tool_input"]) is not None
            else None
        ),
        "settled": False,
    }
    path = _state_file(context, data)
    if path.exists():
        try:
            existing = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            raise HookRefusal("native-action replay state is unreadable") from exc
        if existing != state:
            raise HookRefusal("tool-call identity was already bound to a different native action")
    else:
        _write_state(path, state)
    _append_native_action_diagnostic(
        context,
        "pre_authorized",
        call_action_id=intent["action_id"],
        action_id=intent["action_id"],
        canonical_tool=intent["tool_name"],
        semantic_action_digest=state["semantic_action_digest"],
        state_file=path.name,
        wrapper_kind=state["wrapper_kind"],
        wrapper_status=state["wrapper_status"],
    )
    return {"allowed": True, "action_id": intent["action_id"], "binding_digest": digest,
            "authorization_receipt_id": response.get("receipt_event_id")}


def _settlement_result(state: dict[str, Any]) -> dict[str, Any]:
    receipt = state.get("receipt_event_id")
    outcome = state.get("outcome")
    if not isinstance(receipt, str) or not receipt or outcome not in ("success", "error"):
        raise HookRefusal("settled native action lacks its immutable receipt or outcome")
    nested = bool(state.get("alias_parent_state_file") or state.get("nested_alias_state_file"))
    if state.get("wrapper_kind") == OMP_BOUNDED_MCP_WRAPPER and not nested and outcome == "success":
        raise HookRefusal("bounded wrapper lacks confirmed transport evidence")
    return {
        "settled": True,
        "action_id": state["action_id"],
        "tool_name": state["tool_name"],
        "authorization_receipt_id": state.get("authorization_receipt_id"),
        "receipt_event_id": receipt,
        "outcome": outcome,
        "nested_transport": nested,
        "server_transport": state.get("server_transport") is True,
    }


def run_capability_post_tool(data: dict[str, Any]) -> dict[str, Any]:
    if _is_local_only_omp_tool(data):
        return {"settled": True, "local_only": True}
    context = run_capability_context()
    path = _state_file(context, data)
    state = _read_state(
        path, "terminal tool result has no exact pre-execution authorization"
    )
    intent = native_action_intent(data, context)
    _append_native_action_diagnostic(
        context,
        "post_state",
        call_action_id=intent["action_id"],
        action_id=state.get("action_id"),
        canonical_tool=intent["tool_name"],
        semantic_action_digest=_semantic_action_digest(intent),
        state_file=path.name,
        alias_parent_state_file=state.get("alias_parent_state_file"),
        wrapper_kind=state.get("wrapper_kind"),
        wrapper_status=state.get("wrapper_status"),
        settled=state.get("settled"),
    )
    if (
        state.get("call_action_id", state.get("action_id")) != intent["action_id"]
        or state.get("tool_name") != intent["tool_name"]
        or state.get("semantic_action_digest") != _semantic_action_digest(intent)
    ):
        raise HookRefusal("terminal tool result does not match the authorized action shape")
    if state.get("settled") is True:
        return _settlement_result(state)
    parent_filename = state.get("alias_parent_state_file")
    parent_path = None
    parent = None
    if parent_filename is not None:
        if not isinstance(parent_filename, str) or not re.fullmatch(
            r"[a-f0-9]{64}\.json", parent_filename
        ):
            raise HookRefusal("nested native-action parent reference is malformed")
        parent_path = context["state_path"] / parent_filename
        parent = _read_state(
            parent_path, "nested native-action parent state is unavailable"
        )
        if (
            parent.get("action_id") != state["action_id"]
            or parent.get("binding_digest") != state["binding_digest"]
            or parent.get("semantic_action_digest") != state["semantic_action_digest"]
            or parent.get("wrapper_kind") != OMP_BOUNDED_MCP_WRAPPER
            or parent.get("wrapper_status") != WRAPPER_TRANSPORT_AUTHORIZED
            or parent.get("nested_alias_state_file") != path.name
            or parent.get("settled") is not False
        ):
            raise HookRefusal("nested native-action parent binding changed before settlement")
    elif state.get("wrapper_status") == WRAPPER_TRANSPORT_AUTHORIZED:
        raise HookRefusal("bounded wrapper cannot settle before its nested transport")
    result = data.get("tool_response", data.get("tool_result", data.get("content")))
    failed = bool(data.get("is_error")) or data.get("tool_error") is not None
    if state.get("wrapper_kind") == OMP_BOUNDED_MCP_WRAPPER:
        # A wrapper can catch a transport exception. Only a settled alias above
        # may supply success. Close an unexecuted wrapper with a failure receipt.
        failed = True
        result = {"error": "missing_nested_transport", "wrapper_result": result}
    outcome = "error" if failed else "success"
    settlement = {
        "schema": ACTION_SCHEMA,
        "grant_payload": context["payload"],
        "grant_signature": context["signature"],
        "binding_digest": state["binding_digest"],
        "outcome": outcome,
        "result_digest": canonical_digest(result),
    }
    response = post_capability_json(
        _capability_endpoint(context, state["action_id"]), settlement, context
    )
    if (
        response.get("settled") is not True
        or not response.get("receipt_event_id")
        or response.get("outcome", outcome) != outcome
    ):
        # Name the payload that failed confirmation — a bare refusal here has
        # already cost a full debugging session.
        summary = json.dumps(
            {key: response.get(key) for key in ("settled", "idempotent", "outcome", "error", "message")},
            separators=(",", ":"),
        )[:300]
        raise HookRefusal(
            f"Company OS did not confirm the immutable action settlement (response: {summary})"
        )
    receipt_event_id = response["receipt_event_id"]
    terminal_state = {
        **state,
        "settled": True,
        "outcome": outcome,
        "result_digest": settlement["result_digest"],
        "receipt_event_id": receipt_event_id,
    }
    if parent_path is not None and parent is not None:
        _write_state(
            parent_path,
            {
                **parent,
                "settled": True,
                "wrapper_status": "settled",
                "outcome": outcome,
                "result_digest": settlement["result_digest"],
                "receipt_event_id": receipt_event_id,
            },
        )
    _write_state(path, terminal_state)
    return _settlement_result(terminal_state)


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


ENDPOINT_SUFFIXES = {
    "admission": "admission",
    "receipt": "receipts",
    "context_reset": "context-reset",
    "state_readback": "state-readback",
}
# Operating rule "memory loss" (docs/company-os/OPERATING_RULES.md): Company OS
# refuses governed calls after a reported context wipe until the state is read.
STATE_READBACK_REQUIRED = "state_readback_required"
CONTEXT_RESET_SOURCES = ("compact", "resume", "clear")
MAX_STATE_RENDER_CHARS = 3_000
MAX_STATE_ITEMS = 5


def endpoint(kind: str, company_id: str) -> str:
    explicit = os.environ.get(f"HSM_COMPANY_OS_HOOK_{kind.upper()}_URL", "").strip()
    if explicit:
        return explicit
    base = os.environ.get("HSM_CONSOLE_URL", "http://127.0.0.1:3847").rstrip("/")
    suffix = ENDPOINT_SUFFIXES[kind]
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


def report_context_reset(source: str, session_id: Any = None) -> dict[str, Any]:
    """Tell Company OS this agent lost its context while holding the task."""
    if source not in CONTEXT_RESET_SOURCES:
        raise HookRefusal(f"unsupported context reset source: {source}")
    context = required_context()
    payload = {
        "schema": "hsm.company_os.agent_hook.context_reset.v1",
        "company_id": context["company_id"],
        "task_id": context["task_id"],
        "source": source,
        "session_id": session_id if isinstance(session_id, str) and session_id else None,
    }
    response = post_json(endpoint("context_reset", context["company_id"]), payload, context["principal_token"])
    if response.get("recorded") is not True:
        raise HookRefusal("Company OS did not record the context reset")
    return response


def read_back_state(session_id: Any = None) -> dict[str, Any]:
    """Fetch the task's current ledger state; Company OS records the delivery."""
    context = required_context()
    payload = {
        "schema": "hsm.company_os.agent_hook.state_readback.v1",
        "company_id": context["company_id"],
        "task_id": context["task_id"],
        "session_id": session_id if isinstance(session_id, str) and session_id else None,
    }
    response = post_json(endpoint("state_readback", context["company_id"]), payload, context["principal_token"])
    if response.get("recorded") is not True or not isinstance(response.get("state"), dict):
        raise HookRefusal("Company OS did not return the task state")
    return response["state"]


def _brief_texts(items: Any, key: str) -> list[str]:
    texts = []
    for item in items if isinstance(items, list) else []:
        value = item.get(key) if isinstance(item, dict) else None
        if isinstance(value, str) and value.strip():
            texts.append(" ".join(value.split()))
        if len(texts) == MAX_STATE_ITEMS:
            break
    return texts


def render_state(state: dict[str, Any]) -> str:
    """Bounded plain-text rendering of a handoff brief for the model."""
    boundary = state.get("boundary") if isinstance(state.get("boundary"), dict) else {}
    lines = [
        f"Task: {state.get('title')} ({state.get('task_id')})",
        f"State: {state.get('state')}; latest run: {boundary.get('latest_run_status')}; "
        f"checked out by: {boundary.get('checked_out_by')}",
        f"Next pending decision: {state.get('next_pending_decision')}",
    ]
    for label, key, field in (
        ("Verified facts", "facts", "text"),
        ("Unverified assumptions", "assumptions", "text"),
        ("Open refusals", "open_refusals", "code"),
        ("Artifacts touched", "artifacts_touched", None),
    ):
        raw = state.get(key)
        items = (
            [str(item) for item in raw[:MAX_STATE_ITEMS]] if field is None and isinstance(raw, list)
            else _brief_texts(raw, field) if field else []
        )
        if items:
            lines.append(f"{label}:")
            lines.extend(f"- {item}" for item in items)
    text = "\n".join(lines)
    if len(text) > MAX_STATE_RENDER_CHARS:
        text = text[: MAX_STATE_RENDER_CHARS - 3] + "..."
    return text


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
    cwd = data.get("cwd")
    cwd = cwd if isinstance(cwd, str) and cwd else os.getcwd()
    match = trauma_guard.check_command(command, trauma_guard.load_traumas(), cwd)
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
    if response.get("reason") == STATE_READBACK_REQUIRED:
        # Read the state now so the refusal itself delivers it; the retried
        # call is then admitted on its own merits.
        state = read_back_state(data.get("session_id"))
        raise HookRefusal(
            "state_readback_required: your context was wiped, so Company OS refused this call "
            "until you read the task's current state. Read it below, then retry the call.\n"
            + render_state(state)
        )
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


def dev_session_lease_warning(data: dict[str, Any], harness: str) -> None:
    """Audit-mode only: lease the files an interactive session just edited and
    show the model any shared-tree conflict (docs/company-os/DEV_SESSION_FILE_LEASES.md).
    Fails open: an import or runtime failure changes nothing about the hook."""
    if not harness:
        return
    try:
        import dev_session_leases
    except Exception:  # noqa: BLE001 - optional, fail open
        return
    warning = dev_session_leases.after_edit(data, harness)
    if warning:
        print(dev_session_leases.post_tool_output(warning))


def session_end(harness: str) -> int:
    try:
        data = read_hook_input()
        import dev_session_leases

        dev_session_leases.session_end(data, harness)
    except Exception:  # noqa: BLE001 - teardown must never fail a session
        pass
    return 0


def post_tool(data: dict[str, Any], mode: str, harness: str = "") -> int:
    if mode == "off":
        return 0
    tool_name = data.get("tool_name")
    tool_input = data.get("tool_input")
    if not isinstance(tool_name, str) or not isinstance(tool_input, dict):
        raise HookRefusal("tool_name and tool_input are required")
    if mode == "audit":
        dev_session_lease_warning(data, harness)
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
    if failed and int(response.get("consecutive_failures") or 0) >= 2:
        escalation = response.get("escalation")
        valid_escalation = (
            isinstance(escalation, dict)
            and escalation.get("schema") == "hsm.company_os.escalation.v1"
            and escalation.get("source") == "agent_tool_receipts"
            and escalation.get("scope") == "company"
            and escalation.get("scope_id") == context["company_id"]
            and escalation.get("reason") == "consecutive_failure_streak"
            and isinstance(escalation.get("streak"), int)
            and escalation["streak"] >= 2
            and escalation.get("threshold") == 2
            and isinstance(escalation.get("evidence"), str)
            and escalation["evidence"].startswith("governance_event:")
            and escalation.get("requested_authority") == "advise"
        )
        if not valid_escalation:
            raise HookRefusal("consecutive failures lack a valid escalation envelope")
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
    parser.add_argument("phase", choices=("pre", "transport-pre", "post", "session-end"))
    parser.add_argument("--protocol", choices=("hook", "json"), default="hook")
    parser.add_argument(
        "--harness",
        choices=("claude", "codex"),
        default=None,
        help="which harness runs this hook; enables dev-session file leases in audit mode",
    )
    args = parser.parse_args()
    harness = args.harness or ""
    if args.phase == "session-end":
        return session_end(harness)
    mode = hook_mode()
    try:
        data = read_hook_input()
        has_grant = bool(os.environ.get("HSM_COMPANY_OS_RUN_GRANT", "").strip())
        if args.phase == "transport-pre" and (args.protocol != "json" or not has_grant):
            raise HookRefusal("MCP transport linking requires a governed JSON request")
        if has_grant:
            result = (
                run_capability_post_tool(data)
                if args.phase == "post"
                else run_capability_pre_tool(data, server_transport=args.phase == "transport-pre")
            )
            if args.protocol == "json":
                print(json.dumps(result, separators=(",", ":")))
                return 0
            if (
                args.phase == "post"
                and result.get("outcome") == "error"
                and _omp_eval_company_os_call(data["tool_name"], data["tool_input"]) is not None
            ):
                raise HookRefusal("Company OS wrapper has no successful transport settlement")
            if args.phase == "pre" and result.get("allowed") is False:
                reason = str(result.get("reason") or "Company OS denied the native action")
                denial_ref = result.get("denial_ref")
                if isinstance(denial_ref, dict):
                    # The desktop settles a hook-denied consequential action
                    # only against this exact signed reference; without the
                    # line the whole turn fails settlement at terminal.
                    reason += "\nCompany-OS-Denial-Ref: " + json.dumps(
                        denial_ref, separators=(",", ":"), sort_keys=True
                    )
                return deny(reason)
            return 0
        return pre_tool(data, mode) if args.phase == "pre" else post_tool(data, mode, harness)
    except HookRefusal as exc:
        if mode == "audit":
            audit_warning(str(exc))
            return 0
        if args.protocol == "json":
            print(json.dumps({"allowed": False, "reason": str(exc)}, separators=(",", ":")))
            return 0 if args.phase == "pre" else 2
        if args.phase == "pre":
            return deny(str(exc))
        print(f"Company OS governance receipt failure: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
