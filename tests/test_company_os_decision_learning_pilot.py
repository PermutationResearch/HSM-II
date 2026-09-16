import importlib.util
import json
import pathlib
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "company_os_decision_learning_pilot.py"
TEMPLATE_PATH = ROOT / "fixtures" / "company-os-decision-learning" / "decision-learning-pilot.template.json"
SCHEMA_PATH = ROOT / "schemas" / "company_os_decision_learning_pilot.v1.json"
SPEC = importlib.util.spec_from_file_location("decision_learning_pilot", MODULE_PATH)
pilot = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(pilot)


def approved_protocol():
    protocol = json.loads(TEMPLATE_PATH.read_text())
    replacements = {
        "REQUIRED_BEFORE_APPROVAL:pilot_id": "capacity-allocation-q4-v1",
        "REQUIRED_BEFORE_APPROVAL:decision_family": "capacity_allocation",
        "REQUIRED_BEFORE_APPROVAL:decision_owner": "person:capacity-owner",
        "REQUIRED_BEFORE_APPROVAL:comparable_decision_unit": "weekly constrained allocation decision",
        "REQUIRED_BEFORE_APPROVAL:versioned_alternatives": "policy:capacity-alternatives-v1",
        "REQUIRED_BEFORE_APPROVAL:constraints": "policy:capacity-constraints-v1",
        "REQUIRED_BEFORE_APPROVAL:outcome_metric_definition": "metric:contribution-margin-v3",
        "REQUIRED_BEFORE_APPROVAL:outcome_unit": "USD",
        "REQUIRED_BEFORE_APPROVAL:outcome_horizon": "14 calendar days after settlement",
        "REQUIRED_BEFORE_APPROVAL:mature_outcome_condition": "settlement reconciled and returned demand window closed",
        "REQUIRED_BEFORE_APPROVAL:authoritative_outcome_source": "warehouse:capacity-settlement-v2",
        "REQUIRED_BEFORE_APPROVAL:counterfactual_method": "reviewed stratified paired replay estimator v1",
        "REQUIRED_BEFORE_APPROVAL:process_cost_method": "reviewed operating-cost ledger v1",
        "REQUIRED_BEFORE_APPROVAL:sample_size_rationale": "Pilot detects directional mechanism failures before prospective activation.",
        "REQUIRED_BEFORE_APPROVAL:fresh_case_method": "forward-time holdout cohorts v1",
        "REQUIRED_BEFORE_APPROVAL:evaluator_isolation_method": "independent blinded reviewer v1",
        "REQUIRED_BEFORE_APPROVAL:leakage_check_method": "episode and learning lineage overlap audit v1",
        "REQUIRED_BEFORE_APPROVAL:uncertainty_interval_method": "stratified bootstrap interval v1",
        "REQUIRED_BEFORE_APPROVAL:failure_thresholds": "policy:pilot-failure-thresholds-v1",
        "REQUIRED_BEFORE_APPROVAL:pilot_owner": "person:pilot-owner",
        "REQUIRED_BEFORE_APPROVAL:outcome_owner": "person:outcome-owner",
        "REQUIRED_BEFORE_APPROVAL:independent_evaluator": "person:independent-evaluator",
        "REQUIRED_BEFORE_APPROVAL:independent_promoter": "person:independent-promoter",
        "REQUIRED_BEFORE_APPROVAL:baseline_shadow_authority": "approval:baseline-shadow-2026-q4",
    }

    def replace(value):
        if isinstance(value, str):
            return replacements.get(value, value)
        if isinstance(value, list):
            return [replace(item) for item in value]
        if isinstance(value, dict):
            return {key: replace(item) for key, item in value.items()}
        return value

    protocol = replace(protocol)
    protocol["comparison"]["minimum_mature_episodes_per_arm"] = 12
    for criterion in protocol["success_criteria"]:
        criterion["minimum_delta"] = 0.01
    protocol["approval"] = {
        "status": "approved",
        "approved_by": "person:business-sponsor",
        "approved_at": "2026-09-14T12:00:00Z",
        "authority_ref": "approval:pilot-charter-2026-q4",
    }
    return protocol


