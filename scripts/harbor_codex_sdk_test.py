import unittest
from pathlib import Path

from scripts.harbor_codex_sdk import HarborCodexSdk, SDK_DRIVER_LOCAL_PATH, SDK_VERSION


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
