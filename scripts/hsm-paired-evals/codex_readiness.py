"""Verify the installed Codex account and the isolated HSM eval connector."""

import asyncio
import json
import re
import subprocess
from hashlib import sha256

SERVER = "hsm_eval"
PROBE = "readiness"
DISABLED_FEATURES = ("hooks", "plugins", "remote_plugin", "shell_tool")


class ReadinessError(RuntimeError):
    """The requested Codex eval must not start."""


def launch_options(executable, work, command, args):
    """Build trial flags and add inherited-server disables for the app server."""
    flags = [arg for feature in DISABLED_FEATURES for arg in ("--disable", feature)]
    try:
        result = subprocess.run(
            [str(executable), *flags, "mcp", "list", "--json"],
            cwd=work,
            capture_output=True,
            text=True,
            check=True,
            timeout=10,
        )
        servers = json.loads(result.stdout)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise ReadinessError(
            "Could not inspect the local Codex MCP configuration."
        ) from error

    if not isinstance(servers, list):
        raise ReadinessError("Codex returned a malformed MCP server inventory.")

    settings = [
        'model_provider="openai"',
        'approval_policy="never"',
        'web_search="disabled"',
        f"mcp_servers.{SERVER}.enabled=true",
        f"mcp_servers.{SERVER}.command={json.dumps(command)}",
        f"mcp_servers.{SERVER}.args={json.dumps(args)}",
        f'mcp_servers.{SERVER}.default_tools_approval_mode="approve"',
    ]
    trial_options = flags + [arg for setting in settings for arg in ("-c", setting)]
    probe_options = list(trial_options)
    for entry in servers:
        if not isinstance(entry, dict) or not isinstance(entry.get("name"), str):
            raise ReadinessError("Codex returned a malformed MCP server inventory.")
        name = entry["name"]
        if name != SERVER and entry.get("enabled", True):
            if re.fullmatch(r"[A-Za-z0-9_-]+", name) is None:
                raise ReadinessError(
                    "Cannot isolate a Codex MCP server with an unsupported name."
                )
            probe_options.extend(("-c", f"mcp_servers.{name}.enabled=false"))
    # exec uses --ignore-user-config; disabled stubs would have no transport there.
    return trial_options, probe_options


class AppServer:
    def __init__(self, process):
        self.process = process
        self.request_id = 0

    async def send(self, message):
        self.process.stdin.write((json.dumps(message) + "\n").encode())
        await self.process.stdin.drain()

    async def call(self, method, params=None):
        self.request_id += 1
        request_id = self.request_id
        await self.send(
            {
                "jsonrpc": "2.0",
                "id": request_id,
                "method": method,
                "params": params or {},
            }
        )
        async with asyncio.timeout(20):
            while line := await self.process.stdout.readline():
                reply = json.loads(line)
                if "method" in reply:
                    if "id" in reply:
                        raise ReadinessError(
                            f"Codex requested an approval or input during {method}."
                        )
                    continue
                if reply.get("id") != request_id:
                    continue
                if not isinstance(reply.get("result"), dict):
                    raise ReadinessError(f"Codex app-server rejected {method}.")
                return reply["result"]
        raise ReadinessError(f"Codex app-server disconnected during {method}.")


async def verify(call, *, model, work, command, args, path, digest):
    account = (await call("account/read", {"refreshToken": False})).get("account")
    if not account:
        raise ReadinessError("The Codex CLI has no signed-in account for this eval.")

    params = {"includeHidden": False, "limit": 100}
    for _ in range(10):
        models = await call("model/list", params)
        if any(entry.get("model") == model for entry in models.get("data", [])):
            break
        cursor = models.get("nextCursor")
        if not cursor:
            raise ReadinessError(
                f"Model {model!r} is not advertised for the active Codex account."
            )
        params["cursor"] = cursor
    else:
        raise ReadinessError("Could not finish reading the active Codex model catalog.")

    config = (
        await call("config/read", {"cwd": str(work), "includeLayers": False})
    ).get("config", {})
    active = {
        name: entry
        for name, entry in config.get("mcp_servers", {}).items()
        if entry.get("enabled", True)
    }
    connector = active.get(SERVER, {})
    if (
        set(active) != {SERVER}
        or connector.get("command") != command
        or connector.get("args") != args
    ):
        raise ReadinessError(
            "The effective Codex MCP config does not match the isolated HSM connector."
        )
    if connector.get("default_tools_approval_mode") != "approve":
        raise ReadinessError(
            "The HSM eval connector is not approved for the noninteractive Codex trial."
        )

    thread = await call(
        "thread/start",
        {
            "cwd": str(work),
            "sandbox": "read-only",
            "approvalPolicy": "never",
            "ephemeral": True,
            "model": model,
            "modelProvider": "openai",
        },
    )
    result = await call(
        "mcpServer/tool/call",
        {
            "threadId": thread["thread"]["id"],
            "server": SERVER,
            "tool": PROBE,
            "arguments": {"path": path},
        },
    )
    expected = {
        "repository": "HSM",
        "status": "verified",
        "path": path,
        "sha256": digest,
    }
    if not result.get("isError"):
        for block in result.get("content", []):
            if (
                isinstance(block, dict)
                and block.get("type") == "text"
                and json.loads(block.get("text", "")) == expected
            ):
                return {
                    "ready": True,
                    "model": model,
                    "connector": SERVER,
                    "tool": PROBE,
                    "fixture": path,
                }
    raise ReadinessError(
        "The HSM eval connector did not return a verified read-only fixture result."
    )


async def _probe(executable, options, *, model, work, command, args, path, digest):
    process = await asyncio.create_subprocess_exec(
        str(executable),
        "app-server",
        *options,
        cwd=work,
        stdin=asyncio.subprocess.PIPE,
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL,
        limit=3 * 1024 * 1024,
    )
    try:
        server = AppServer(process)
        await server.call(
            "initialize",
            {
                "clientInfo": {"name": "hsm-eval-readiness", "version": "1.0"},
                "capabilities": {"experimentalApi": True},
            },
        )
        await server.send({"jsonrpc": "2.0", "method": "initialized"})
        return await verify(
            server.call,
            model=model,
            work=work,
            command=command,
            args=args,
            path=path,
            digest=digest,
        )
    finally:
        process.stdin.close()
        try:
            await asyncio.wait_for(process.wait(), 2)
        except TimeoutError:
            process.kill()
            await process.wait()


def check(executable, *, model, work, command, args, path):
    if re.fullmatch(r"[A-Za-z0-9_.:-]{1,80}", model) is None:
        raise ReadinessError("Provide a valid Codex model ID for this eval.")
    trial_options, probe_options = launch_options(executable, work, command, args)
    try:
        digest = sha256((work / path).read_bytes()).hexdigest()
        receipt = asyncio.run(
            _probe(
                executable,
                probe_options,
                model=model,
                work=work,
                command=command,
                args=args,
                path=path,
                digest=digest,
            )
        )
    except (
        OSError,
        TimeoutError,
        ValueError,
        KeyError,
        TypeError,
        AttributeError,
    ) as error:
        raise ReadinessError(
            "Could not complete the Codex catalog and connector readiness check."
        ) from error
    return trial_options, receipt
