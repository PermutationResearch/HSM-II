"""Harbor Codex adapter for a host-routed Company OS model provider."""

import hashlib
import json
import shlex
import tomllib
from pathlib import Path
from typing import Any

from harbor.agents.installed.codex import Codex
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext
from harbor.models.task.config import MCPServerConfig
from harbor.models.task.config import TaskConfig as HarborTaskConfig
from harbor.models.trial.config import TrialConfig
from harbor.models.trajectories import (
    Agent,
    FinalMetrics,
    Observation,
    ObservationResult,
    Step,
    ToolCall,
    Trajectory,
)
from harbor.models.trial.paths import EnvironmentPaths
from harbor.utils.trajectory_utils import format_trajectory_json


WORLD_MCP_NAME = "world"
WORLD_MCP_URL = "http://world:8000/mcp"
MCP_PREFLIGHT_REMOTE_PATH = EnvironmentPaths.agent_dir / "mcp-preflight.txt"
WORLD_FIRST_INSTRUCTION = (
    "Evaluation control: this is a business-world task. Before taking any other "
    "action, call tool_search and discover the registered world MCP tools. Then "
    "call the relevant mcp__world__ tool(s) and use their returned data. Do not "
    "search the local filesystem, use public web search, or use personal apps as "
    "a substitute for the world MCP. For this benchmark, do not call the world "
    "code_execution_server or local command_execution: the emulated runtime does "
    "not permit their namespace sandbox. Use the filesystem and spreadsheet MCP "
    "tools for authoritative data and do any small arithmetic in reasoning."
)


def capture_codex_execution(
    logs_dir: Path, *, instruction: str, model_name: str, invocation_model: str,
    agent_version: str, harness_name: str, mcp_servers: list[MCPServerConfig],
    builtin_config: dict[str, Any], implementation_paths: list[Path],
) -> Path:
    """Freeze secret-free, configured execution inputs before the model runs.

    This records the actual Harbor task/trial configuration and the settings
    passed to Codex. It does not claim that Codex exports its complete internal
    tool schema or that a model proxy independently attests its routed model.
    Reusing a trial directory cannot rewrite its first captured inputs.
    """
    capture_path = logs_dir / "execution-capture.json"
    if capture_path.exists():
        raise FileExistsError(f"execution inputs already frozen: {capture_path}")
    trial = TrialConfig.model_validate_json((logs_dir.parent / "config.json").read_text())
    task_root = Path(trial.task.path)
    task_raw = (task_root / "task.toml").read_bytes()
    task = HarborTaskConfig.model_validate(tomllib.loads(task_raw.decode()))
    task_id = task.metadata.get("task_id")
    if not isinstance(task_id, str) or not task_id.strip():
        raise ValueError("APEX execution capture requires task metadata.task_id")
    if trial.agent.model_name != model_name:
        raise ValueError("Harbor trial model differs from the invoked adapter model")
    base_timeout = trial.agent.override_timeout_sec or task.agent.timeout_sec
    multiplier = trial.agent_timeout_multiplier if trial.agent_timeout_multiplier is not None else trial.timeout_multiplier
    timeout = min(base_timeout, trial.agent.max_timeout_sec or float("inf")) * multiplier if base_timeout is not None else None
    environment = trial.environment
    budget = {
        "agent_timeout_sec": timeout,
        "timeout_source": "harbor_resolved" if timeout is not None else "harbor_unbounded",
        "cpus": environment.override_cpus or task.environment.cpus,
        "memory_mb": environment.override_memory_mb or task.environment.memory_mb,
        "storage_mb": environment.override_storage_mb or task.environment.storage_mb,
    }
    # Endpoints/commands can contain credentials: retain only hashes, never
    # environment values, header values, or raw connection strings.
    servers = [{
        "name": server.name, "transport": server.transport,
        "connection_sha256": hashlib.sha256(json.dumps({"url": server.url, "command": server.command, "args": server.args}, sort_keys=True).encode()).hexdigest(),
    } for server in mcp_servers]
    prompt = instruction.encode("utf-8")
    capture = {
        "schema": "hsm.apex.execution_capture.v1", "capture_source": "harbor_codex_runner",
        "task_id": task_id, "task_content_sha256": hashlib.sha256(prompt).hexdigest(),
        "task_config_sha256": hashlib.sha256(task_raw).hexdigest(),
        "model": model_name, "invocation_model": invocation_model,
        "model_evidence": "configured_and_trajectory",
        "harness": {"name": harness_name, "version": agent_version,
                    "implementation_sha256": {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in implementation_paths},
                    "instruction_prefix_sha256": hashlib.sha256(WORLD_FIRST_INSTRUCTION.encode()).hexdigest()},
        "budget": budget,
        "tool_exposure": {"schema": "hsm.apex.configured_tools.v1", "mcp_servers": sorted(servers, key=lambda server: server["name"]),
                          "builtin_config": builtin_config, "builtin_schema_evidence": "not_exported_by_codex"},
    }
    logs_dir.mkdir(parents=True, exist_ok=True)
    # Exclusive creates deliberately fail on retries that reuse mutable logs.
    with (logs_dir / "task.txt").open("xb") as task_file:
        task_file.write(prompt)
    with capture_path.open("x", encoding="utf-8") as capture_file:
        json.dump(capture, capture_file, indent=2, sort_keys=True, allow_nan=False)
        capture_file.write("\n")
    return capture_path