class DecisionLearningPilotTests(unittest.TestCase):
    def test_template_is_an_explicit_draft_not_customer_evidence(self):
        template = json.loads(TEMPLATE_PATH.read_text())
        report = pilot.build_readiness_report(template)

        self.assertEqual(report["status"], "draft_not_ready")
        self.assertEqual(report["ready_for"], [])
        self.assertEqual(report["evidence_class"], pilot.EVIDENCE_CLASS)
        self.assertIn("protocol_is_not_approved", report["blockers"])
        self.assertIn("success_criteria_are_not_frozen", report["blockers"])
        self.assertIn("not a customer outcome", report["claim_boundary"])
        self.assertEqual(report["claim_assessment"]["earned_claim_level"], "none")

    def test_approved_protocol_is_ready_only_for_baseline_capture(self):
        report = pilot.build_readiness_report(approved_protocol())

        self.assertEqual(report["status"], "ready_for_baseline_capture")
        self.assertEqual(report["ready_for"], ["baseline_capture"])
        self.assertIn("controlled_rollout", report["not_ready_for"])
        self.assertIn("customer_roi_claim", report["not_ready_for"])
        self.assertTrue(report["pilot_protocol_digest"].startswith("sha256:"))
        self.assertEqual(report["claim_assessment"]["earned_claim_level"], "none")

    def test_protocol_refuses_learning_in_shadow_phase(self):
        protocol = approved_protocol()
        protocol["comparison"]["phases"][1]["learning_consumption_enabled"] = True

        with self.assertRaisesRegex(pilot.PilotProtocolError, "shadow_comparison"):
            pilot.build_readiness_report(protocol)

    def test_protocol_refuses_missing_observed_successor_qualification(self):
        protocol = approved_protocol()
        protocol["learning_admission"]["observed_successor"] = False

        with self.assertRaisesRegex(pilot.PilotProtocolError, "observed_successor"):
            pilot.build_readiness_report(protocol)

    def test_protocol_refuses_an_unblinded_treatment_evaluator(self):
        protocol = approved_protocol()
        protocol["comparison"]["integrity_controls"]["evaluator_blinded_to_treatment"] = False

        with self.assertRaisesRegex(pilot.PilotProtocolError, "evaluator_blinded_to_treatment"):
            pilot.build_readiness_report(protocol)

    def test_approved_protocol_requires_predeclared_numeric_success_thresholds(self):
        protocol = approved_protocol()
        protocol["success_criteria"][0]["minimum_delta"] = None

        with self.assertRaisesRegex(pilot.PilotProtocolError, "numeric success_criteria"):
            pilot.build_readiness_report(protocol)

    def test_protocol_refuses_a_result_field_so_protocol_cannot_smuggle_business_evidence(self):
        protocol = approved_protocol()
        protocol["result"] = {"roi": 99.0}

        with self.assertRaisesRegex(pilot.PilotProtocolError, "unsupported fields: result"):
            pilot.build_readiness_report(protocol)

    def test_cli_allows_inspection_of_a_draft_but_not_a_ready_claim(self):
        template = json.loads(TEMPLATE_PATH.read_text())
        with tempfile.TemporaryDirectory() as directory:
            directory_path = pathlib.Path(directory)
            input_path = directory_path / "pilot.json"
            output_path = directory_path / "readiness.json"
            input_path.write_text(json.dumps(template))

            exit_code = pilot.main(
                ["--input", str(input_path), "--output", str(output_path), "--allow-draft"]
            )
            self.assertEqual(exit_code, 0)
            self.assertEqual(json.loads(output_path.read_text())["status"], "draft_not_ready")

            with self.assertRaisesRegex(pilot.PilotProtocolError, "pilot is not ready"):
                pilot.main(["--input", str(input_path), "--output", str(output_path)])

    def test_schema_is_versioned_and_tracks_the_protocol_contract(self):
        schema = json.loads(SCHEMA_PATH.read_text())
        self.assertEqual(schema["properties"]["schema"]["const"], pilot.PILOT_SCHEMA)
        self.assertEqual(schema["properties"]["evidence_class"]["const"], pilot.EVIDENCE_CLASS)
        self.assertIn("learning_admission", schema["required"])
        self.assertIn("success_criteria", schema["required"])
        self.assertIn("integrity_controls", schema["properties"]["comparison"]["required"])


if __name__ == "__main__":
    unittest.main()
