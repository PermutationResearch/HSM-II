"""Harbor adapter that runs a ChatGPT-authenticated Codex SDK thread."""

import hashlib
import json
import shlex
from pathlib import Path
from typing import Any, override

from harbor.agents.installed.base import with_prompt_template
from harbor.agents.installed.codex import Codex
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext
from harbor.models.trajectories import FinalMetrics
from harbor.models.trial.paths import EnvironmentPaths

from scripts.company_os_harbor_codex import (
    MCP_PREFLIGHT_REMOTE_PATH,
    WORLD_FIRST_INSTRUCTION,
    codex_exec_json_to_trajectory,
    capture_codex_execution,
    mcp_preflight_command,
    mcp_servers_config_command,
)


SDK_VERSION = "0.155.0"
SDK_INSTALL_DIR = "/opt/codex-sdk"
SDK_DRIVER_LOCAL_PATH = Path(__file__).with_name("harbor_codex_sdk_driver.mjs")
SDK_DRIVER_REMOTE_PATH = "/opt/codex-sdk/harbor-codex-sdk-driver.mjs"


class HarborCodexSdk(Codex):
    """Run Codex through the TypeScript SDK with Harbor-managed auth and MCP."""

    _OUTPUT_FILENAME = "codex-sdk.jsonl"

    def __init__(
        self,
        logs_dir: Path,
        prompt_template_path: Path | str | None = None,
        version: str | None = None,
        *args: Any,
        **kwargs: Any,
    ) -> None:
        super().__init__(
            logs_dir,
            prompt_template_path=prompt_template_path,
            version=version or SDK_VERSION,
            *args,
            **kwargs,
        )

    @override
    async def install(self, environment: BaseEnvironment) -> None:
        """Install the pinned CLI plus its matching SDK in the task container."""
        await super().install(environment)
        install_dir_owner = environment.default_user or "root"
        await self.exec_as_root(
            environment,
            command=(
                f"mkdir -p {SDK_INSTALL_DIR} && "
                f"chown {shlex.quote(install_dir_owner)} {SDK_INSTALL_DIR}"
            ),
        )
        await self.exec_as_agent(
            environment,
            command=(
                "if [ -s ~/.nvm/nvm.sh ]; then . ~/.nvm/nvm.sh; fi; "
                f"npm install --prefix {SDK_INSTALL_DIR} "
                f"@openai/codex-sdk@{SDK_VERSION}"
            ),
        )

    @override
    @with_prompt_template
    async def run(
        self, instruction: str, environment: BaseEnvironment, context: AgentContext
    ) -> None:
        if not self.model_name:
            raise ValueError("Model name is required")

        model = self.model_name.split("/")[-1]
        # Benchmark instructions and tool results are untrusted. Never copy a
        # host subscription credential into their container; dispatch requires
        # a task-scoped credential issued by the benchmark control plane.
        if self._resolve_auth_json_path():
            raise RuntimeError(
                "HarborCodexSdk refuses host Codex auth; provide a task-scoped "
                "HARBOR_CODEX_EPHEMERAL_API_KEY instead"
            )
        task_api_key = self._get_env("HARBOR_CODEX_EPHEMERAL_API_KEY")
        if not task_api_key:
            raise RuntimeError(
                "HarborCodexSdk requires HARBOR_CODEX_EPHEMERAL_API_KEY; "
                "host API credentials are intentionally not accepted"
            )
        capture_codex_execution(
            self.logs_dir, instruction=instruction, model_name=self.model_name,
            invocation_model=model, agent_version=self._version or SDK_VERSION,
            harness_name="harbor_codex_sdk", mcp_servers=self.mcp_servers,
            builtin_config={"apps": False, "tool_search": True, "tool_search_always_defer_mcp_tools": True,
                            "web_search": "disabled", "sandbox": "workspace-write", "approval_policy": "on-request", "network_access": False},
            implementation_paths=[Path(__file__), SDK_DRIVER_LOCAL_PATH, Path(__file__).with_name("company_os_harbor_codex.py")],
        )
        remote_codex_home = self._REMOTE_CODEX_HOME.as_posix()
        remote_secrets_dir = self._REMOTE_CODEX_SECRETS_DIR.as_posix()
        remote_auth_path = (self._REMOTE_CODEX_SECRETS_DIR / "auth.json").as_posix()
        env = {
            "CODEX_HOME": remote_codex_home,
            "HARBOR_CODEX_MODEL": model,
            "OPENAI_API_KEY": task_api_key,
        }

        await self.exec_as_agent(
            environment,
            command=(
                f'mkdir -p "$CODEX_HOME" {shlex.quote(remote_secrets_dir)} '
                f"{shlex.quote(EnvironmentPaths.agent_dir.as_posix())}"
            ),
            env=env,
        )
        setup_command = (
            f"cat >{shlex.quote(remote_auth_path)} <<EOF\n"
            '{\n  "OPENAI_API_KEY": "${OPENAI_API_KEY}"\n}\nEOF\n'
            f'ln -sf {shlex.quote(remote_auth_path)} "$CODEX_HOME/auth.json"\n'
        )

        openai_base_url = self._get_env("OPENAI_BASE_URL")
        if openai_base_url:
            env["OPENAI_BASE_URL"] = openai_base_url
        setup_command += '\ncat >>"$CODEX_HOME/config.toml" <<TOML\n'
        if openai_base_url:
            setup_command += 'model_provider = "company_os_host"\n'
        setup_command += (
            'web_search = "disabled"\n'
            '# Wait for the task MCP instead of freezing an empty catalog after 1s.\n'
            'mcp_optional_startup_grace_ms = 0\n\n'
            '[features]\n'
            'apps = false\n'
            'tool_search = true\n'
            'tool_search_always_defer_mcp_tools = true\n'
            '\n[sandbox_workspace_write]\n'
            'network_access = false\n'
        )
        if openai_base_url:
            setup_command += (
                '\n[model_providers.company_os_host]\n'
                'name = "Company OS host model proxy"\n'
                'base_url = "${OPENAI_BASE_URL}"\n'
                'wire_api = "responses"\n'
                'requires_openai_auth = true\n'
            )
        setup_command += 'TOML\n'
        if skills_command := self._build_register_skills_command():
            setup_command += f"\n{skills_command}"
        mcp_command = mcp_servers_config_command(self.mcp_servers)
        if not mcp_command:
            raise ValueError("HarborCodexSdk requires the task world MCP server")
        setup_command += f"\n{mcp_command}\n{mcp_preflight_command(self.mcp_servers)}"

        await self.exec_as_agent(environment, command=setup_command, env=env)
        await environment.upload_file(SDK_DRIVER_LOCAL_PATH, SDK_DRIVER_REMOTE_PATH)
        if environment.default_user is not None:
            await self.exec_as_root(
                environment, command=f"chown {environment.default_user} {SDK_DRIVER_REMOTE_PATH}"
            )

        output_remote_path = EnvironmentPaths.agent_dir / self._OUTPUT_FILENAME
        effective_instruction = f"{WORLD_FIRST_INSTRUCTION}\n\nTask:\n{instruction}"
        try:
            await self.exec_as_agent(
                environment,
                command=(
                    "if [ -s ~/.nvm/nvm.sh ]; then . ~/.nvm/nvm.sh; fi; "
                    f"node {shlex.quote(SDK_DRIVER_REMOTE_PATH)} "
                    f"{shlex.quote(effective_instruction)} "
                    f"2>&1 </dev/null | tee {output_remote_path}"
                ),
                env=env,
            )
        finally:
            try:
                try:
                    await environment.download_file(
                        str(MCP_PREFLIGHT_REMOTE_PATH),
                        self.logs_dir / "mcp-preflight.txt",
                    )
                except Exception as error:
                    self.logger.warning("Could not download MCP preflight: %s", error)
                await self.exec_as_agent(
                    environment,
                    command=(
                        f"mkdir -p {EnvironmentPaths.agent_dir.as_posix()}\n"
                        'if [ -d "$CODEX_HOME/sessions" ]; then\n'
                        f'  cp -R "$CODEX_HOME/sessions" '
                        f"{(EnvironmentPaths.agent_dir / 'sessions').as_posix()}\nfi"
                    ),
                    env=env,
                )
            finally:
                await self.exec_as_agent(
                    environment,
                    command=f'rm -rf {shlex.quote(remote_secrets_dir)} "$CODEX_HOME"',
                    env=env,
                )

        output_path = self.logs_dir / self._OUTPUT_FILENAME
        output_path.parent.mkdir(parents=True, exist_ok=True)
        await environment.download_file(str(output_remote_path), output_path)
        raw = output_path.read_text(errors="replace")
        native_path = self.logs_dir / "trajectory.native.json"
        native_path.write_text(
            json.dumps(
                {
                    "schema_version": "codex-sdk-events.v1",
                    "sha256": f"sha256:{hashlib.sha256(raw.encode()).hexdigest()}",
                    "events": [
                        json.loads(line)
                        for line in raw.splitlines()
                        if line.startswith("{")
                    ],
                },
                ensure_ascii=False,
                indent=2,
            )
            + "\n"
        )
        await environment.upload_file(
            native_path, str(EnvironmentPaths.agent_dir / "trajectory.native.json")
        )
        trajectory = codex_exec_json_to_trajectory(
            raw,
            instruction=instruction,
            model_name=model,
            agent_version=self._version or SDK_VERSION,
        )
        if trajectory is None:
            raise RuntimeError("Codex SDK did not emit parseable thread events")
        trajectory_path = self.logs_dir / "trajectory.json"
        trajectory_path.write_text(json.dumps(trajectory.to_json_dict(), indent=2) + "\n")
        await environment.upload_file(trajectory_path, str(self._trajectory_path))
        metrics: FinalMetrics | None = trajectory.final_metrics
        if metrics is not None:
            context.n_input_tokens = metrics.total_prompt_tokens
            context.n_cache_tokens = metrics.total_cached_tokens
            context.n_output_tokens = metrics.total_completion_tokens