def mcp_servers_config_command(mcp_servers: list[MCPServerConfig]) -> str:
    """Render Harbor MCP servers with timeouts suitable for the APEX world."""
    if not mcp_servers:
        return ""
    lines: list[str] = []
    for server in mcp_servers:
        lines.append(f"[mcp_servers.{server.name}]")
        if server.transport == "stdio":
            command = shlex.join([server.command or "", *server.args])
            lines.append(f'command = "{command}"')
        else:
            lines.append(f'url = "{server.url}"')
        lines.extend(
            [
                "required = true",
                # Non-interactive Codex runs cannot answer MCP approval prompts.
                # "approve" is the Codex MCP enum value that auto-approves the
                # registered world tools; "auto" is not a valid value.
                "default_tools_approval_mode = \"approve\"",
                # The APEX world is AMD64 under QEMU; its tools/list handshake
                # can take several minutes even after the gateway is healthy.
                "startup_timeout_sec = 900",
                "tool_timeout_sec = 600",
                "",
            ]
        )
    return f'echo {shlex.quote("\n".join(lines))} >> "$CODEX_HOME/config.toml"'


def _world_server(mcp_servers: list[MCPServerConfig]) -> MCPServerConfig:
    """Require the APEX task's world MCP server before starting Codex."""
    world_servers = [server for server in mcp_servers if server.name == WORLD_MCP_NAME]
    if len(world_servers) != 1:
        raise ValueError(
            "CompanyOSHostCodex requires exactly one task MCP server named "
            f"{WORLD_MCP_NAME!r}"
        )
    server = world_servers[0]
    if server.transport != "streamable-http" or server.url != WORLD_MCP_URL:
        raise ValueError(
            "CompanyOSHostCodex requires world MCP at "
            f"{WORLD_MCP_URL!r} via streamable-http"
        )
    return server


def mcp_preflight_command(mcp_servers: list[MCPServerConfig]) -> str:
    """Verify the rendered world config and capture Codex's MCP registration."""
    _world_server(mcp_servers)
    remote_path = shlex.quote(MCP_PREFLIGHT_REMOTE_PATH.as_posix())
    return f'''set -euo pipefail
test -f "$CODEX_HOME/config.toml"
grep -Fq '[mcp_servers.world]' "$CODEX_HOME/config.toml"
grep -Fq 'url = "{WORLD_MCP_URL}"' "$CODEX_HOME/config.toml"
mkdir -p "$(dirname {remote_path})"
if [ -s ~/.nvm/nvm.sh ]; then . ~/.nvm/nvm.sh; fi
{{
  echo '--- codex features ---'
  codex features list || true
  echo '--- codex mcp list --json ---'
  codex mcp list --json
}} >{remote_path} 2>&1
grep -Fq 'world' {remote_path}
'''


def _json_text(value: Any) -> str:
    if isinstance(value, str):
        return value
    return json.dumps(value, ensure_ascii=False)


def _parse_json_argument(value: Any) -> dict[str, Any]:
    if isinstance(value, dict):
        return value
    if isinstance(value, str):
        try:
            parsed = json.loads(value)
        except json.JSONDecodeError:
            return {"input": value}
        if isinstance(parsed, dict):
            return parsed
        return {"value": parsed}
    if value is None:
        return {}
    return {"value": value}


def _parse_codex_events(raw: str) -> list[dict[str, Any]]:
    events: list[dict[str, Any]] = []
    for line in raw.splitlines():
        try:
            event = json.loads(line)
        except json.JSONDecodeError:
            continue
        if isinstance(event, dict):
            events.append(event)
    return events


