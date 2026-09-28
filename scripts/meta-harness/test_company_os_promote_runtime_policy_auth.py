#!/usr/bin/env python3
"""RuntimePolicyDelta proposals use the server's authenticated principal."""

from __future__ import annotations

import os
import contextlib
import io
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))

import company_os_promote_runtime_policy as promote  # noqa: E402
from company_os_harness_candidate_policy import runtime_policy_digest  # noqa: E402


class RuntimePolicyProposalAuthTests(unittest.TestCase):
    def test_payload_does_not_claim_an_unverified_proposer(self) -> None:
        payload = promote.build_delta_payload(
            best_config_path=Path("best_config.json"),
            best_config={"prompt_addendum": "ground the answer"},
            title="candidate",
            source_ref="fixture",
        )
        self.assertNotIn("proposed_by", payload)

    def test_post_requires_bearer_and_principal_token_before_network(self) -> None:
        with patch.dict(os.environ, {"HSM_COMPANY_API_BEARER": "fixture-bearer", "HSM_COMPANY_PRINCIPAL_TOKEN": ""}):
            with patch("urllib.request.urlopen") as urlopen:
                with self.assertRaisesRegex(RuntimeError, "principal token"):
                    promote.post_delta("00000000-0000-4000-8000-000000000001", {"source": "meta_harness"})
                urlopen.assert_not_called()

    def test_harness_proposal_payload_binds_exact_policy_and_active_baseline(self) -> None:
        policy = {"prompt_program": {"schema": "hsm.company_os.prompt_program.v1", "layers": [
            {"kind": "experiment", "version": "v1", "content": "Use the record"}
        ]}}
        baseline = "sha256:" + "a" * 64
        proposal = {
            "candidate_runtime_policy_digest": runtime_policy_digest(policy),
            "baseline_runtime_policy_digest": baseline,
        }
        payload = promote.build_harness_proposal_delta_payload(
            proposal_path=Path("candidate/proposals/proposal.json"), proposal=proposal,
            policy=policy, title="review candidate",
        )
        self.assertEqual(payload["delta"], policy)
        self.assertEqual(payload["expected_active_policy_digest"], baseline)
        self.assertEqual(payload["evidence"]["base_policy_digest"], baseline)
        self.assertFalse(payload["evidence"]["gate_passed"])
        self.assertNotIn("proposed_by", payload)

        proposal["candidate_runtime_policy_digest"] = "sha256:" + "b" * 64
        with self.assertRaisesRegex(ValueError, "digest does not match"):
            promote.build_harness_proposal_delta_payload(
                proposal_path=Path("candidate/proposals/proposal.json"), proposal=proposal,
                policy=policy, title="review candidate",
            )

    def test_harness_proposal_cli_revalidates_and_rejects_symlink(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            candidate = Path(tmp) / "candidate"
            proposals = candidate / "proposals"
            proposals.mkdir(parents=True)
            policy = {"prompt_program": {"schema": "hsm.company_os.prompt_program.v1", "layers": [
                {"kind": "experiment", "version": "v1", "content": "Use the record"}
            ]}}
            policy_path = candidate / "policy.json"
            policy_path.write_text(json.dumps(policy), encoding="utf-8")
            proposal_path = proposals / "proposal.json"
            proposal_path.write_text(json.dumps({
                "candidate_dir": str(candidate.resolve()), "candidate_id": "candidate",
                "policy_path": str(policy_path),
                "candidate_runtime_policy_digest": runtime_policy_digest(policy),
                "baseline_runtime_policy_digest": "sha256:" + "a" * 64,
            }), encoding="utf-8")
            argv = ["promote", "--company-id", "00000000-0000-4000-8000-000000000001",
                    "--harness-proposal", str(proposal_path)]
            with patch.object(sys, "argv", argv), patch(
                "company_os_promote_delta.validate_promotion_proposal", return_value=[]
            ) as validate, contextlib.redirect_stdout(io.StringIO()) as stdout:
                self.assertEqual(promote.main(), 0)
            validate.assert_called_once()
            self.assertEqual(json.loads(stdout.getvalue().split("\n(dry-run", 1)[0])["delta"], policy)

            linked = proposals / "linked.json"
            linked.symlink_to(proposal_path)
            with patch.object(sys, "argv", argv[:-1] + [str(linked)]), patch(
                "company_os_promote_delta.validate_promotion_proposal", return_value=[]
            ) as validate, contextlib.redirect_stderr(io.StringIO()):
                self.assertEqual(promote.main(), 1)
            validate.assert_not_called()


if __name__ == "__main__":
    unittest.main()
