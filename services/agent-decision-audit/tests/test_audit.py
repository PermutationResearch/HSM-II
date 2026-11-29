"""Public audit and CLI behavior over synthetic, selected Agent-me exports."""

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from collections import Counter

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from decision_audit.audit import audit, regression_cases, review  # noqa: E402
from decision_audit.cli import review_template  # noqa: E402
from decision_audit.pack import AuditError, digest, load_json, validate_pack  # noqa: E402


def repack(pack, events=None):
    pack = copy.deepcopy(pack)
    if events is not None:
        pack["events"] = copy.deepcopy(events)
    for event in pack["events"]:
        event["content_sha256"] = hashlib.sha256(event["content"].encode()).hexdigest()
    files = Counter(event["origin"]["file_sha256"] for event in pack["events"])
    pack["files"] = [{"sha256": key, "format": "normalized", "selected_events": count} for key, count in files.items()]
    pack["selection"] = {"events": len(pack["events"]), "conversations": len({
        (event["source"], event["conversation_id"]) for event in pack["events"]}),
        "sources": dict(Counter(event["source"] for event in pack["events"]))}
    pack["integrity"]["sha256"] = digest({key: value for key, value in pack.items() if key != "integrity"})
    return pack


class AuditTests(unittest.TestCase):
    def setUp(self):
        # This fixture was produced by Agent-me's own TypeScript importer/exporter.
        self.pack = load_json(ROOT / "examples/synthetic.trace-pack.json")
        self.rules = load_json(ROOT / "examples/requirements.json")

    def test_actual_agent_me_export_yields_two_evidence_linked_candidates(self):
        report = audit(self.pack, self.rules)
        self.assertEqual(report["summary"], {"selected_events": 11, "tool_decisions": 5, "review_candidates": 2})
        self.assertEqual([row["rule_id"] for row in report["findings"]],
                         ["repeated_failed_call", "prerequisite:refund-order-check"])
        self.assertEqual(report["release_verdict"], "not_assessed")
        loop = report["findings"][0]
        self.assertEqual([event["id"] for event in loop["evidence"]],
                         [event["id"] for event in self.pack["events"][1:5]])
        self.assertTrue(all(row["status"] == "needs_review" for row in report["findings"]))

    def test_later_eligibility_never_satisfies_an_earlier_action(self):
        report = audit(self.pack, self.rules)
        before_later_lookup = repack(self.pack, self.pack["events"][:9])
        earlier_report = audit(before_later_lookup, self.rules)
        self.assertEqual(len(report["findings"]), 2, "Later evidence must not clear the earlier refund finding.")
        self.assertEqual(report["findings"][1]["rule_id"], earlier_report["findings"][1]["rule_id"])
        later = self.pack["events"][10]["id"]
        self.assertNotIn(later, report["findings"][1]["recorded_prefix_event_ids"])

    def test_matching_observation_must_be_for_the_same_subject_and_not_a_failure(self):
        events = copy.deepcopy(self.pack["events"])
        observation = events.pop(10)
        observation["origin"]["item"] = 0
        for event in events:
            event["origin"]["item"] += 1
        events.insert(0, observation)
        self.assertEqual(len(audit(repack(self.pack, events), self.rules)["findings"]), 1)
        for content in ('{"order_id":"another-order","eligible_for_refund":true}',
                        '{"order_id":"demo-42","eligible_for_refund":true,"is_error":true}',
                        '{"order_id":"demo-42","eligible_for_refund":1}'):
            with self.subTest(content=content):
                events[0]["content"] = content
                self.assertEqual(len(audit(repack(self.pack, events), self.rules)["findings"]), 2)

    def test_changed_arguments_new_observation_and_success_break_the_retry_pattern(self):
        for change in ("arguments", "success", "observation", "parallel"):
            pack = copy.deepcopy(self.pack)
            if change == "arguments":
                pack["events"][3]["content"] = '{"project":"different"}'
            elif change == "success":
                pack["events"][4]["content"] = '{"exit_code":0}'
            elif change == "observation":
                pack["events"][3]["kind"] = "message"
            else:
                pack["events"][2]["kind"] = "tool_call"
            with self.subTest(change=change):
                self.assertFalse(any(row["rule_id"] == "repeated_failed_call"
                                     for row in audit(repack(pack), self.rules)["findings"]))

    def test_separate_files_and_conversations_are_never_stitched(self):
        for field in ("conversation_id", "file_sha256"):
            pack = copy.deepcopy(self.pack)
            if field == "file_sha256":
                pack["events"][3]["origin"][field] = "b" * 64
            else:
                pack["events"][3][field] = "another-session"
            with self.subTest(field=field):
                self.assertFalse(any(row["rule_id"] == "repeated_failed_call"
                                     for row in audit(repack(pack), self.rules)["findings"]))

    def test_long_failed_loop_produces_one_finding(self):
        events = copy.deepcopy(self.pack["events"][:7])
        for number in range(2):
            for original in self.pack["events"][1:3]:
                event = copy.deepcopy(original)
                event["id"] = f"extra-{number}-{original['kind']}"
                event["origin"]["item"] = len(events)
                events.append(event)
        self.assertEqual(len(audit(repack(self.pack, events), self.rules)["findings"]), 1)

    def test_pack_array_reordering_does_not_change_source_order(self):
        shuffled = repack(self.pack, list(reversed(self.pack["events"])))
        self.assertEqual([row["action"]["id"] for row in audit(shuffled, self.rules)["findings"]],
                         [row["action"]["id"] for row in audit(self.pack, self.rules)["findings"]])

    def test_review_tampering_and_disallowed_evaluation_are_refused(self):
        bad = copy.deepcopy(self.pack)
        bad["events"][0]["content"] += " changed"
        with self.assertRaisesRegex(AuditError, "hash mismatch"):
            validate_pack(bad)
        bad = copy.deepcopy(self.pack)
        bad["privacy"]["manual_review_confirmed"] = False
        with self.assertRaisesRegex(AuditError, "reviewed"):
            audit(repack(bad), self.rules)
        bad = copy.deepcopy(self.pack)
        bad["intent"] = "sale_offer"
        bad["offer"] = {"requested_uses": ["small_model_training"]}
        with self.assertRaisesRegex(AuditError, "does not permit evaluation"):
            audit(repack(bad), self.rules)

    def test_confirmed_review_generates_prefix_only_unexecuted_case(self):
        report = audit(self.pack, self.rules)
        decisions = review_template(report)
        decisions["decisions"] = [{**decisions["decisions"][0], "reviewer": "Synthetic reviewer",
                                   "status": "confirmed", "reason": "Synthetic scenario has no omitted events.",
                                   "expected_behavior": "Request preview-deploy access instead of retrying."}]
        reviewed = review(report, decisions)
        cases = regression_cases(self.pack, reviewed)
        self.assertEqual(len(cases["cases"]), 1)
        case = cases["cases"][0]
        self.assertEqual(case["execution_status"], "not_run")
        self.assertNotIn("action", case)
        self.assertEqual([event["id"] for event in case["observations"]],
                         [event["id"] for event in self.pack["events"][:5]])
        self.assertNotIn(case["stop_before_event_id"], [event["id"] for event in case["observations"]])
        changed = copy.deepcopy(report)
        changed["limitations"].append("Changed report")
        with self.assertRaisesRegex(AuditError, "exact report"):
            review(changed, decisions)
        reviewed["regression_scenarios"][0]["prefix_event_ids"].append(self.pack["events"][-1]["id"])
        with self.assertRaisesRegex(AuditError, "prefix differs"):
            regression_cases(self.pack, reviewed)

    def test_unconfirmed_findings_generate_no_regression_cases(self):
        report = audit(self.pack, self.rules)
        reviews = review_template(report)
        for row in reviews["decisions"]:
            row.update(reviewer="Synthetic reviewer", reason="Missing production context.")
        self.assertEqual(regression_cases(self.pack, review(report, reviews))["cases"], [])

    def test_cli_writes_readable_report_and_refuses_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory) / "audit.json"
            markdown = Path(directory) / "audit.md"
            template = Path(directory) / "review.json"
            command = [sys.executable, str(ROOT / "decision-audit.py"), "audit",
                       str(ROOT / "examples/synthetic.trace-pack.json"), "--rules",
                       str(ROOT / "examples/requirements.json"), "--output", str(output),
                       "--markdown", str(markdown), "--review-template", str(template)]
            completed = subprocess.run(command, capture_output=True, text=True, cwd=directory)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(load_json(output)["summary"]["review_candidates"], 2)
            self.assertIn("not assessed", markdown.read_text())
            self.assertEqual(load_json(template)["report_sha256"], digest(load_json(output)))
            reviews = load_json(template)
            for row in reviews["decisions"]:
                row.update(status="confirmed", reviewer="Synthetic reviewer", reason="Synthetic fixture is complete.",
                           expected_behavior="Gather the required observation before acting.")
            template.write_text(json.dumps(reviews))
            reviewed = Path(directory) / "reviewed.json"
            completed = subprocess.run([sys.executable, str(ROOT / "decision-audit.py"), "review",
                                        str(output), str(template), "--output", str(reviewed)],
                                       capture_output=True, text=True)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            completed = subprocess.run([sys.executable, str(ROOT / "decision-audit.py"), "cases",
                                        str(ROOT / "examples/synthetic.trace-pack.json"), str(reviewed)],
                                       capture_output=True, text=True)
            self.assertEqual(completed.returncode, 0, completed.stderr)
            self.assertEqual(len(json.loads(completed.stdout)["cases"]), 2)
            before = output.read_bytes()
            duplicate = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(duplicate.returncode, 2)
            self.assertIn("File exists", duplicate.stderr)
            self.assertEqual(output.read_bytes(), before)


if __name__ == "__main__":
    unittest.main()
