import asyncio
import json
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import codex_readiness as readiness


class FakeAppServer:
    def __init__(
        self, *, listed_model="test-codex", approval="approve", digest="fixture-hash"
    ):
        self.calls = []
        self.listed_model = listed_model
        self.approval = approval
        self.digest = digest

    async def call(self, method, params=None):
        self.calls.append((method, params))
        return {
            "account/read": {"account": {"type": "chatgpt"}},
            "model/list": {"data": [{"model": self.listed_model}]},
            "config/read": {
                "config": {
                    "mcp_servers": {
                        "hsm_eval": {
                            "command": "/bench/python",
                            "args": ["serve"],
                            "default_tools_approval_mode": self.approval,
                        }
                    }
                }
            },
            "thread/start": {"thread": {"id": "ephemeral"}},
            "mcpServer/tool/call": {
                "isError": False,
                "content": [
                    {
                        "type": "text",
                        "text": json.dumps(
                            {
                                "repository": "HSM",
                                "status": "verified",
                                "path": "README.md",
                                "sha256": self.digest,
                            }
                        ),
                    }
                ],
            },
        }[method]


class ReadinessTests(unittest.TestCase):
    def test_inherited_servers_are_disabled_only_for_the_app_server(self):
        inventory = json.dumps([{"name": "an-installed-server", "enabled": True}])
        with patch.object(
            readiness.subprocess, "run", return_value=SimpleNamespace(stdout=inventory)
        ):
            trial, probe = readiness.launch_options(
                "codex", Path("/isolated"), "/bench/python", ["serve"]
            )
        self.assertIn(
            'mcp_servers.hsm_eval.default_tools_approval_mode="approve"', trial
        )
        self.assertEqual(
            probe, [*trial, "-c", "mcp_servers.an-installed-server.enabled=false"]
        )

    def verify(self, server):
        return asyncio.run(
            readiness.verify(
                server.call,
                model="test-codex",
                work=Path("/isolated/workspace"),
                command="/bench/python",
                args=["serve"],
                path="README.md",
                digest="fixture-hash",
            )
        )

    def test_unsupported_model_stops_before_connector(self):
        server = FakeAppServer(listed_model="other-model")
        with self.assertRaisesRegex(readiness.ReadinessError, "not advertised"):
            self.verify(server)
        self.assertEqual(
            [method for method, _ in server.calls], ["account/read", "model/list"]
        )

    def test_wrong_approval_stops_before_ephemeral_thread(self):
        server = FakeAppServer(approval="prompt")
        with self.assertRaisesRegex(readiness.ReadinessError, "not approved"):
            self.verify(server)
        self.assertEqual(server.calls[-1][0], "config/read")

    def test_wrong_fixture_checksum_blocks_readiness(self):
        with self.assertRaisesRegex(
            readiness.ReadinessError, "verified read-only fixture result"
        ):
            self.verify(FakeAppServer(digest="other-fixture"))

    def test_success_calls_only_the_read_only_tool_without_a_turn(self):
        server = FakeAppServer()
        self.assertTrue(self.verify(server)["ready"])
        self.assertEqual(
            server.calls,
            [
                ("account/read", {"refreshToken": False}),
                ("model/list", {"includeHidden": False, "limit": 100}),
                ("config/read", {"cwd": "/isolated/workspace", "includeLayers": False}),
                (
                    "thread/start",
                    {
                        "cwd": "/isolated/workspace",
                        "sandbox": "read-only",
                        "approvalPolicy": "never",
                        "ephemeral": True,
                        "model": "test-codex",
                        "modelProvider": "openai",
                    },
                ),
                (
                    "mcpServer/tool/call",
                    {
                        "threadId": "ephemeral",
                        "server": "hsm_eval",
                        "tool": "readiness",
                        "arguments": {"path": "README.md"},
                    },
                ),
            ],
        )


if __name__ == "__main__":
    unittest.main()
