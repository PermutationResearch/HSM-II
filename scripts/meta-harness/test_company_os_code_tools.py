#!/usr/bin/env python3
"""Unit tests for company_os_code_tools (allowlist + skill-slug guard)."""
from __future__ import annotations

import json
import unittest
from unittest.mock import MagicMock

from company_os_code_tools import CompanyOsCodeTools, _disallowed_tool_message


class TestCompanyOsCodeTools(unittest.TestCase):
    def test_skill_slug_blocked_before_http(self) -> None:
        client = MagicMock()
        bridge = CompanyOsCodeTools(client, "co-1", "task-1")
        bridge._allowed = {"grep", "finalize_response", "company_list_tasks"}
        out = json.loads(bridge.call("repo-intel", {}))
        self.assertTrue(out.get("forbidden"))
        self.assertIn("skill slug", out.get("error", "").lower())
        client.post.assert_not_called()

    def test_disallowed_message_mentions_skill(self) -> None:
        msg = _disallowed_tool_message("repo-intel", {"grep", "read"})
        self.assertIn("repo-intel", msg)
        self.assertIn("skill slug", msg.lower())

    def test_allowed_tool_calls_http(self) -> None:
        client = MagicMock()
        resp = MagicMock()
        resp.status_code = 200
        resp.json.return_value = {"jsonrpc": "2.0", "result": {"content": []}}
        resp.raise_for_status = MagicMock()
        client.post.return_value = resp
        bridge = CompanyOsCodeTools(client, "co-1", "task-1")
        bridge._allowed = {"finalize_response"}
        out = bridge.call("finalize_response", {"answer": "done"})
        self.assertIn("jsonrpc", out)
        self.assertEqual(bridge.tool_calls, 1)


if __name__ == "__main__":
    unittest.main()
