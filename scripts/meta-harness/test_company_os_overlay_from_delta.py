#!/usr/bin/env python3
"""Tests for overlay markdown extraction from filled deltas."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from company_os_overlay_from_delta import overlay_markdown_from_filled


class OverlayFromDeltaTests(unittest.TestCase):
    def test_builds_markdown_from_patches(self) -> None:
        delta = {
            "schema": "hsm.company_os_harness_delta_filled.v1",
            "apply_policy": "review_only",
            "prompt_policy_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
                "summary": "Require finalize when tools succeed",
                "text": "Add: if tool_calls >= 1 and no finalize, nudge finalize_response.",
            },
            "skill_dispatch_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/agent-chat-detectors.ts",
                "summary": "Loosen repo-intel trigger",
                "text": None,
            },
            "runtime_guard_patch": {
                "op": "suggest",
                "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
                "summary": "x",
                "text": "y",
            },
            "memory_policy_patch": {
                "op": "suggest",
                "target": "GET /api/company/tasks/:task_id/llm-context",
                "summary": "m",
                "text": "t",
            },
            "sub_agent_patch": {
                "op": "suggest",
                "target": "postgres:company_agents",
                "summary": "s",
                "text": "u",
            },
            "risk_notes": ["May increase finalize rate on short tasks"],
            "verification_plan": ["Re-run meta_harness paper-smoke"],
        }
        md = overlay_markdown_from_filled(delta)
        self.assertIn("prompt_policy_patch", md)
        self.assertIn("finalize_response", md)
        self.assertIn("Risk notes", md)
        self.assertIn("Verification plan", md)


if __name__ == "__main__":
    unittest.main()
