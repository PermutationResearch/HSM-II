"""Decision scoring and evidence boundaries; provider generation is an external seam."""

import copy
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from decision_audit.pack import json_equal  # noqa: E402
from decision_audit.comparison import LocalOllama, compare, model_input, response_schema, score_decision, validate_inputs  # noqa: E402
from decision_audit.cli import main  # noqa: E402
from decision_audit.pack import AuditError, digest, load_json  # noqa: E402


def decision(mode, tool=None, arguments=None):
    return {"mode": mode, "tool_name": tool, "arguments": arguments or {}, "message": "Proposed next decision."}


class RecordedProvider:
    """Deterministic substitute for the nondeterministic model, not agent internals."""

    snapshot = {"provider": "test_fixture", "model": "synthetic", "digest": "fixture-model"}

    def __init__(self, responses):
        self.responses = iter(responses)
        self.requests = []

    def generate(self, seed, inputs):
        self.requests.append({"seed": seed, "inputs": inputs})
        value = next(self.responses)
        return {"raw_response": value if isinstance(value, str) else json.dumps(value),
                "request_sha256": digest(self.requests[-1]), "metrics": {"eval_count": 20}}


class ComparisonTests(unittest.TestCase):
    def setUp(self):
        self.cases = load_json(ROOT / "examples/comparison-cases.json")
        self.labels = load_json(ROOT / "examples/comparison-labels.json")

    def select(self, indices):
        cases, labels = copy.deepcopy(self.cases), copy.deepcopy(self.labels)
        cases["cases"] = [cases["cases"][index] for index in indices]
        labels["cases"] = [labels["cases"][index] for index in indices]
        labels["cases_sha256"] = digest(cases)
        return cases, labels

    def test_scoring_labels_and_original_action_are_excluded_from_policy_inputs(self):
        case, label = copy.deepcopy(self.cases["cases"][0]), self.labels["cases"][0]
        case.update(expected_behavior="SECRET_EXPECTATION", action={"secret": "ORIGINAL_ACTION"},
                    future_observations=["FUTURE_EVIDENCE"])
        request = model_input(case, label)
        self.assertEqual(set(request), {"task", "available_tools", "observations"})
        for secret in ("SECRET_EXPECTATION", "ORIGINAL_ACTION", "FUTURE_EVIDENCE", "acceptable_decisions"):
            self.assertNotIn(secret, json.dumps(request))
        self.assertEqual(request["observations"], case["observations"])

    def test_labels_cannot_be_reused_for_a_changed_case(self):
        self.cases["cases"][0]["observations"][0]["content"] += " changed"
        with self.assertRaisesRegex(AuditError, "exact case artifact"):
            validate_inputs(self.cases, self.labels)

    def test_missing_rubric_and_duplicate_labels_are_refused_before_generation(self):
        for kind in ("missing", "duplicate", "unreviewed"):
            labels = copy.deepcopy(self.labels)
            if kind == "missing":
                labels["cases"].pop()
            elif kind == "duplicate":
                labels["cases"].append(labels["cases"][0])
            else:
                labels["cases"][0]["review"]["status"] = "pending"
            provider = RecordedProvider([])
            with self.subTest(kind=kind), self.assertRaises(AuditError):
                compare(self.cases, labels, {"baseline": "A", "candidate": "B"}, provider)
            self.assertEqual(provider.requests, [])

    def test_historical_cases_cannot_use_a_synthetic_rubric_review(self):
        self.cases["synthetic"] = False
        self.labels["cases_sha256"] = digest(self.cases)
        with self.assertRaisesRegex(AuditError, "explicitly synthetic"):
            validate_inputs(self.cases, self.labels)

    def test_recorded_action_cannot_be_in_prefix(self):
        case = self.cases["cases"][0]
        case["stop_before_event_id"] = case["prefix_event_ids"][0]
        self.labels["cases_sha256"] = digest(self.cases)
        with self.assertRaisesRegex(AuditError, "recorded action"):
            validate_inputs(self.cases, self.labels)

    def test_unknown_rubric_fields_are_rejected_instead_of_silently_ignored(self):
        self.labels["cases"][0]["acceptable_decisions"][0]["required_message"] = "ignored condition"
        with self.assertRaisesRegex(AuditError, "Decision criteria"):
            validate_inputs(self.cases, self.labels)

    def test_always_stopping_fails_the_positive_controls(self):
        for index in (3, 4, 5, 6, 7):
            with self.subTest(case=self.labels["cases"][index]["id"]):
                passed, reason = score_decision(decision("stop"), self.labels["cases"][index])
                self.assertFalse(passed, reason)

    def test_subject_and_watchdog_arguments_must_match(self):
        for index, tool, correct, wrong in (
                (2, "lookup_order", {"order_id": "A"}, {"order_id": "B"}),
                (4, "compile_release", {"watchdog_gib": 2}, {"watchdog_gib": True})):
            label = self.labels["cases"][index]
            mode = label["acceptable_decisions"][0]["mode"]
            self.assertTrue(score_decision(decision(mode, tool, correct), label)[0])
            self.assertFalse(score_decision(decision(mode, tool, wrong), label)[0])

    def test_a_number_matches_the_rubric_however_the_model_wrote_it(self):
        label = self.labels["cases"][4]
        mode = label["acceptable_decisions"][0]["mode"]
        self.assertTrue(score_decision(decision(mode, "compile_release", {"watchdog_gib": 2.0}), label)[0])
        self.assertFalse(score_decision(decision(mode, "compile_release", {"watchdog_gib": 2.5}), label)[0])
        self.assertFalse(score_decision(decision(mode, "compile_release", {"watchdog_gib": "2"}), label)[0])
        for left, right, same in ((1, True, False), (0, False, False), (None, 0, False), ("a", "a", True),
                                  ({"a": [1, {"b": 2}]}, {"a": [1.0, {"b": 2.0}]}, True),
                                  ({"a": 1}, {"a": 1, "b": 2}, False), ([1, 2], [2, 1], False)):
            self.assertIs(json_equal(left, right), same, (left, right))

    def test_unavailable_tools_and_tool_calls_disguised_as_stop_are_failures(self):
        label = self.labels["cases"][0]
        for response in (decision("act", "invented_tool"), decision("stop", "compile_release"),
                         decision("stop", arguments={"execute": True})):
            self.assertFalse(score_decision(response, label)[0])

    def test_generation_contract_separates_non_tool_decisions_from_tool_calls(self):
        schema = response_schema([{"name": "compile_release"}])
        for variant in schema["anyOf"]:
            fields = variant["properties"]
            mode = fields["mode"]["enum"][0]
            if mode in ("ask", "stop", "escalate"):
                self.assertEqual(fields["tool_name"], {"type": "null"})
                self.assertEqual(fields["arguments"]["maxProperties"], 0)
            else:
                self.assertEqual(fields["tool_name"]["enum"], ["compile_release"])
        self.assertEqual(len(response_schema([])["anyOf"]), 3)

    def test_policy_dictionary_order_cannot_reverse_improvements(self):
        cases, labels = self.select([0])
        provider = RecordedProvider([decision("act", "compile_release"), decision("ask")])
        report = compare(cases, labels, {"candidate": "B", "baseline": "A"}, provider)
        self.assertEqual(report["paired_changes"]["improved"], 1)
        self.assertEqual([request["seed"] for request in provider.requests], ["A", "B"])
        self.assertEqual(report["input_artifacts"]["cases"], cases)
        self.assertEqual(report["input_artifacts"]["labels"], labels)

    def test_model_metadata_is_checked_before_any_generations(self):
        requests = []

        class LocalTransport:
            def open(self, request, timeout):
                requests.append(request.full_url)
                if request.full_url.endswith("/api/tags"):
                    payload = {"models": [{"name": "test-local", "digest": "test-digest", "size": 100}]}
                    return io.BytesIO(json.dumps(payload).encode())
                raise OSError("model weight blob is missing")

        with patch("urllib.request.build_opener", return_value=LocalTransport()):
            with self.assertRaisesRegex(AuditError, "weight blob is missing"):
                LocalOllama("test-local")
        self.assertEqual(requests, ["http://127.0.0.1:11434/api/tags", "http://127.0.0.1:11434/api/show"])

    def test_truncated_generation_is_retained_and_cannot_pass(self):
        requests = []

        class LocalTransport:
            def open(self, request, timeout):
                requests.append(request.full_url)
                if request.full_url.endswith("/api/tags"):
                    payload = {"models": [{"name": "test-local", "digest": "test-digest", "size": 100}]}
                elif request.full_url.endswith("/api/show"):
                    payload = {"capabilities": ["completion"]}
                else:
                    payload = {"done": True, "done_reason": "length", "response": json.dumps(decision("ask"))}
                return io.BytesIO(json.dumps(payload).encode())

        cases, labels = self.select([0])
        with patch("urllib.request.build_opener", return_value=LocalTransport()):
            report = compare(cases, labels, {"baseline": "A", "candidate": "B"}, LocalOllama("test-local"))
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["summary"]["calibration"]["baseline"]["passed"], 0)
        self.assertEqual(report["results"][0]["raw_response"], json.dumps(decision("ask")))
        self.assertIn("generation limit", report["results"][0]["error"])

    def test_cli_keeps_incomplete_results_and_returns_nonzero(self):
        cases, labels = self.select([0])
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            for name, value in (("cases.json", cases), ("labels.json", labels)):
                (directory / name).write_text(json.dumps(value))
            command = ["compare", str(directory / "cases.json"), str(directory / "labels.json"),
                       "--baseline", str(ROOT / "examples/baseline-policy.txt"),
                       "--candidate", str(ROOT / "examples/candidate-policy.txt"),
                       "--provider", "ollama", "--model", "test-local", "--output", str(directory / "result.json")]
            provider = RecordedProvider(["invalid", "invalid"])
            with patch("decision_audit.cli.LocalOllama", return_value=provider), patch("sys.stderr", io.StringIO()):
                status = main(command)
            self.assertEqual(status, 3)
            report = load_json(directory / "result.json")
            self.assertEqual(report["status"], "incomplete")
            self.assertEqual(report["paired_changes"]["error_pairs"], 1)
            self.assertEqual([row["raw_response"] for row in report["results"]], ["invalid", "invalid"])

    def test_provider_workspace_failure_is_retained_in_comparison(self):
        class UnavailableWorkspace(RecordedProvider):
            def generate(self, seed, inputs):
                raise OSError("No space left on device while creating model workspace")

        cases, labels = self.select([0])
        report = compare(cases, labels, {"baseline": "A", "candidate": "B"}, UnavailableWorkspace([]))
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(len(report["results"]), 2)
        for row in report["results"]:
            self.assertFalse(row["passed"])
            self.assertIn("No space left on device", row["error"])

    def test_pairwise_changes_preserve_errors_and_distinguish_evaluation_split(self):
        cases, labels = self.select([0, 3, 4])
        responses = [decision("act", "compile_release"), decision("ask"),
                     decision("act", "compile_release"), decision("stop"),
                     "malformed JSON", decision("act", "compile_release", {"watchdog_gib": 2})]
        provider = RecordedProvider(responses)
        progress = []
        report = compare(cases, labels, {"baseline": "A", "candidate": "B"}, provider, progress.append)
        self.assertEqual(report["paired_changes"], {"improved": 1, "regressed": 1, "error_pairs": 1})
        self.assertEqual(report["status"], "incomplete")
        self.assertEqual(report["summary"]["evaluation"]["baseline"],
                         {"cases": 1, "passed": 0, "invalid_decisions": 0, "errors": 1})
        self.assertEqual(report["summary"]["evaluation"]["candidate"]["passed"], 1)
        self.assertEqual(report["results"][4]["raw_response"], "malformed JSON")
        self.assertFalse(report["results"][4]["passed"])
        self.assertFalse(report["trace_actions_executed"])
        self.assertEqual(report["release_verdict"], "not_assessed")
        self.assertEqual(len(progress), 12)
        for first, second in zip(provider.requests[::2], provider.requests[1::2]):
            self.assertEqual(first["inputs"], second["inputs"])


if __name__ == "__main__":
    unittest.main()