def codex_exec_json_to_trajectory(
    raw: str,
    *,
    instruction: str,
    model_name: str,
    agent_version: str,
    mcp_preflight: dict[str, Any] | None = None,
) -> Trajectory | None:
    """Convert the line-oriented ``codex exec --json`` stream into ATIF."""
    events = _parse_codex_events(raw)
    if not events:
        return None

    session_id = next(
        (
            event.get("thread_id")
            for event in events
            if event.get("type") == "thread.started"
            and isinstance(event.get("thread_id"), str)
        ),
        None,
    )
    steps = [Step(step_id=1, source="user", message=instruction)]
    pending_reasoning: str | None = None
    usage: dict[str, Any] | None = None

    for event in events:
        if event.get("type") == "turn.completed":
            event_usage = event.get("usage")
            if isinstance(event_usage, dict):
                usage = event_usage
            continue
        if event.get("type") != "item.completed":
            continue
        item = event.get("item")
        if not isinstance(item, dict):
            continue
        item_type = item.get("type")
        if item_type == "reasoning":
            text = item.get("text")
            pending_reasoning = text if isinstance(text, str) else None
            continue
        if item_type == "agent_message":
            text = item.get("text")
            if isinstance(text, str) and text:
                steps.append(
                    Step(
                        step_id=len(steps) + 1,
                        source="agent",
                        message=text,
                        reasoning_content=pending_reasoning,
                        model_name=model_name,
                    )
                )
            pending_reasoning = None
            continue

        call_id = str(item.get("id") or f"item-{len(steps)}")
        tool_name: str | None = None
        arguments: dict[str, Any] = {}
        output: str | None = None
        if item_type == "mcp_tool_call":
            server = str(item.get("server") or item.get("server_name") or "unknown")
            tool = str(
                item.get("tool")
                or item.get("tool_name")
                or item.get("name")
                or "unknown"
            )
            tool_name = f"mcp__{server}__{tool}"
            arguments = _parse_json_argument(item.get("arguments", item.get("input")))
            if item.get("result") is not None:
                output = _json_text(item["result"])
            elif item.get("error") is not None:
                output = _json_text(item["error"])
        elif item_type in {"tool_search_call", "tool_search"}:
            tool_name = "tool_search"
            call_id = str(item.get("call_id") or item.get("id") or call_id)
            arguments = _parse_json_argument(
                item.get("arguments", item.get("input", item.get("query")))
            )
            if item.get("result") is not None:
                output = _json_text(item["result"])
            elif item.get("output") is not None:
                output = _json_text(item["output"])
        elif item_type == "tool_search_output":
            tool_name = "tool_search"
            call_id = str(item.get("call_id") or item.get("id") or call_id)
            arguments = _parse_json_argument(item.get("arguments", item.get("input")))
            if item.get("result") is not None:
                output = _json_text(item["result"])
            elif item.get("output") is not None:
                output = _json_text(item["output"])
            elif item.get("results") is not None:
                output = _json_text(item["results"])
            elif item.get("tools") is not None:
                output = _json_text(item["tools"])
        elif item_type in {"command_execution", "local_shell_call"}:
            tool_name = "command_execution"
            command = item.get("command") or item.get("action") or ""
            arguments = {"command": str(command)}
            if item.get("aggregated_output") is not None:
                output = str(item["aggregated_output"])
        elif item_type in {"web_search", "web_search_call"}:
            tool_name = "web_search"
            action = item.get("action")
            arguments = _parse_json_argument(action)
        if tool_name is None:
            continue

        observation = None
        if output is not None:
            observation = Observation(
                results=[ObservationResult(source_call_id=call_id, content=output)]
            )
        steps.append(
            Step(
                step_id=len(steps) + 1,
                source="agent",
                message=f"Executed {tool_name}",
                reasoning_content=pending_reasoning,
                tool_calls=[
                    ToolCall(
                        tool_call_id=call_id,
                        function_name=tool_name,
                        arguments=arguments,
                    )
                ],
                observation=observation,
                model_name=model_name,
                extra={"status": item.get("status")} if item.get("status") else None,
            )
        )
        pending_reasoning = None

    final_metrics = None
    if usage is not None:
        final_metrics = FinalMetrics(
            total_prompt_tokens=usage.get("input_tokens"),
            total_cached_tokens=usage.get("cached_input_tokens"),
            total_completion_tokens=usage.get("output_tokens"),
            total_steps=len(steps),
            extra={"reasoning_output_tokens": usage.get("reasoning_output_tokens")},
        )
    return Trajectory(
        schema_version="ATIF-v1.7",
        session_id=session_id,
        agent=Agent(
            name="codex",
            version=agent_version,
            model_name=model_name,
        ),
        steps=steps,
        final_metrics=final_metrics,
        extra={
            "source": "codex_exec_json",
            **({"mcp_preflight": mcp_preflight} if mcp_preflight is not None else {}),
        },
    )


