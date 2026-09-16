import copy
import importlib.util
import pathlib
import unittest
from datetime import datetime, timezone
from unittest import mock


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "company_os_decision_story_export.py"
SPEC = importlib.util.spec_from_file_location("decision_story_export", MODULE_PATH)
exporter = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(exporter)


EPISODE_ID = "episode-1"
COMPANY_ID = "company-export-test"
BASE_URL = "http://company-os.test"
INVENTORY_URL = f"{BASE_URL}/api/company/companies/{COMPANY_ID}/decision-episodes"
QUALIFIED_URL = f"{BASE_URL}/api/company/companies/{COMPANY_ID}/decision-learnings/qualified"
EPISODE_URL = f"{INVENTORY_URL}/{EPISODE_ID}"
STORY_URL = f"{EPISODE_URL}/story"


def responses():
    open_document = {
        "episode_id": EPISODE_ID,
        "company_id": COMPANY_ID,
        "opened_at": "2026-01-01T00:00:00Z",
    }
    inventory = {"episodes": [{"episode_id": EPISODE_ID, "decision_key": "capacity:week-1"}]}
    episode = {
        "episode": {
            "decision_key": "capacity:week-1",
            "document": {"schema": "hsm.company_os.decision_episode.v1", "open": open_document, "events": []},
            "head": {"sequence": 0, "event_hash": None},
        },
        "learning_influences": [],
    }
    story = {
        "story": {
            "schema": "hsm.company_os.decision_story.v1",
            "open": open_document,
            "recommendations": [],
            "interventions": [],
            "outcomes": [],
            "has_execution_authority": False,
        },
        "learning_influences": [],
    }
    qualified = {"learnings": [], "has_policy_authority": False}
    return {
        INVENTORY_URL: [inventory, inventory],
        QUALIFIED_URL: [qualified, qualified],
        EPISODE_URL: [episode, episode],
        STORY_URL: [story, story],
    }


def sequenced_fetcher(source):
    positions = {url: 0 for url in source}

    def fetch(url):
        if url not in source:
            raise AssertionError(f"unexpected URL {url}")
        index = positions[url]
        positions[url] += 1
        if index >= len(source[url]):
            raise AssertionError(f"too many requests for {url}")
        return copy.deepcopy(source[url][index])

    return fetch


class DecisionStoryExportTests(unittest.TestCase):
    def test_transport_fetcher_uses_get_and_keeps_auth_out_of_the_result(self):
        class Response:
            def __enter__(self):
                return self

            def __exit__(self, exc_type, exc_value, traceback):
                return False

            def read(self, _limit):
                return b'{"episodes": []}'

        fetch = exporter._http_fetcher("principal-secret", "transport-secret", 1.0)
        with mock.patch.object(exporter, "urlopen", return_value=Response()) as urlopen:
            result = fetch(INVENTORY_URL)

        request = urlopen.call_args.args[0]
        self.assertEqual(request.get_method(), "GET")
        self.assertEqual(request.get_header("X-hsm-principal-token"), "principal-secret")
        self.assertEqual(request.get_header("Authorization"), "Bearer transport-secret")
        self.assertIsNone(request.data)
        self.assertEqual(result, {"episodes": []})

    def test_export_binds_stable_story_evidence_and_never_serializes_tokens(self):
        bundle = exporter.build_export(
            BASE_URL,
            COMPANY_ID,
            sequenced_fetcher(responses()),
            exported_at=datetime(2026, 9, 14, tzinfo=timezone.utc),
        )

        self.assertEqual(bundle["schema"], exporter.BUNDLE_SCHEMA)
        self.assertEqual(bundle["export_digest"], exporter.canonical_digest(bundle["export"]))
        self.assertEqual(bundle["export"]["selection"]["included_episode_ids"], [EPISODE_ID])
        self.assertTrue(bundle["export"]["source"]["stable_read_window"])
        row = bundle["export"]["episodes"][0]
        self.assertEqual(row["episode_id"], EPISODE_ID)
        self.assertIn("sha256:", row["episode_response_digest"])
        self.assertIn("sha256:", row["story_response_digest"])
        self.assertNotIn("principal-token", exporter._canonical_json(bundle).lower())

    def test_export_refuses_a_changed_qualified_learning_feed(self):
        source = responses()
        source[QUALIFIED_URL][1] = {
            "learnings": [{"improvement_episode_id": "new-learning"}],
            "has_policy_authority": False,
        }
        with self.assertRaisesRegex(exporter.DecisionStoryExportError, "qualified-learning feed changed"):
            exporter.build_export(BASE_URL, COMPANY_ID, sequenced_fetcher(source))

    def test_export_refuses_an_episode_that_changed_during_story_projection(self):
        source = responses()
        source[EPISODE_URL][1] = copy.deepcopy(source[EPISODE_URL][1])
        source[EPISODE_URL][1]["episode"]["head"] = {"sequence": 1, "event_hash": "sha256:changed"}
        with self.assertRaisesRegex(exporter.DecisionStoryExportError, "changed while its Decision Story"):
            exporter.build_export(BASE_URL, COMPANY_ID, sequenced_fetcher(source))

    def test_export_refuses_a_story_that_changed_after_its_episode_was_confirmed(self):
        source = responses()
        source[STORY_URL][1] = copy.deepcopy(source[STORY_URL][1])
        source[STORY_URL][1]["story"]["outcomes"] = [{"status": "mature"}]
        with self.assertRaisesRegex(exporter.DecisionStoryExportError, "Decision Story .* changed"):
            exporter.build_export(BASE_URL, COMPANY_ID, sequenced_fetcher(source))

    def test_explicit_subset_must_be_present_in_authenticated_inventory(self):
        with self.assertRaisesRegex(exporter.DecisionStoryExportError, "absent from the authenticated inventory"):
            exporter.build_export(
                BASE_URL,
                COMPANY_ID,
                sequenced_fetcher(responses()),
                requested_episode_ids=["does-not-exist"],
            )


if __name__ == "__main__":
    unittest.main()
