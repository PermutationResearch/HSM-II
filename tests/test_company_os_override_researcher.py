import copy
import importlib.util
import json
import pathlib
import tempfile
import unittest
from datetime import datetime, timezone


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "company_os_override_researcher.py"
SCOPE_SCHEMA_PATH = ROOT / "schemas" / "company_os_override_research_scope.v1.json"
SPEC = importlib.util.spec_from_file_location("company_os_override_researcher", MODULE_PATH)
override_researcher = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(override_researcher)


COMPANY_ID = "company-override-research-test"


def story_record(episode_id, opened_at, *, mature=True, intervention_kind="override"):
    outcome_status = "mature" if mature else "preliminary"
    return {
        "episode_id": episode_id,
        "episode": {"decision_key": f"capacity:{episode_id}"},
        "story": {
            "schema": "hsm.company_os.decision_story.v1",
            "open": {
                "episode_id": episode_id,
                "company_id": COMPANY_ID,
                "policy_version": "capacity-policy-v1",
                "opened_at": opened_at,
            },
            "recommendations": [
                {
                    "option_key": "balanced",
                    "rationale": "Current contribution margin is balanced.",
                    "confidence": 0.72,
                    "evidence_refs": [f"recommendation:{episode_id}"],
                    "recommended_at": opened_at,
                }
            ],
            "interventions": [
                {
                    "kind": intervention_kind,
                    "selected_option_key": "priority",
                    "actor_ref": "person:capacity-operator",
                    "rationale": "A contractual renewal commitment is not in the allocation feed.",
                    "reason_codes": ["missing_context"],
                    "missing_context": [
                        {
                            "key": "contractual_renewal_commitment",
                            "detail": "Committed renewal volume must be protected.",
                            "evidence_ref": f"contract:{episode_id}",
                        }
                    ],
                    "evidence_refs": [f"override:{episode_id}"],
                    "intervened_at": "2026-09-11T12:00:00Z",
                }
            ],
            "resolution": {
                "option_key": "priority",
                "mode": "human",
                "decided_by": "person:capacity-operator",
                "authority_ref": f"approval:{episode_id}",
                "decided_at": "2026-09-11T12:05:00Z",
            },
            "outcomes": [
                {
                    "observation_id": f"outcome-{episode_id}",
                    "status": outcome_status,
                    "summary": "Allocation was settled against the authoritative fulfillment ledger.",
                    "measures": [
                        {
                            "metric": "contribution_margin",
                            "value": {
                                "state": "known",
                                "canonical_value": "12000",
                                "unit": "USD",
                                "currency": "USD",
                                "provenance": "observed",
                            },
                        }
                    ],
                    "comparison": {"kind": "not_established"},
                    "evidence_refs": [f"outcome:{episode_id}"],
                    "observed_at": "2026-09-13T00:00:00Z",
                    "as_of": "2026-09-13T00:00:00Z",
                }
            ],
            "has_execution_authority": False,
        },
    }


def export_bundle():
    export = {
        "schema": "hsm.company_os.decision_story_export.v1",
        "source": {
            "company_id": COMPANY_ID,
            "exported_at": "2026-09-14T00:00:00Z",
            "stable_read_window": True,
        },
        "selection": {"included_episode_ids": ["episode-1", "episode-2", "episode-3"]},
        "episodes": [
            story_record("episode-1", "2026-09-10T10:00:00Z"),
            story_record("episode-2", "2026-09-11T10:00:00Z"),
            story_record("episode-3", "2026-09-12T10:00:00Z", mature=False),
        ],
    }
    return {
        "schema": "hsm.company_os.decision_story_export_bundle.v1",
        "export": export,
        "export_digest": override_researcher.canonical_digest(export),
    }


def scope():
    return {
        "schema": "hsm.company_os.override_research_scope.v1",
        "decision_family_ref": "decision-family:constrained-capacity-allocation",
        "decision_key_prefix": "capacity:",
        "target_policy_ref": "policy:capacity-allocation-v1",
        "policy_owner_ref": "person:capacity-policy-owner",
        "minimum_supporting_overrides": 2,
        "max_candidates": 10,
    }


