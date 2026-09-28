"""Harbor agent that runs an APEX-Agents task on the Claude Agent SDK.

The agent runs on the HOST (inside harbor's process) and drives the local
``claude`` CLI through ``claude_agent_sdk``.  Model requests therefore use
whatever login that CLI already has on this machine (a Claude subscription)
instead of an API key, and nothing is copied into the task container.

The task's world MCP server lives on the trial's docker network at
``http://world:8000/mcp``.  The host reaches it through a compose overlay
that publishes that port on loopback (``scripts/apex-world-port-overlay.yaml``);
the ``world_url`` agent kwarg must match the overlay.

Kept from the reference ``apex_loop_truncated_tools_agent``:

* the same system prompt, the task instruction as the only user turn
* only the world's MCP tools (Claude Code built-in tools are disabled)
* tool outputs truncated to 200 lines / 32768 chars (PostToolUse hook)
* 100 agentic turns, 10 800 s wall clock
* an ATIF trajectory at ``<trial>/agent/trajectory.json`` for the grader

Usage::

    PYTHONPATH=<repo> harbor run -p <task-dir> -y -n 1 \\
      -a scripts.apex_claude_sdk_agent:ApexClaudeSdkAgent -m claude-opus-5 \\
      --ek extra_docker_compose='["<repo>/scripts/apex-world-port-overlay.yaml"]'
"""

from __future__ import annotations

import asyncio
import dataclasses
import json
import os
import time
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

from harbor.agents.base import BaseAgent
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

# Verbatim from apex_loop_truncated_tools_agent.py (_SYSTEM_PROMPTS).
SYSTEM_PROMPT = (
    "You are an agent that completes tasks independently. Use the tools and "
    "files provided to you to complete the task to the best of your ability. "
    "You should use the code_exec tool when needed, such as when calculating "
    "values. When calculating numbers, unless specified otherwise, use the "
    "exact values without rounding them.\n\nYou must attempt to execute the "
    "task. You cannot ask for help or further clarification. \n\nYou should "
    "not scattergun your answers. Scattergunning is when you provide alternate "
    "answers based on information that is not explicitly requested in the task "
    "prompt. If you do this, it will be marked wrong. Please note, providing "
    "answers to legitimately different cases that are explicitly requested by "
    "the prompt is NOT scattergunning. Please respond to all parts of the "
    "task, but commit to answers instead of hedging.\n\nYou do not have access "
    "to the internet. Do not try to look up the answer through requests, "
    "beautifulsoup, or any other packages.\n\nFor every tool except the "
    "code_exec tool, you may assume that all relevant files are located under "
    "the root path /. For the code_exec tool, however, you must explicitly use "
    "/filesystem/ as the root path to locate all relevant files."
)

DEFAULT_WORLD_URL = "http://127.0.0.1:18000/mcp"
AGENT_NAME = "apex_claude_sdk_agent"


def truncate_output(content: str, max_lines: int = 200, max_chars: int = 32768) -> str:
    """Port of the reference runner's ``_truncate_output``: cut at whichever
    limit is hit first and say how much was hidden."""
    if not content:
        return content
    lines = content.split("\n")
    total_lines = len(lines)
    if total_lines > max_lines:
        truncated = "\n".join(lines[:max_lines])
        if len(truncated) > max_chars:
            truncated = truncated[:max_chars]
            hidden_lines = total_lines - (truncated.count("\n") + 1)
        else:
            hidden_lines = total_lines - max_lines
        return truncated + f"\n... (truncated {hidden_lines} lines) ..."
    if len(content) > max_chars:
        truncated = content[:max_chars]
        hidden_lines = total_lines - (truncated.count("\n") + 1)
        if hidden_lines > 0:
            suffix = f"\n... (truncated {hidden_lines} lines) ..."
        else:
            suffix = f"\n... (truncated {len(content) - len(truncated)} chars) ..."
        return truncated + suffix
    return content


def _text_of(content: Any) -> str:
    """Flatten MCP/SDK content (str or content parts) to text."""
    if content is None:
        return ""
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        parts = []
        for part in content:
            if isinstance(part, dict):
                if part.get("type") == "text":
                    parts.append(str(part.get("text", "")))
                else:
                    parts.append(json.dumps(part, ensure_ascii=False))
            else:
                parts.append(str(part))
        return "\n".join(parts)
    return str(content)


def _jsonable(obj: Any) -> Any:
    if dataclasses.is_dataclass(obj) and not isinstance(obj, type):
        return {"_type": type(obj).__name__, **{k: _jsonable(v) for k, v in vars(obj).items()}}
    if isinstance(obj, dict):
        return {k: _jsonable(v) for k, v in obj.items()}
    if isinstance(obj, (list, tuple)):
        return [_jsonable(v) for v in obj]
    if isinstance(obj, (str, int, float, bool)) or obj is None:
        return obj
    return str(obj)


