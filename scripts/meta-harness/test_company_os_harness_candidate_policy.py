#!/usr/bin/env python3
"""Observable contract for a review-only harness RuntimePolicy candidate."""

from __future__ import annotations

import copy
import hashlib
import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from company_os_harness_candidate_policy import (  # noqa: E402
    build_runtime_policy_candidate,
    runtime_policy_digest,
    validate_runtime_policy_candidate,
)


def filled_prompt_delta() -> dict:
    selected = {
        "op": "suggest",
        "target": "web/company-console/app/lib/agent-chat-prompt-policy.mjs",
        "surface": "prompt_policy",
        "summary": "Ground task answers in the retrieved record",
        "text": "Before answering, inspect the requested Company OS record.",
    }
    deferred = {"op": "defer", "target": None, "summary": "not selected", "text": None}
    return {
        "schema": "hsm.company_os_harness_delta_filled.v1",
        "apply_policy": "review_only",
        "prompt_policy_patch": selected,
        "skill_dispatch_patch": copy.deepcopy(deferred),
        "runtime_guard_patch": copy.deepcopy(deferred),
        "memory_policy_patch": copy.deepcopy(deferred),
        "sub_agent_patch": copy.deepcopy(deferred),
        "proposed_change": {"op": "suggest", "surface": "prompt_policy", "target": selected["target"]},
        "risk_notes": [],
        "verification_plan": ["run frozen Company OS pack"],
    }


class HarnessCandidatePolicyTests(unittest.TestCase):
    def test_build_preserves_base_policy_and_binds_exact_selected_prompt(self) -> None:
        base = {
            "run_capabilities": {"subagents": {"enabled": False}},
            "prompt_program": {
                "schema": "hsm.company_os.prompt_program.v1",
                "layers": [{"kind": "company", "version": "v1", "content": "Company policy"}],
            },
        }
        filled = filled_prompt_delta()
        candidate = build_runtime_policy_candidate(base, filled)
        self.assertEqual(base["prompt_program"]["layers"], [{"kind": "company", "version": "v1", "content": "Company policy"}])
        self.assertEqual(candidate["run_capabilities"], base["run_capabilities"])
        experiment = [row for row in candidate["prompt_program"]["layers"] if row["kind"] == "experiment"]
        self.assertEqual(len(experiment), 1)
        self.assertEqual(experiment[0]["content"], filled["prompt_policy_patch"]["text"])
        self.assertEqual(validate_runtime_policy_candidate(candidate, filled), [])

    def test_rejects_policy_with_different_prompt_or_unmapped_surface(self) -> None:
        filled = filled_prompt_delta()
        candidate = build_runtime_policy_candidate({}, filled)
        candidate["prompt_program"]["layers"][0]["content"] = "another instruction"
        self.assertTrue(validate_runtime_policy_candidate(candidate, filled))

        filled["prompt_policy_patch"] = {"op": "defer", "target": None, "summary": "not selected", "text": None}
        filled["runtime_guard_patch"] = {
            "op": "suggest", "target": "web/company-console/app/lib/operator-chat-timeouts.ts",
            "surface": "runtime_guard", "summary": "guard", "text": "change timeout",
        }
        filled["proposed_change"] = {"op": "suggest", "surface": "runtime_guard", "target": filled["runtime_guard_patch"]["target"]}
        with self.assertRaisesRegex(ValueError, "cannot map"):
            build_runtime_policy_candidate({}, filled)

    def test_digest_uses_runtime_policy_envelope_and_canonical_json(self) -> None:
        policy = {"prompt_addendum": "a", "memory_injection_enabled": True}
        canonical = json.dumps(
            {"schema": "hsm.company_os.runtime_policy.v1", "policy": policy},
            ensure_ascii=False, sort_keys=True, separators=(",", ":"),
        ).encode("utf-8")
        self.assertEqual(runtime_policy_digest(policy), "sha256:" + hashlib.sha256(canonical).hexdigest())
        self.assertEqual(runtime_policy_digest(dict(reversed(list(policy.items())))), runtime_policy_digest(policy))


if __name__ == "__main__":
    unittest.main()
