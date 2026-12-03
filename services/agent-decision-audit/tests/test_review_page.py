"""Review artifacts bind explicit choices to exact evidence without processing it."""

import copy
from html.parser import HTMLParser
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from decision_audit.pack import AuditError, digest, load_json  # noqa: E402
from decision_audit.review_page import record_hashes, render_review_page, validate_candidate_decisions  # noqa: E402


class Document(HTMLParser):
    def __init__(self, text):
        super().__init__()
        self.tags = []
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        self.tags.append((tag, dict(attrs)))


def review_for(packet, approved=False):
    selected = [packet["records"][0]["id"]] if approved else []
    hashes = record_hashes(packet)
    return {"schema": "decision-audit.candidate-decisions.v1", "packet_sha256": digest(packet),
            "synthetic": packet.get("synthetic") is True, "reviewer": "Synthetic test reviewer",
            "recorded_at": "2026-11-16T12:00:00Z", "decisions": [
                {"finding_id": finding["id"], "status": "needs_review", "reason": "", "expected_behavior": ""}
                for finding in packet["findings"]],
            "evaluation_authorization": {"approved": approved, "selected_event_ids": selected,
                                         "content_sha256s": {key: hashes[key] for key in selected},
                                         "destination": "local_ollama", "permitted_uses": ["evaluation"] if approved else [],
                                         "manual_review_confirmed": approved}}


class ReviewPageTests(unittest.TestCase):
    def setUp(self):
        self.packet = load_json(ROOT / "examples/synthetic-review-packet.json")

    def test_review_only_file_grants_no_processing_permission(self):
        result = validate_candidate_decisions(self.packet, review_for(self.packet))
        self.assertEqual(result["status"], "review_only")
        self.assertEqual(result["evaluation_authorization"]["permitted_uses"], [])
        self.assertFalse(result["optimization_performed"])
        self.assertFalse(result["external_submission_performed"])

    def test_explicit_approval_is_limited_to_exact_selected_records_and_local_evaluation(self):
        review = review_for(self.packet, approved=True)
        result = validate_candidate_decisions(self.packet, review)
        self.assertEqual(result["status"], "local_evaluation_approved")
        self.assertEqual(result["evaluation_authorization"]["selected_event_ids"], [self.packet["records"][0]["id"]])
        self.assertEqual(result["evaluation_authorization"]["permitted_uses"], ["evaluation"])
        self.assertTrue(result["synthetic"], "Test consent must remain explicitly synthetic.")

    def test_approval_requires_selected_records_and_manual_review(self):
        for change in ("no_records", "not_reviewed", "wrong_destination", "extra_use"):
            review = review_for(self.packet, approved=True)
            permission = review["evaluation_authorization"]
            if change == "no_records":
                permission.update(selected_event_ids=[], content_sha256s={})
            elif change == "not_reviewed":
                permission["manual_review_confirmed"] = False
            elif change == "wrong_destination":
                permission["destination"] = "external_provider"
            else:
                permission["permitted_uses"].append("small_model_training")
            with self.subTest(change=change), self.assertRaises(AuditError):
                validate_candidate_decisions(self.packet, review)

    def test_changed_packet_or_record_digest_invalidates_review(self):
        review = review_for(self.packet, approved=True)
        packet = copy.deepcopy(self.packet)
        packet["records"][0]["content"] += " changed"
        with self.assertRaisesRegex(AuditError, "exact candidate packet"):
            validate_candidate_decisions(packet, review)
        review["evaluation_authorization"]["content_sha256s"][self.packet["records"][0]["id"]] = "wrong"
        with self.assertRaisesRegex(AuditError, "content digests"):
            validate_candidate_decisions(self.packet, review)

    def test_synthetic_review_cannot_be_reused_on_a_real_packet(self):
        review = review_for(self.packet, approved=True)
        packet = copy.deepcopy(self.packet)
        packet["synthetic"] = False
        review["packet_sha256"] = digest(packet)
        with self.assertRaisesRegex(AuditError, "Synthetic review scope mismatch"):
            validate_candidate_decisions(packet, review)

    def test_confirmed_finding_requires_reason_and_expected_behavior(self):
        review = review_for(self.packet)
        review["decisions"][0]["status"] = "confirmed"
        with self.assertRaisesRegex(AuditError, "require a reason"):
            validate_candidate_decisions(self.packet, review)
        review["decisions"][0]["reason"] = "Complete synthetic evidence supports it."
        with self.assertRaisesRegex(AuditError, "expected behavior"):
            validate_candidate_decisions(self.packet, review)
        review["decisions"][0]["expected_behavior"] = "Request the missing permission before retrying."
        result = validate_candidate_decisions(self.packet, review)
        self.assertEqual(result["status"], "review_only", "Confirming a finding cannot grant evaluation permission.")

    def test_html_is_self_contained_and_record_content_cannot_break_out_of_json(self):
        self.packet["records"][0]["content"] = '</script><img src="https://invalid.example/private"><script>alert(1)</script>'
        page = render_review_page(self.packet)
        document = Document(page)
        self.assertEqual(len([tag for tag, attrs in document.tags if tag == "script"]), 2)
        self.assertFalse(any(tag in ("img", "iframe", "link") for tag, attrs in document.tags))
        self.assertFalse(any(tag == "script" and "src" in attrs for tag, attrs in document.tags))
        policies = [attrs["content"] for tag, attrs in document.tags if tag == "meta"
                    and attrs.get("http-equiv") == "Content-Security-Policy"]
        self.assertIn("connect-src 'none'", policies[0])
        self.assertNotIn('<img src="https://invalid.example/private">', page)

    def test_cli_creates_page_and_applies_review_without_overwriting(self):
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            page = directory / "review.html"
            command = [sys.executable, str(ROOT / "decision-audit.py"), "review-page",
                       str(ROOT / "examples/synthetic-review-packet.json"), "--output", str(page)]
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            before = page.read_bytes()
            repeated = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(repeated.returncode, 2)
            self.assertEqual(page.read_bytes(), before)
            review = directory / "review.json"
            review.write_text(json.dumps(review_for(self.packet)))
            applied = subprocess.run([sys.executable, str(ROOT / "decision-audit.py"), "apply-candidate-review",
                                      str(ROOT / "examples/synthetic-review-packet.json"), str(review)],
                                     capture_output=True, text=True)
            self.assertEqual(applied.returncode, 0, applied.stderr)
            self.assertEqual(json.loads(applied.stdout)["status"], "review_only")


if __name__ == "__main__":
    unittest.main()
