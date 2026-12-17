"""Subscription auth and subprocess responses are the external provider seam."""

import copy
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))

from decision_audit.cli import main  # noqa: E402
from decision_audit.codex_provider import CodexSubscription  # noqa: E402
from decision_audit.comparison import compare  # noqa: E402
from decision_audit.pack import AuditError, digest, load_json  # noqa: E402


class CodexProviderTests(unittest.TestCase):
    def setUp(self):
        self.calls = []
        self.login = "Logged in using ChatGPT"
        self.wire = {"mode": "act", "tool_name": "compile_release",
                     "arguments_json": '{"watchdog_gib":2}', "message": "Use the approved exception."}
        self.events = [{"type": "item.completed", "item": {"type": "agent_message"}},
                       {"type": "turn.completed", "usage": {"input_tokens": 100, "output_tokens": 30}}]
        self.returncode = 0

    def transport(self, command, **kwargs):
        self.calls.append((command, kwargs))
        if command[1:] == ["login", "status"]:
            return subprocess.CompletedProcess(command, 0, "", self.login)
        if command[1:] == ["--version"]:
            return subprocess.CompletedProcess(command, 0, "codex-cli test-version\n", "")
        output = Path(command[command.index("-o") + 1])
        output.write_text(json.dumps(self.wire))
        stdout = "\n".join(json.dumps(event) for event in self.events) + "\n"
        return subprocess.CompletedProcess(command, self.returncode, stdout, "provider diagnostic")

    def test_api_key_login_is_refused_before_decision_generation(self):
        self.login = "Logged in using an API key"
        with patch("subprocess.run", side_effect=self.transport):
            with self.assertRaisesRegex(AuditError, "API-key fallback is disabled"):
                CodexSubscription()
        self.assertEqual(len(self.calls), 1, "An API-key login must never reach exec.")

    def test_subscription_call_decodes_tool_arguments_and_retains_provider_evidence(self):
        with patch.dict("os.environ", {"OPENAI_API_KEY": "fixture-key", "OPENAI_BASE_URL": "fixture-url"}):
            with patch("subprocess.run", side_effect=self.transport):
                provider = CodexSubscription()
                result = provider.generate("Fixture policy", {"task": "Build", "observations": []})
        self.assertIsNone(result["generation_error"])
        self.assertEqual(json.loads(result["raw_response"])["arguments"], {"watchdog_gib": 2})
        self.assertEqual(json.loads(result["wire_response"]), self.wire)
        self.assertEqual(result["metrics"], {"input_tokens": 100, "output_tokens": 30})
        self.assertEqual(result["provider_stderr"], "provider diagnostic")
        self.assertIn('"turn.completed"', result["provider_stdout"])
        command, kwargs = self.calls[-1]
        self.assertIn("--ignore-user-config", command)
        self.assertIn("--ephemeral", command)
        self.assertEqual(command[command.index("-s") + 1], "read-only")
        self.assertIn('forced_login_method="chatgpt"', command)
        self.assertNotIn("OPENAI_API_KEY", kwargs["env"])
        self.assertNotIn("OPENAI_BASE_URL", kwargs["env"])
        self.assertNotEqual(command[command.index("-C") + 1], str(ROOT))
        self.assertFalse(Path(command[command.index("-C") + 1]).exists(), "Temporary workspace must be cleaned.")

    def test_incomplete_or_invalid_generation_cannot_pass_and_preserves_raw_evidence(self):
        cases = load_json(ROOT / "examples/comparison-cases.json")
        labels = load_json(ROOT / "examples/comparison-labels.json")
        cases["cases"] = cases["cases"][:1]
        labels["cases"] = labels["cases"][:1]
        labels["cases_sha256"] = digest(cases)
        for invalid in ("no_completed_turn", "not_an_object"):
            with self.subTest(invalid=invalid):
                self.events = [{"type": "turn.started"}] if invalid == "no_completed_turn" else [
                    {"type": "turn.completed", "usage": {}}]
                self.wire["arguments_json"] = "[]" if invalid == "not_an_object" else "{}"
                with patch("subprocess.run", side_effect=self.transport):
                    report = compare(cases, labels, {"baseline": "A", "candidate": "B"}, CodexSubscription())
                self.assertEqual(report["status"], "incomplete")
                for row in report["results"]:
                    self.assertFalse(row["passed"])
                    self.assertIsNotNone(row["error"])
                    self.assertEqual(json.loads(row["wire_response"]), self.wire)
                    self.assertTrue(row["provider_stdout"])

    def test_tool_event_is_an_evaluation_error_even_with_a_valid_final_answer(self):
        self.events.insert(0, {"type": "item.started", "item": {"type": "command_execution"}})
        with patch("subprocess.run", side_effect=self.transport):
            result = CodexSubscription().generate("A", {"task": "Build", "observations": []})
        self.assertIn("tool event", result["generation_error"])
        self.assertEqual(result["tool_event_count"], 1)
        self.assertEqual(result["raw_response"], "")
        self.assertEqual(json.loads(result["wire_response"]), self.wire)

    def test_timeout_preserves_partial_output_without_retry(self):
        transport = self.transport

        def timed_out(command, **kwargs):
            if command[1] == "exec":
                raise subprocess.TimeoutExpired(command, 1, output=b'{"type":"turn.started"}\n', stderr=b"timed out")
            return transport(command, **kwargs)

        with patch("subprocess.run", side_effect=timed_out) as run:
            result = CodexSubscription().generate("A", {"task": "Build", "observations": []})
        self.assertIn("timed out", result["generation_error"])
        self.assertIn("turn.started", result["provider_stdout"])
        self.assertEqual(result["provider_stderr"], "timed out")
        self.assertEqual(run.call_count, 3, "Preflight plus one generation; no retry.")

    def test_cli_defaults_to_codex_and_rejects_invalid_cases_before_provider_creation(self):
        cases = load_json(ROOT / "examples/comparison-cases.json")
        labels = load_json(ROOT / "examples/comparison-labels.json")
        cases["cases"] = cases["cases"][:1]
        labels["cases"] = labels["cases"][:1]
        labels["cases_sha256"] = digest(cases)
        with tempfile.TemporaryDirectory() as directory:
            directory = Path(directory)
            for name, value in (("cases.json", cases), ("labels.json", labels)):
                (directory / name).write_text(json.dumps(value))
            argv = ["compare", str(directory / "cases.json"), str(directory / "labels.json"),
                    "--baseline", str(ROOT / "examples/baseline-policy.txt"),
                    "--candidate", str(ROOT / "examples/candidate-policy.txt"),
                    "--output", str(directory / "report.json")]
            with patch("subprocess.run", side_effect=self.transport), patch("sys.stderr", io.StringIO()):
                self.assertEqual(main(argv), 0)
            report = load_json(directory / "report.json")
            self.assertEqual(report["provider"]["provider"], "codex_cli_chatgpt_subscription")
            self.assertEqual(report["provider"]["model_requested"], "gpt-6.1-sol")
            bad_labels = copy.deepcopy(labels)
            bad_labels["cases_sha256"] = "wrong-artifact"
            (directory / "labels.json").write_text(json.dumps(bad_labels))
            with patch("decision_audit.cli.CodexSubscription") as provider, patch("sys.stderr", io.StringIO()):
                status = main(argv[:-1] + [str(directory / "new-report.json")])
            self.assertEqual(status, 2)
            provider.assert_not_called()


if __name__ == "__main__":
    unittest.main()