class CompanyOsOverrideResearcherTests(unittest.TestCase):
    def test_repeated_enacted_overrides_with_mature_outcomes_become_an_inert_candidate(self):
        report = override_researcher.build_report(
            export_bundle(),
            scope(),
            generated_at=datetime(2026, 9, 14, tzinfo=timezone.utc),
        )

        self.assertEqual(report["claim_assessment"]["earned_claim_level"], "none")
        self.assertEqual(len(report["candidates"]), 1)
        candidate = report["candidates"][0]
        self.assertEqual(candidate["supporting_episode_ids"], ["episode-1", "episode-2"])
        self.assertEqual(candidate["status"], "research_candidate_needs_independent_evaluation")
        self.assertFalse(candidate["has_policy_authority"])
        self.assertFalse(candidate["has_execution_authority"])
        self.assertTrue(candidate["inert_learning_proposal_draft"]["submission_required"])
        self.assertEqual(
            candidate["inert_learning_proposal_draft"]["command"]["command"],
            "propose_learning",
        )
        self.assertIn("episode-3", [row["episode_id"] for row in report["excluded_episodes"]])

    def test_a_single_anecdote_is_not_promoted_to_a_research_candidate(self):
        bundle = export_bundle()
        bundle["export"]["episodes"] = bundle["export"]["episodes"][:1]
        bundle["export"]["selection"]["included_episode_ids"] = ["episode-1"]
        bundle["export_digest"] = override_researcher.canonical_digest(bundle["export"])

        report = override_researcher.build_report(
            bundle, scope(), generated_at=datetime(2026, 9, 14, tzinfo=timezone.utc)
        )

        self.assertEqual(report["candidates"], [])
        self.assertIn("insufficient_repeated_support", report["candidate_suppression_reasons"])

    def test_multiple_override_events_in_one_episode_still_count_as_one_anecdote(self):
        bundle = export_bundle()
        bundle["export"]["episodes"] = bundle["export"]["episodes"][:1]
        bundle["export"]["selection"]["included_episode_ids"] = ["episode-1"]
        repeated = copy.deepcopy(bundle["export"]["episodes"][0]["story"]["interventions"][0])
        repeated["intervened_at"] = "2026-09-11T12:01:00Z"
        bundle["export"]["episodes"][0]["story"]["interventions"].append(repeated)
        bundle["export_digest"] = override_researcher.canonical_digest(bundle["export"])

        report = override_researcher.build_report(
            bundle, scope(), generated_at=datetime(2026, 9, 14, tzinfo=timezone.utc)
        )

        self.assertEqual(report["candidates"], [])
        self.assertIn(
            "insufficient_distinct_episode_support",
            report["candidate_suppression_reasons"],
        )

    def test_tampered_export_digest_is_refused_before_research(self):
        bundle = export_bundle()
        bundle["export"]["episodes"][0]["story"]["interventions"][0]["rationale"] = "tampered"

        with self.assertRaisesRegex(override_researcher.OverrideResearchError, "digest"):
            override_researcher.build_report(
                bundle, scope(), generated_at=datetime(2026, 9, 14, tzinfo=timezone.utc)
            )

    def test_scope_schema_mirrors_the_two_override_minimum_and_bounded_candidate_output(self):
        schema = json.loads(SCOPE_SCHEMA_PATH.read_text())

        self.assertEqual(
            schema["properties"]["schema"]["const"], override_researcher.SCOPE_SCHEMA
        )
        self.assertEqual(
            schema["properties"]["minimum_supporting_overrides"]["minimum"], 2
        )
        self.assertEqual(
            schema["properties"]["max_candidates"]["maximum"],
            override_researcher.MAX_CANDIDATES,
        )

    def test_cli_writes_a_read_only_report_without_a_company_os_mutation(self):
        with tempfile.TemporaryDirectory() as directory:
            directory_path = pathlib.Path(directory)
            input_path = directory_path / "export.json"
            scope_path = directory_path / "scope.json"
            output_path = directory_path / "report.json"
            input_path.write_text(json.dumps(export_bundle()))
            scope_path.write_text(json.dumps(scope()))

            exit_code = override_researcher.main(
                [
                    "--input",
                    str(input_path),
                    "--scope",
                    str(scope_path),
                    "--output",
                    str(output_path),
                    "--generated-at",
                    "2026-09-14T00:00:00Z",
                ]
            )

            self.assertEqual(exit_code, 0)
            report = json.loads(output_path.read_text())
            self.assertTrue(report["researcher_assertions"]["read_only"])
            self.assertFalse(report["researcher_assertions"]["automatic_policy_promotion"])
            self.assertFalse(report["researcher_assertions"]["automatic_execution"])


if __name__ == "__main__":
    unittest.main()