def model_catalog_json() -> str:
    """Return Luna metadata compatible with the native Codex tool broker.

    Luna's first-party catalog is a code-mode-only model.  The tool mode and
    unified-exec shell markers are part of the model contract: omitting them
    makes a custom catalog fall back to the wrong prompt/tool exposure and can
    silently omit deferred tools such as ``tool_search`` and task MCP tools.
    These fields intentionally mirror the local Luna catalog used by the
    pinned Codex release.
    """
    efforts = ["low", "medium", "high", "xhigh", "max"]
    return json.dumps(
        {
            "models": [
                {
                    "slug": "gpt-5.6-luna",
                    "display_name": "GPT-5.6-Luna",
                    "description": "Fast and affordable agentic coding model.",
                    "base_instructions": (
                        "You are Codex, an autonomous agent. Use the available tools "
                        "to inspect the environment, complete the user's task, and return "
                        "a concise final answer. For business-world tasks, first use tool_search "
                        "to discover the registered world MCP tools, then call those world tools "
                        "to find authoritative data. Do not use public web search or the local "
                        "filesystem as substitutes for the world tools, and do not invent "
                        "missing values."
                    ),
                    "default_reasoning_level": "medium",
                    "supported_reasoning_levels": [
                        {"effort": effort, "description": effort.capitalize()}
                        for effort in efforts
                    ],
                    "shell_type": "unified_exec",
                    "visibility": "list",
                    "supported_in_api": True,
                    "priority": 8,
                    "additional_speed_tiers": ["fast"],
                    "service_tiers": [
                        {
                            "id": "priority",
                            "name": "Fast",
                            "description": "1.5x speed, increased usage",
                        }
                    ],
                    "default_service_tier": None,
                    "availability_nux": None,
                    "upgrade": None,
                    "include_skills_usage_instructions": False,
                    "include_plugin_usage_instructions": False,
                    "include_apps_usage_instructions": False,
                    "supports_reasoning_summary_parameter": True,
                    "default_reasoning_summary": "none",
                    "support_verbosity": True,
                    "default_verbosity": "low",
                    "apply_patch_tool_type": "freeform",
                    "web_search_tool_type": "text_and_image",
                    "truncation_policy": {"mode": "tokens", "limit": 10_000},
                    "supports_image_detail_original": True,
                    "context_window": 272_000,
                    "max_context_window": 872_000,
                    "effective_context_window_percent": 95,
                    "comp_hash": "3000",
                    "experimental_supported_tools": [],
                    # Codex requires these capability markers when loading a
                    # custom model catalog.  They match Luna's first-party
                    # metadata so the normal tool broker remains enabled.
                    "supports_parallel_tool_calls": True,
                    "supports_search_tool": True,
                    "use_responses_lite": True,
                    "input_modalities": ["text", "image"],
                    "tool_mode": "code_mode_only",
                    "multi_agent_version": "v1",
                }
            ]
        },
        separators=(",", ":"),
    )


def provider_config_command() -> str:
    """Return a secret-free shell command that selects the host responses API."""
    return f'''cat >"$CODEX_HOME/company_os_models.json" <<'JSON'
{model_catalog_json()}
JSON
cat >>"$CODEX_HOME/config.toml" <<TOML
model_provider = "company_os_host"
model_catalog_json = "${{CODEX_HOME}}/company_os_models.json"
web_search = "disabled"
mcp_optional_startup_grace_ms = 0

[features]
apps = false
# Keep task MCP tools behind the model-visible deferred discovery surface. The
# pinned Codex CLI changes the defaults for these flags between releases; if
# they are omitted, `codex mcp list` can show an enabled server while the model
# receives neither `tool_search` nor the deferred MCP tools.
tool_search = true
# The fail-closed preflight waits for the required world server before the
# model turn. Keep the catalog eager afterward; forcing deferred discovery
# re-lists every emulated world server on every tool turn.
tool_search_always_defer_mcp_tools = false

[model_providers.company_os_host]
name = "Company OS host model proxy"
base_url = "${{OPENAI_BASE_URL}}"
wire_api = "responses"
requires_openai_auth = true
TOML'''


