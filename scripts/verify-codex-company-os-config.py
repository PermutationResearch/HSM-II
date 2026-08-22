#!/usr/bin/env python3
"""Fail closed when the HSM-II Codex config weakens its authority boundary."""

from __future__ import annotations

import re
import sys
from pathlib import Path
from typing import Any

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.9 on the supported macOS toolchain.
    import tomli as tomllib


ROOT = Path(__file__).resolve().parents[1]
CONFIG_PATH = ROOT / ".codex" / "config.toml"
MCP_LAUNCHER = ROOT / "scripts" / "company-os-mcp-server.sh"
SECRET_RE = re.compile(
    r"(?:authorization|cookie|password|passwd|secret|token|api[_-]?key|credential)",
    re.IGNORECASE,
)


def fail(message: str) -> None:
    print(f"codex-company-os-config: FAIL: {message}", file=sys.stderr)
    raise SystemExit(1)


def walk(value: Any, path: tuple[str, ...] = ()) -> None:
    if isinstance(value, dict):
        for key, child in value.items():
            child_path = (*path, str(key))
            if SECRET_RE.search(str(key)):
                fail(f"credential-shaped TOML key: {'.'.join(child_path)}")
            walk(child, child_path)
    elif isinstance(value, list):
        for index, child in enumerate(value):
            walk(child, (*path, str(index)))
    elif isinstance(value, str) and SECRET_RE.search(value):
        fail(f"credential-shaped TOML value at {'.'.join(path)}")


def main() -> None:
    try:
        config = tomllib.loads(CONFIG_PATH.read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as exc:
        fail(f"cannot load {CONFIG_PATH}: {exc}")

    if config.get("sandbox_mode") != "workspace-write":
        fail("sandbox_mode must be workspace-write")
    if config.get("approval_policy") != "on-request":
        fail("approval_policy must be on-request")
    if config.get("approvals_reviewer") != "user":
        fail("approvals_reviewer must remain user")
    if config.get("sandbox_workspace_write", {}).get("network_access") is not False:
        fail("workspace network access must be disabled")
    if config.get("features", {}).get("hooks") is not True:
        fail("features.hooks must be enabled")

    app_defaults = config.get("apps", {}).get("_default", {})
    if app_defaults.get("destructive_enabled") is not False:
        fail("destructive app tools must be disabled by default")
    if app_defaults.get("open_world_enabled") is not False:
        fail("open-world app tools must be disabled by default")
    if app_defaults.get("default_tools_approval_mode") != "writes":
        fail("app writes must require approval by default")

    mcp = config.get("mcp_servers", {}).get("company-os", {})
    expected_args = ["scripts/company-os-mcp-server.sh"]
    if mcp.get("command") != "/bin/bash" or mcp.get("args") != expected_args:
        fail("company-os MCP must run through the canonical authenticated launcher")
    if mcp.get("cwd") != str(ROOT):
        fail("company-os MCP cwd must be the absolute repository root for Codex Desktop")
    if mcp.get("enabled") is not True:
        fail("company-os MCP must be enabled")
    if not MCP_LAUNCHER.is_file():
        fail(f"missing MCP launcher: {MCP_LAUNCHER}")

    walk(config)
    print("codex-company-os-config: PASS")


if __name__ == "__main__":
    main()
