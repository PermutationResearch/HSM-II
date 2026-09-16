import json
import unittest
from pathlib import Path

from jsonschema import Draft202012Validator, FormatChecker


ROOT = Path(__file__).resolve().parents[1]
SCHEMA_PATH = ROOT / "schemas" / "company_os_decision_episode.v1.json"


def valid_episode_export() -> dict:
    return {
        "schema": "hsm.company_os.decision_episode.v1",
        "open": {
            "episode_id": "00000000-0000-0000-0000-000000000001",
            "company_id": "00000000-0000-0000-0000-000000000002",
            "task_id": "00000000-0000-0000-0000-000000000014",
            "goal_id": "00000000-0000-0000-0000-000000000015",
            "dri_ref": "person:inventory-dri",
            "opened_by": "person:supply-chain-vp",
            "question": "Which customer receives the constrained inventory?",
            "objective": "Maximize retained margin without breaching service commitments.",
            "expected_outcomes": [
                {
                    "metric": "retained_margin",
                    "direction": "increase",
                    "target": None,
                    "evaluation_note": "Compare against the current policy when evidence permits.",
                }
            ],
            "alternatives": [
                {"key": "customer-a", "label": "Allocate to Customer A"},
                {"key": "customer-b", "label": "Allocate to Customer B"},
            ],
            "context_digest": "sha256:" + "a" * 64,
            "policy_version": "inventory-allocation.v3",
            "policy_digest": "sha256:" + "b" * 64,
            "outcome_horizon_at": "2026-10-01T00:00:00Z",
            "opened_at": "2026-09-13T12:00:00Z",
        },
        "events": [
            {
                "kind": "recommendation_recorded",
                "body": {
                    "option_key": "customer-a",
                    "rationale": "Higher contractual service priority.",
                    "confidence": 0.78,
                    "evidence_refs": ["contract:customer-a:v4"],
                    "recommended_at": "2026-09-13T12:01:00Z",
                },
            }
        ],
    }


class DecisionEpisodeSchemaTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.schema = json.loads(SCHEMA_PATH.read_text())
        Draft202012Validator.check_schema(cls.schema)
        cls.validator = Draft202012Validator(
            cls.schema, format_checker=FormatChecker()
        )

    def test_valid_episode_export_matches_the_public_contract(self) -> None:
        self.validator.validate(valid_episode_export())

    def test_opening_without_expected_outcomes_is_rejected(self) -> None:
        document = valid_episode_export()
        document["open"]["expected_outcomes"] = []

        errors = list(self.validator.iter_errors(document))

        self.assertTrue(errors, "post-hoc outcome criteria must fail validation")


if __name__ == "__main__":
    unittest.main()