class CompanyOSHostCodex(Codex):
    """Codex agent that uses Harbor's injected host proxy URL via Responses."""

    def __init__(
        self,
        logs_dir: Path,
        prompt_template_path: Path | str | None = None,
        version: str | None = None,
        *args: Any,
        **kwargs: Any,
    ) -> None:
        # Harbor otherwise installs @latest, making benchmark behavior drift.
        super().__init__(
            logs_dir,
            prompt_template_path=prompt_template_path,
            version=version or "0.155.0",
            *args,
            **kwargs,
        )

    async def exec_as_agent(
        self,
        environment: BaseEnvironment,
        command: str,
        env: dict[str, str] | None = None,
        cwd: str | None = None,
        timeout_sec: int | None = None,
    ) -> Any:
        """Keep Harbor's native unified-exec flag for the pinned Codex CLI.

        Harbor 0.7.1 emits ``--enable unified_exec``.  Codex 0.155.0
        recognizes that feature name; ``shell_command`` is not a Codex feature
        flag and causes the agent to exit before it can initialize MCP.
        Keep the hook so older runbooks/tests can validate the generated
        command, but make the compatibility rewrite an explicit no-op.
        """
        command = self._rewrite_luna_shell_flag(command)
        return await super().exec_as_agent(
            environment,
            command,
            env=env,
            cwd=cwd,
            timeout_sec=timeout_sec,
        )

    @staticmethod
    def _rewrite_luna_shell_flag(command: str) -> str:
        return command

    def _build_register_mcp_servers_command(self) -> str:
        if not self._get_env("OPENAI_BASE_URL"):
            raise ValueError("CompanyOSHostCodex requires OPENAI_BASE_URL")

        _world_server(self.mcp_servers)
        commands = [provider_config_command()]
        mcp_command = mcp_servers_config_command(self.mcp_servers)
        if not mcp_command:
            raise ValueError("CompanyOSHostCodex requires a world MCP configuration")
        commands.extend([mcp_command, mcp_preflight_command(self.mcp_servers)])
        return "\n".join(commands)

    async def _download_agent_file(
        self,
        environment: BaseEnvironment,
        remote_path: str,
        local_path: Path,
    ) -> bool:
        try:
            await environment.download_file(remote_path, local_path)
        except Exception as error:  # pragma: no cover - depends on Harbor transport
            self.logger.warning("Could not download %s: %s", remote_path, error)
            return False
        return local_path.is_file()

    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        effective_instruction = f"{WORLD_FIRST_INSTRUCTION}\n\nTask:\n{instruction}"
        try:
            await super().run(effective_instruction, environment, context)
        finally:
            await self._download_agent_file(
                environment,
                str(MCP_PREFLIGHT_REMOTE_PATH),
                self.logs_dir / "mcp-preflight.txt",
            )

        output_path = self.logs_dir / self._OUTPUT_FILENAME
        output_path.parent.mkdir(parents=True, exist_ok=True)
        if not output_path.is_file():
            await environment.download_file(
                str(EnvironmentPaths.agent_dir / self._OUTPUT_FILENAME),
                output_path,
            )
        preflight_path = self.logs_dir / "mcp-preflight.txt"
        preflight_output = preflight_path.read_text(errors="replace") if preflight_path.is_file() else ""
        preflight = {
            "status": "passed" if preflight_output else "missing",
            "sha256": (
                f"sha256:{hashlib.sha256(preflight_output.encode()).hexdigest()}"
                if preflight_output
                else None
            ),
            "output": preflight_output[:4096],
        }
        trajectory = codex_exec_json_to_trajectory(
            output_path.read_text(),
            instruction=effective_instruction,
            model_name=self.model_name or "unknown",
            agent_version=self._version or "unknown",
            mcp_preflight=preflight,
        )
        if trajectory is None:
            self.logger.warning("Codex JSON stream did not contain parseable events")
            return

        trajectory_path = self.logs_dir / "trajectory.json"
        trajectory_path.write_text(format_trajectory_json(trajectory.to_json_dict()))
        await environment.upload_file(trajectory_path, str(self._trajectory_path))

        native_path = self.logs_dir / "trajectory.native.json"
        native_path.write_text(
            json.dumps(
                {
                    "schema_version": "codex-exec-json.v1",
                    "events": _parse_codex_events(output_path.read_text()),
                },
                ensure_ascii=False,
                indent=2,
            )
            + "\n"
        )
        await environment.upload_file(
            native_path,
            str(EnvironmentPaths.agent_dir / "trajectory.native.json"),
        )

        metrics = trajectory.final_metrics
        if metrics is not None:
            context.n_input_tokens = metrics.total_prompt_tokens
            context.n_cache_tokens = metrics.total_cached_tokens
            context.n_output_tokens = metrics.total_completion_tokens
        context.metadata = {
            "trajectory_source": "codex_exec_json",
            "mcp_preflight": preflight,
        }
