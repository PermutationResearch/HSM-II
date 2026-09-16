import importlib.util
import json
import pathlib
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "company_os_decision_learning_replay.py"
PILOT_TEMPLATE_PATH = (
    ROOT / "fixtures" / "company-os-decision-learning" / "decision-learning-pilot.template.json"
)
SPEC = importlib.util.spec_from_file_location("decision_learning_replay", MODULE_PATH)
replay = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(replay)


def replay_pack():
    return {
        "schema": "hsm.company_os.decision_learning_replay.v1",
        "source": {
            "company_id": "company-replay-test",
            "exported_at": "2026-09-14T00:00:00Z",
            "decision_story_export_digest": "sha256:" + "a" * 64,
        },
        "costs": {
            "base_decision": 0.2,
            "qualified_learning_retrieval": 0.05,
            "human_override": 1.5,
        },
        "episodes": [
            {
                "episode_id": "episode-high-growth-source",
                "opened_at": "2026-01-01T00:00:00Z",
                "segment": "high_growth",
                "baseline_action": "balanced",
                "sealed_alternatives": ["priority", "balanced", "defer"],
                "utility_by_option": {"priority": 100.0, "balanced": 72.0, "defer": 25.0},
                "selected_option": "balanced",
                "observed_utility": 72.0,
                "outcome_status": "mature",
                "outcome_metric": "contribution_margin",
                "outcome_evidence_refs": ["warehouse:margin/2026-01-01"],
                "counterfactual_method": "predeclared replay estimator v1",
            },
            {
                "episode_id": "episode-high-growth-replay",
                "opened_at": "2026-01-03T00:00:00Z",
                "segment": "high_growth",
                "baseline_action": "balanced",
                "sealed_alternatives": ["priority", "balanced", "defer"],
                "utility_by_option": {"priority": 100.0, "balanced": 72.0, "defer": 25.0},
                "selected_option": "balanced",
                "observed_utility": 72.0,
                "outcome_status": "mature",
                "outcome_metric": "contribution_margin",
                "outcome_evidence_refs": ["warehouse:margin/2026-01-03"],
                "counterfactual_method": "predeclared replay estimator v1",
            },
        ],
        "qualified_learnings": [
            {
                "improvement_episode_id": "improvement-high-growth",
                "source_decision_episode_id": "episode-high-growth-source",
                "source_observed_at": "2026-01-02T00:00:00Z",
                "qualified_at": "2026-01-02T12:00:00Z",
                "segment": "high_growth",
                "recommended_action": "priority",
                "evidence": {
                    "evaluation_passed": True,
                    "evaluator_independent": True,
                    "promotion_verified": True,
                    "promoter_independent": True,
                    "observed_successor": True,
                },
                "has_policy_authority": False,
                "source_outcome_document_digest": "sha256:" + "e" * 64,
                "source_learning_document_digest": "sha256:" + "f" * 64,
                "evaluation_digest": "sha256:" + "b" * 64,
                "promotion_digest": "sha256:" + "c" * 64,
                "successor_digest": "sha256:" + "d" * 64,
            }
        ],
    }


def approved_pilot_protocol():
    protocol = json.loads(PILOT_TEMPLATE_PATH.read_text())

    def replace(value):
        if isinstance(value, str) and value.startswith("REQUIRED_BEFORE_APPROVAL:"):
            return "fixture:" + value.split(":", 1)[1]
        if isinstance(value, list):
            return [replace(item) for item in value]
        if isinstance(value, dict):
            return {key: replace(item) for key, item in value.items()}
        return value

    protocol = replace(protocol)
    protocol["comparison"]["minimum_mature_episodes_per_arm"] = 2
    for criterion in protocol["success_criteria"]:
        criterion["minimum_delta"] = 0.0
    protocol["approval"] = {
        "status": "approved",
        "approved_by": "person:fixture-sponsor",
        "approved_at": "2026-09-14T12:00:00Z",
        "authority_ref": "approval:fixture-pilot",
    }
    return protocol


