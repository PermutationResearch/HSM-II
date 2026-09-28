import json
import tempfile
import unittest
from pathlib import Path

from harbor.models.task.config import MCPServerConfig

from scripts.company_os_harbor_codex import (
    CompanyOSHostCodex,
    codex_exec_json_to_trajectory,
    mcp_preflight_command,
    mcp_servers_config_command,
    model_catalog_json,
    provider_config_command,
)


class ProviderConfigCommandTest(unittest.TestCase):
    def test_uses_responses_provider_without_embedding_credentials(self) -> None:
        command = provider_config_command()

        self.assertIn('model_provider = "company_os_host"', command)
        self.assertIn('base_url = "${OPENAI_BASE_URL}"', command)
        self.assertIn('wire_api = "responses"', command)
        self.assertIn("requires_openai_auth = true", command)
        self.assertNotIn("OPENAI_API_KEY", command)
        self.assertNotIn("auth.json", command)

    def test_catalog_matches_luna_tool_broker_metadata(self) -> None:
        catalog = json.loads(model_catalog_json())

        self.assertEqual(len(catalog["models"]), 1)
        self.assertEqual(catalog["models"][0]["slug"], "gpt-5.6-luna")
        self.assertEqual(catalog["models"][0]["tool_mode"], "code_mode_only")
        self.assertEqual(catalog["models"][0]["shell_type"], "unified_exec")
        self.assertTrue(catalog["models"][0]["use_responses_lite"])
        self.assertTrue(catalog["models"][0]["supports_search_tool"])
        self.assertTrue(catalog["models"][0]["supports_parallel_tool_calls"])
        self.assertIn("first use tool_search", catalog["models"][0]["base_instructions"])
        self.assertTrue(catalog["models"][0]["base_instructions"].strip())

    def test_catalog_requires_world_first_execution(self) -> None:
        catalog = json.loads(model_catalog_json())
        instructions = catalog["models"][0]["base_instructions"]

        self.assertIn("first use tool_search", instructions)
        self.assertIn("local filesystem", instructions)

    def test_adapter_pins_codex_version_but_allows_an_override(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            pinned = CompanyOSHostCodex(Path(directory), model_name="gpt-5.6-luna")
            overridden = CompanyOSHostCodex(
                Path(directory),
                model_name="gpt-5.6-luna",
                version="0.154.0",
            )

        self.assertEqual(pinned._version, "0.155.0")
        self.assertEqual(overridden._version, "0.154.0")

    def test_adapter_preserves_codex_unified_exec_flag(self) -> None:
        self.assertEqual(
            CompanyOSHostCodex._rewrite_luna_shell_flag(
                "codex exec --enable unified_exec --json"
            ),
            "codex exec --enable unified_exec --json",
        )

    def test_provider_config_registers_the_static_catalog(self) -> None:
        command = provider_config_command()

        self.assertIn('model_catalog_json = "${CODEX_HOME}/company_os_models.json"', command)
        self.assertIn('cat >"$CODEX_HOME/company_os_models.json"', command)

    def test_provider_config_disables_account_apps(self) -> None:
        command = provider_config_command()

        self.assertIn("[features]\napps = false", command)
        self.assertNotIn("enable_mcp_apps = false", command)

    def test_provider_config_disables_public_web_fallback(self) -> None:
        command = provider_config_command()

        self.assertIn('web_search = "disabled"', command)
        self.assertIn("mcp_optional_startup_grace_ms = 0", command)

    def test_world_registration_allows_slow_catalog_startup(self) -> None:
        command = mcp_servers_config_command(
            [
                MCPServerConfig(
                    name="world",
                    transport="streamable-http",
                    url="http://world:8000/mcp",
                )
            ]
        )

        self.assertEqual(command.count("[mcp_servers.world]"), 1)
        self.assertIn("required = true", command)
        self.assertIn('default_tools_approval_mode = "approve"', command)
        self.assertIn("startup_timeout_sec = 900", command)
        self.assertIn("tool_timeout_sec = 600", command)

    def test_world_preflight_is_fail_closed_and_records_codex_registration(self) -> None:
        servers = [
            MCPServerConfig(
                name="world",
                transport="streamable-http",
                url="http://world:8000/mcp",
            )
        ]
        command = mcp_preflight_command(servers)

        self.assertIn("[mcp_servers.world]", command)
        self.assertIn("grep -Fq 'url = \"http://world:8000/mcp\"'", command)
        self.assertIn("if [ -s ~/.nvm/nvm.sh ]; then . ~/.nvm/nvm.sh; fi", command)
        self.assertIn("codex mcp list", command)
        self.assertIn("mcp-preflight.txt", command)

    def test_adapter_rejects_missing_or_wrong_world_server(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            adapter = CompanyOSHostCodex(
                Path(directory),
                model_name="gpt-5.6-luna",
                extra_env={"OPENAI_BASE_URL": "http://proxy/v1"},
            )
            with self.assertRaisesRegex(ValueError, "exactly one.*world"):
                adapter._build_register_mcp_servers_command()

            adapter.mcp_servers = [
                MCPServerConfig(
                    name="world",
                    transport="sse",
                    url="http://world:8000/mcp",
                )
            ]
            with self.assertRaisesRegex(ValueError, "streamable-http"):
                adapter._build_register_mcp_servers_command()

    def test_converts_codex_exec_json_stream_when_session_files_are_absent(self) -> None:
        raw = "\n".join(
            [
                "<jemalloc>: expected warning",
                json.dumps({"type": "thread.started", "thread_id": "thread-123"}),
                json.dumps(
                    {
                        "type": "item.completed",
                        "item": {
                            "id": "item-1",
                            "type": "mcp_tool_call",
                            "server": "world",
                            "tool": "filesystem_search",
                            "arguments": {"query": "SkyLink"},
                            "result": {"content": [{"type": "text", "text": "found"}]},
                            "status": "completed",
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "item.completed",
                        "item": {
                            "id": "search-1",
                            "type": "tool_search_call",
                            "call_id": "search-1",
                            "arguments": {"query": "world company data"},
                            "status": "completed",
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "item.completed",
                        "item": {
                            "id": "search-output-1",
                            "type": "tool_search_output",
                            "call_id": "search-1",
                            "execution": "client",
                            "tools": [{"name": "mcp__world__filesystem_search"}],
                            "status": "completed",
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "item.completed",
                        "item": {
                            "id": "item-2",
                            "type": "agent_message",
                            "text": "Recommendation: Discontinue",
                        },
                    }
                ),
                json.dumps(
                    {
                        "type": "turn.completed",
                        "usage": {
                            "input_tokens": 100,
                            "cached_input_tokens": 25,
                            "output_tokens": 10,
                            "reasoning_output_tokens": 3,
                        },
                    }
                ),
            ]
        )

        trajectory = codex_exec_json_to_trajectory(
            raw,
            instruction="Use world.",
            model_name="gpt-5.6-luna",
            agent_version="0.146.0",
            mcp_preflight={"status": "passed", "output": "world ready"},
        )

        self.assertIsNotNone(trajectory)
        assert trajectory is not None
        self.assertEqual(trajectory.session_id, "thread-123")
        self.assertEqual(trajectory.steps[0].source, "user")
        self.assertEqual(
            trajectory.steps[1].tool_calls[0].function_name,
            "mcp__world__filesystem_search",
        )
        self.assertEqual(
            trajectory.steps[1].observation.results[0].content,
            json.dumps({"content": [{"type": "text", "text": "found"}]}),
        )
        tool_names = [
            call.function_name
            for step in trajectory.steps
            for call in (step.tool_calls or [])
        ]
        self.assertIn("tool_search", tool_names)
        self.assertEqual(trajectory.steps[-1].message, "Recommendation: Discontinue")
        self.assertEqual(trajectory.extra["mcp_preflight"]["status"], "passed")
        self.assertEqual(trajectory.final_metrics.total_prompt_tokens, 100)
        self.assertEqual(trajectory.final_metrics.total_cached_tokens, 25)
        self.assertEqual(trajectory.final_metrics.total_completion_tokens, 10)


if __name__ == "__main__":
    unittest.main()
