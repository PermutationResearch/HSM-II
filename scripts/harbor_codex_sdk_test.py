import unittest
import json
import tempfile
from unittest import mock
from harbor.models.agent.context import AgentContext
from harbor.models.task.config import MCPServerConfig
from pathlib import Path

from scripts.harbor_codex_sdk import HarborCodexSdk, SDK_DRIVER_LOCAL_PATH, SDK_VERSION


class ExecutionCaptureTest(unittest.IsolatedAsyncioTestCase):
    async def test_real_runner_records_inputs_before_the_model_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            task = root / "task"
            task.mkdir()
            (task / "task.toml").write_text('[metadata]\ntask_id="task-1"\n[agent]\ntimeout_sec=600\n')
            trial = root / "trial"
            logs = trial / "agent"
            logs.mkdir(parents=True)
            (trial / "config.json").write_text(json.dumps({"task": {"path": str(task)}, "agent": {"model_name": "gpt-test"}}))
            adapter = HarborCodexSdk(logs, model_name="gpt-test", mcp_servers=[MCPServerConfig(name="world", transport="streamable-http", url="http://world:8000/mcp")])
            environment = mock.Mock(default_user=None)
            environment.upload_file = mock.AsyncMock()
            async def download(remote, local):
                Path(local).write_text('world registered' if 'preflight' in remote else '\n'.join(json.dumps(event) for event in [
                    {"type": "thread.started", "thread_id": "thread-1"},
                    {"type": "item.completed", "item": {"type": "agent_message", "text": "EUR 393.0"}},
                ]))
            environment.download_file = download
            captures_at_model_start = []
            async def execute(*args, command, **kwargs):
                if "node " in command:
                    captures_at_model_start.append((logs / "execution-capture.json").exists())
            with mock.patch.object(adapter, "exec_as_agent", side_effect=execute), mock.patch.object(adapter, "_resolve_auth_json_path", return_value=None), mock.patch.object(adapter, "_get_env", side_effect=lambda key: "fixture-key" if key == "HARBOR_CODEX_EPHEMERAL_API_KEY" else None):
                await adapter.run("task prompt", environment, AgentContext())
                self.assertEqual(captures_at_model_start, [True], "inputs must be frozen before execution")
                capture = json.loads((logs / "execution-capture.json").read_text())
                self.assertEqual(capture["task_id"], "task-1")
                self.assertEqual(capture["budget"]["agent_timeout_sec"], 600)
                self.assertEqual(capture["model"], "gpt-test")
                self.assertIs(capture["tool_exposure"]["builtin_config"]["tool_search_always_defer_mcp_tools"], True)
                self.assertEqual(capture["tool_exposure"]["mcp_servers"][0]["name"], "world")
                with self.assertRaises(FileExistsError):
                    await adapter.run("different prompt", environment, AgentContext())


class HarborCodexSdkTest(unittest.TestCase):
    def test_adapter_pins_the_official_sdk_release(self) -> None:
        adapter = HarborCodexSdk(Path("/tmp/logs"), model_name="gpt-5.6-terra")
        self.assertEqual(adapter._version, SDK_VERSION)

    def test_driver_uses_streamed_sdk_events_with_workspace_sandboxing(self) -> None:
        driver = SDK_DRIVER_LOCAL_PATH.read_text()
        self.assertIn('import { Codex } from "/opt/codex-sdk/node_modules/@openai/codex-sdk/dist/index.js"', driver)
        self.assertNotIn('codexPathOverride: "codex"', driver)
        self.assertIn("baseUrl: process.env.OPENAI_BASE_URL", driver)
        self.assertIn("workingDirectory: process.cwd()", driver)
        self.assertNotIn('workingDirectory: "/app"', driver)
        self.assertIn("thread.runStreamed(instruction)", driver)
        self.assertIn('webSearchMode: "disabled"', driver)
        self.assertIn('sandboxMode: "workspace-write"', driver)
        self.assertIn('approvalPolicy: "on-request"', driver)
        self.assertNotIn('sandboxMode: "danger-full-access"', driver)
        self.assertNotIn('approvalPolicy: "never"', driver)

    def test_install_owns_the_sdk_directory_with_the_agent_user(self) -> None:
        source = Path(__file__).with_name("harbor_codex_sdk.py").read_text()
        self.assertIn("install_dir_owner = environment.default_user or \"root\"", source)
        self.assertIn("chown {shlex.quote(install_dir_owner)} {SDK_INSTALL_DIR}", source)

    def test_company_os_proxy_uses_a_custom_responses_provider(self) -> None:
        source = Path(__file__).with_name("harbor_codex_sdk.py").read_text()
        self.assertIn('model_provider = "company_os_host"', source)
        self.assertIn('[model_providers.company_os_host]', source)
        self.assertIn('base_url = "${OPENAI_BASE_URL}"', source)
        self.assertIn('wire_api = "responses"', source)
        self.assertIn("apps = false", source)
        self.assertIn("tool_search = true", source)
        self.assertIn("tool_search_always_defer_mcp_tools = true", source)
        self.assertIn("mcp_optional_startup_grace_ms = 0", source)
        self.assertIn("HARBOR_CODEX_EPHEMERAL_API_KEY", source)
        self.assertIn("host Codex auth", source)
        self.assertIn("network_access = false", source)
        self.assertIn("mcp_servers_config_command(self.mcp_servers)", source)
        self.assertIn("mcp_preflight_command(self.mcp_servers)", source)
        self.assertIn("WORLD_FIRST_INSTRUCTION", source)


if __name__ == "__main__":
    unittest.main()