class DecisionLearningReplayTests(unittest.TestCase):
    def test_replay_uses_only_prior_qualified_learning_and_preserves_provenance(self):
        report = replay.run_replay_pack(replay_pack())
        baseline_rows = report["without_learning"]
        learning_rows = report["with_qualified_learning"]

        self.assertEqual(report["replay_provenance"]["included_episode_ids"], [
            "episode-high-growth-source",
            "episode-high-growth-replay",
        ])
        self.assertEqual(
            learning_rows[0]["outcome_quality"], baseline_rows[0]["outcome_quality"]
        )
        self.assertLess(learning_rows[0]["outcome_quality"], learning_rows[1]["outcome_quality"])

        applied = next(
            trace
            for trace in report["traces"]
            if trace["scenario_id"] == "episode-high-growth-replay"
            and trace["arm"] == "with_qualified_company_os_learning"
        )
        self.assertEqual(applied["cited_evidence_ids"], ["improvement-high-growth"])
        self.assertEqual(applied["recommendation"], "priority")
        self.assertEqual(
            applied["outcome_evidence_refs"], ["warehouse:margin/2026-01-03"]
        )
        self.assertEqual(
            applied["counterfactual_method"], "predeclared replay estimator v1"
        )
        self.assertEqual(
            report["replay_provenance"]["learning_bindings"][0]["evaluation_digest"],
            "sha256:" + "b" * 64,
        )
        assessment = report["claim_assessment"]
        self.assertEqual(assessment["earned_claim_level"], "structural")
        self.assertEqual(assessment["lineage_completeness"], "complete_for_cited_reuse")
        self.assertEqual(
            assessment["lineage"][0]["later_citation_episode_ids"],
            ["episode-high-growth-replay"],
        )
        self.assertIn("decision-effective", assessment["prohibited_claims"])

    def test_replay_uses_predeclared_action_specific_override_behavior(self):
        pack = replay_pack()
        for episode in pack["episodes"]:
            episode["human_override_by_action"] = {
                "priority": False,
                "balanced": True,
                "defer": True,
            }
        report = replay.run_replay_pack(pack)

        baseline_round_two = report["without_learning"][1]
        learning_round_two = report["with_qualified_learning"][1]
        self.assertEqual(baseline_round_two["override_rate"], 1.0)
        self.assertEqual(learning_round_two["override_rate"], 0.0)

    def test_replay_refuses_a_case_without_a_counterfactual_for_every_sealed_option(self):
        pack = replay_pack()
        del pack["episodes"][0]["utility_by_option"]["defer"]
        with self.assertRaisesRegex(
            replay.ReplayPackError, "utility for every sealed alternative"
        ):
            replay.run_replay_pack(pack)

    def test_learning_qualified_at_a_decision_open_time_does_not_leak_into_that_decision(self):
        pack = replay_pack()
        pack["qualified_learnings"][0]["qualified_at"] = "2026-01-03T00:00:00Z"
        report = replay.run_replay_pack(pack)
        second_learning_trace = next(
            trace
            for trace in report["traces"]
            if trace["scenario_id"] == "episode-high-growth-replay"
            and trace["arm"] == "with_qualified_company_os_learning"
        )
        self.assertEqual(
            second_learning_trace["cited_evidence_ids"], ["baseline/static-balanced"]
        )

    def test_customer_pilot_replay_binds_the_approved_predeclared_protocol(self):
        protocol = approved_pilot_protocol()
        protocol_digest = replay.pilot.build_readiness_report(protocol)["pilot_protocol_digest"]
        pack = replay_pack()
        pack["source"].update(
            {
                "evidence_class": replay.CUSTOMER_PILOT_EVIDENCE_CLASS,
                "decision_learning_pilot_protocol_digest": protocol_digest,
            }
        )

        report = replay.run_replay_pack(pack, pilot_protocol=protocol)

        provenance = report["replay_provenance"]
        self.assertEqual(provenance["evidence_class"], replay.CUSTOMER_PILOT_EVIDENCE_CLASS)
        self.assertEqual(provenance["decision_learning_pilot_protocol_digest"], protocol_digest)
        self.assertEqual(provenance["decision_learning_pilot_id"], "fixture:pilot_id")

    def test_customer_pilot_replay_refuses_an_unbound_or_changed_protocol(self):
        protocol = approved_pilot_protocol()
        pack = replay_pack()
        pack["source"]["evidence_class"] = replay.CUSTOMER_PILOT_EVIDENCE_CLASS

        with self.assertRaisesRegex(replay.ReplayPackError, "approved --pilot-protocol"):
            replay.run_replay_pack(pack)

        pack["source"]["decision_learning_pilot_protocol_digest"] = "sha256:" + "f" * 64
        with self.assertRaisesRegex(replay.ReplayPackError, "does not match"):
            replay.run_replay_pack(pack, pilot_protocol=protocol)

    def test_controlled_synthetic_replay_keeps_its_non_customer_evidence_class(self):
        pack = replay_pack()
        pack["source"]["evidence_class"] = replay.CONTROLLED_SYNTHETIC_EVIDENCE_CLASS

        report = replay.run_replay_pack(pack)

        self.assertEqual(
            report["claim_assessment"]["evidence_class"],
            replay.CONTROLLED_SYNTHETIC_EVIDENCE_CLASS,
        )
        self.assertIn("customer ROI or savings", report["claim_assessment"]["prohibited_claims"])


if __name__ == "__main__":
    unittest.main()