class ApexClaudeSdkAgent(BaseAgent):
    SUPPORTS_ATIF: bool = True

    def __init__(
        self,
        logs_dir: Path,
        model_name: str | None = None,
        logger=None,
        mcp_servers=None,
        skills_dir: str | None = None,
        *args,
        world_url: str = DEFAULT_WORLD_URL,
        max_turns: int = 100,
        agent_timeout_sec: int = 10800,
        max_output_lines: int = 200,
        max_output_chars: int = 32768,
        effort: str | None = None,
        cli_path: str | None = None,
        world_ready_timeout_sec: int = 600,
        mcp_timeout_ms: int = 600_000,
        mcp_tool_timeout_ms: int = 300_000,
        max_budget_usd: float | None = None,
        **kwargs,
    ):
        super().__init__(logs_dir, model_name, logger, mcp_servers, skills_dir, *args, **kwargs)
        self.world_url = world_url
        self.max_turns = int(max_turns)
        self.agent_timeout_sec = int(agent_timeout_sec)
        self.max_output_lines = int(max_output_lines)
        self.max_output_chars = int(max_output_chars)
        self.effort = effort
        self.cli_path = cli_path
        self.world_ready_timeout_sec = int(world_ready_timeout_sec)
        self.mcp_timeout_ms = int(mcp_timeout_ms)
        self.mcp_tool_timeout_ms = int(mcp_tool_timeout_ms)
        # Runaway guard only (SDK cost estimate; the subscription is not billed
        # per token): None keeps the reference's turn limit as the sole bound.
        self.max_budget_usd = float(max_budget_usd) if max_budget_usd is not None else None
        # Keep the task's server name so tool names stay mcp__<name>__<tool>.
        names = [server.name for server in self.mcp_servers]
        self._world_name = names[0] if names else "world"

    @staticmethod
    def name() -> str:
        return AGENT_NAME

    def version(self) -> str | None:
        try:
            from importlib.metadata import version

            return version("claude-agent-sdk")
        except Exception:
            return None

    async def setup(self, environment: BaseEnvironment) -> None:
        # Nothing to provision in the task container: the agent runs on the host.
        self.logger.info(
            f"[apex-sdk] world MCP via {self.world_url} (task server "
            f"{self._world_name!r}); model={self.model_name!r}"
        )

    # -- world readiness -----------------------------------------------------

    def _probe_world(self) -> bool:
        body = json.dumps({
            "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {},
                       "clientInfo": {"name": AGENT_NAME, "version": "0"}},
        }).encode()
        req = urllib.request.Request(
            self.world_url, data=body, method="POST",
            headers={"Content-Type": "application/json",
                     "Accept": "application/json, text/event-stream"},
        )
        try:
            with urllib.request.urlopen(req, timeout=15) as resp:
                resp.read(1)
            return True
        except urllib.error.HTTPError:
            return True  # the server answered: it is up
        except Exception:
            return False

    async def _wait_for_world(self) -> None:
        deadline = time.monotonic() + self.world_ready_timeout_sec
        while True:
            if await asyncio.to_thread(self._probe_world):
                return
            if time.monotonic() > deadline:
                raise RuntimeError(
                    f"world MCP server not reachable at {self.world_url} after "
                    f"{self.world_ready_timeout_sec}s (is the port overlay applied?)"
                )
            await asyncio.sleep(5)

    # -- host environment ----------------------------------------------------

    def _scrub_process_env(self) -> None:
        """The spawned ``claude`` inherits harbor's environment.  Drop the
        blank ``KEY=`` entries a copied ``.env.example`` loads (a blank
        ``ANTHROPIC_API_KEY`` would shadow the subscription login) and the
        per-session variables an outer Claude Code session exports, which
        would otherwise mark the benchmark run as a child of that session."""
        dropped = []
        for key in list(os.environ):
            value = os.environ[key]
            blank = (key.startswith(("ANTHROPIC_", "CLAUDE_")) and value == "")
            session = key in {"CLAUDECODE", "CLAUDE_PID", "CLAUDE_EFFORT"} or (
                key.startswith("CLAUDE_CODE_") and key != "CLAUDE_CODE_OAUTH_TOKEN"
            )
            if blank or session:
                dropped.append(key)
                del os.environ[key]
        if dropped:
            self.logger.info(f"[apex-sdk] dropped inherited env: {sorted(dropped)}")

    # -- truncation hook -----------------------------------------------------

    def _truncate_response(self, response: Any) -> Any:
        """Return a truncated copy of an MCP tool response, or None if unchanged."""
        if isinstance(response, str):
            new = truncate_output(response, self.max_output_lines, self.max_output_chars)
            return new if new != response else None
        if isinstance(response, list):
            changed = False
            out = []
            for part in response:
                if isinstance(part, dict) and part.get("type") == "text":
                    text = str(part.get("text", ""))
                    new = truncate_output(text, self.max_output_lines, self.max_output_chars)
                    changed = changed or new != text
                    out.append({**part, "text": new})
                else:
                    out.append(part)
            return out if changed else None
        if isinstance(response, dict) and isinstance(response.get("content"), list):
            new = self._truncate_response(response["content"])
            return {**response, "content": new} if new is not None else None
        return None

    # -- run ------------------------------------------------------------------

    async def run(
        self, instruction: str, environment: BaseEnvironment, context: AgentContext
    ) -> None:
        from claude_agent_sdk import (
            AssistantMessage, ClaudeAgentOptions, HookMatcher, ResultMessage,
            SystemMessage, TextBlock, ThinkingBlock, ToolResultBlock,
            ToolUseBlock, UserMessage, query,
        )

        started = time.monotonic()
        self._scrub_process_env()
        await self._wait_for_world()

        cwd = self.logs_dir / "cwd"
        cwd.mkdir(parents=True, exist_ok=True)
        model = (self.model_name or "claude-opus-5").split("/", 1)[-1]
        prefix = f"mcp__{self._world_name}__"
        stderr_log = (self.logs_dir / "claude-stderr.log").open("a")
        events_log = (self.logs_dir / "sdk-messages.jsonl").open("a")

        async def truncate_hook(input_data, tool_use_id, _ctx):
            new = self._truncate_response(input_data.get("tool_response"))
            if new is None:
                return {}
            return {"hookSpecificOutput": {"hookEventName": "PostToolUse",
                                           "updatedMCPToolOutput": new}}

        options = ClaudeAgentOptions(
            model=model,
            system_prompt=SYSTEM_PROMPT,
            mcp_servers={self._world_name: {"type": "http", "url": self.world_url}},
            strict_mcp_config=True,     # ignore every other MCP config on this machine
            tools=[],                   # no Claude Code built-ins: the world is the whole tool surface
            allowed_tools=[f"{prefix}*"],
            permission_mode="bypassPermissions",
            max_turns=self.max_turns,
            max_budget_usd=self.max_budget_usd,
            setting_sources=[],         # no ~/.claude / project settings, skills or hooks
            cwd=str(cwd),
            cli_path=self.cli_path,
            effort=self.effort,
            env={
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                # Claude Code gives an MCP server 30 s (MCP_TIMEOUT) to answer
                # tools/list; the emulated world gateway needs longer, and a
                # timed-out list leaves the model with NO tools (it then
                # hallucinates tool calls as text).
                "MCP_TIMEOUT": str(self.mcp_timeout_ms),
                "MCP_TOOL_TIMEOUT": str(self.mcp_tool_timeout_ms),
                # Keep every world tool in context instead of deferring them
                # behind ToolSearch, which tools=[] removes.
                "ENABLE_TOOL_SEARCH": "false",
            },
            hooks={"PostToolUse": [HookMatcher(matcher=f"{prefix}.*", hooks=[truncate_hook])]},
            stderr=lambda line: stderr_log.write(line + "\n"),
            max_buffer_size=64 * 1024 * 1024,
        )

        steps: list[dict[str, Any]] = [
            {"step_id": 1, "source": "system", "message": SYSTEM_PROMPT},
            {"step_id": 2, "source": "user", "message": instruction},
        ]
        last_agent_step: dict[str, Any] | None = None
        result: ResultMessage | None = None
        status = "running"
        failure: BaseException | None = None

        try:
            async with asyncio.timeout(self.agent_timeout_sec):
                async for msg in query(prompt=instruction, options=options):
                    events_log.write(json.dumps(_jsonable(msg), ensure_ascii=False, default=str) + "\n")
                    events_log.flush()
                    if isinstance(msg, SystemMessage):
                        if msg.subtype == "init":
                            (self.logs_dir / "sdk-init.json").write_text(
                                json.dumps(msg.data, indent=2, default=str))
                            self.logger.info(
                                f"[apex-sdk] init: model={msg.data.get('model')} "
                                f"tools={msg.data.get('tools')} mcp={msg.data.get('mcp_servers')}")
                        continue
                    if isinstance(msg, AssistantMessage):
                        texts, calls, thoughts = [], [], []
                        for block in msg.content:
                            if isinstance(block, TextBlock):
                                texts.append(block.text)
                            elif isinstance(block, ToolUseBlock):
                                name = block.name
                                calls.append({
                                    "tool_call_id": block.id,
                                    "function_name": name[len(prefix):] if name.startswith(prefix) else name,
                                    "arguments": block.input,
                                })
                            elif isinstance(block, ThinkingBlock) and block.thinking:
                                thoughts.append(block.thinking)
                        step: dict[str, Any] = {
                            "step_id": len(steps) + 1, "source": "agent",
                            "message": "\n".join(texts),
                        }
                        if calls:
                            step["tool_calls"] = calls
                        if thoughts:
                            step["reasoning_content"] = "\n\n".join(thoughts)
                        if msg.usage:
                            u = msg.usage
                            step["metrics"] = {
                                "prompt_tokens": u.get("input_tokens"),
                                "completion_tokens": u.get("output_tokens"),
                                "cached_tokens": u.get("cache_read_input_tokens"),
                                "extra": {"cache_creation_tokens": u.get("cache_creation_input_tokens")},
                            }
                        if msg.error:
                            step["extra"] = {"api_error": msg.error}
                            self.logger.warning(f"[apex-sdk] assistant error: {msg.error}")
                        steps.append(step)
                        last_agent_step = step
                        continue
                    if isinstance(msg, UserMessage) and isinstance(msg.content, list):
                        results = [
                            {"source_call_id": b.tool_use_id, "content": _text_of(b.content),
                             **({"extra": {"is_error": True}} if b.is_error else {})}
                            for b in msg.content if isinstance(b, ToolResultBlock)
                        ]
                        if results and last_agent_step is not None:
                            last_agent_step.setdefault("observation", {"results": []})["results"].extend(results)
                        continue
                    if isinstance(msg, ResultMessage):
                        result = msg
            status = (result.subtype if result else "no_result")
        except TimeoutError as exc:
            status, failure = "timeout", exc
        except asyncio.CancelledError:
            status = "cancelled"
            raise
        except Exception as exc:  # the trajectory is still written before this surfaces
            status, failure = "error", exc
        finally:
            stderr_log.close()
            events_log.close()
            elapsed = time.monotonic() - started
            usage = (result.usage if result else None) or {}
            total_in = int(usage.get("input_tokens") or 0)
            cache_read = int(usage.get("cache_read_input_tokens") or 0)
            cache_create = int(usage.get("cache_creation_input_tokens") or 0)
            total_out = int(usage.get("output_tokens") or 0)
            trajectory = {
                "schema_version": "ATIF-v1.5",
                "session_id": (result.session_id if result else None) or self.session_id or AGENT_NAME,
                "agent": {"name": AGENT_NAME, "version": self.version() or "unknown",
                          "model_name": model},
                "steps": steps,
                "final_metrics": {
                    "total_prompt_tokens": total_in + cache_read + cache_create,
                    "total_completion_tokens": total_out,
                    "total_cached_tokens": cache_read,
                    "total_cost_usd": result.total_cost_usd if result else None,
                    "total_steps": len(steps),
                },
                "extra": {
                    "native_status": status,
                    "time_elapsed_sec": elapsed,
                    "auth": "claude-subscription (local claude login)",
                    "world_url": self.world_url,
                    "num_turns": result.num_turns if result else None,
                    "result_is_error": result.is_error if result else None,
                    "result_errors": result.errors if result else None,
                    "failure": repr(failure) if failure else None,
                },
            }
            (self.logs_dir / "trajectory.json").write_text(
                json.dumps(trajectory, indent=2, ensure_ascii=False))
            context.n_input_tokens = total_in + cache_read + cache_create
            context.n_cache_tokens = cache_read
            context.n_output_tokens = total_out
            context.cost_usd = result.total_cost_usd if result else None
            context.metadata = {
                "status": status, "num_turns": result.num_turns if result else None,
                "time_elapsed_sec": elapsed,
                "final_answer": (result.result if result else None),
            }

        if failure is not None:
            raise RuntimeError(f"[apex-sdk] agent {status}: {failure!r}") from failure
        if result is None:
            raise RuntimeError("[apex-sdk] query ended without a ResultMessage")
        if result.is_error and result.subtype not in ("error_max_turns", "error_max_budget_usd"):
            raise RuntimeError(
                f"[apex-sdk] claude ended with {result.subtype}: {result.errors or result.result}")
        self.logger.info(
            f"[apex-sdk] done: {result.subtype} turns={result.num_turns} "
            f"cost_est=${result.total_cost_usd} elapsed={elapsed:.0f}s")
