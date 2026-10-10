"""Security and evidence boundary tests; these do not exercise real harnesses."""
import base64
import importlib.util
import json
import os
from pathlib import Path
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.error import HTTPError
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location("harness_acceptance", Path(__file__).with_name("company-os-harness-broker-acceptance.py"))
acceptance = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(acceptance)


def admission():
    claims = {"company_id": "company", "principal": "human", "provider": "omp", "model": "openai-codex/explicit", "run_id": "run", "workspace_roots": ["/private/tmp"]}
    encoded = base64.urlsafe_b64encode(json.dumps(claims).encode()).decode().rstrip("=")
    return {"environment": {"COMPANY_OS_BROKER_RUN_GRANT": encoded, "COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE": "unit-test-not-a-real-signature"}}


def entry():
    return {"company_id": "company", "principal": "human", "provider": "omp", "model": "openai-codex/explicit", "scenario": "normal", "prompt": "Bounded acceptance prompt"}


class AcceptanceBoundaryTests(unittest.TestCase):
    def test_ambient_or_different_model_cannot_substitute_for_admission(self):
        request = entry()
        request["model"] = "different"
        with self.assertRaisesRegex(ValueError, "model contradicts"):
            acceptance.claims_for(request, admission())

    def test_fake_adapter_executable_cannot_be_supplied_by_plan(self):
        supplied = admission()
        supplied["environment"]["COMPANY_OS_BROKER_OMP_EXECUTABLE"] = "/tmp/fake-omp"
        with self.assertRaisesRegex(ValueError, "unrelated process environment"):
            acceptance.claims_for(entry(), supplied)

    def test_synthetic_signing_authority_cannot_be_supplied_by_plan(self):
        supplied = admission()
        supplied["environment"]["HSM_RUN_CAPABILITY_VERIFYING_KEY_FILE"] = "/tmp/test-key.pub"
        with self.assertRaisesRegex(ValueError, "unrelated process environment"):
            acceptance.claims_for(entry(), supplied)

    def test_admission_and_plan_must_be_private_regular_files(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "admission.json"
            path.write_text(json.dumps(admission()))
            path.chmod(0o644)
            with self.assertRaisesRegex(ValueError, "private regular"):
                acceptance.private_json(path)
            path.chmod(0o600)
            symlink = Path(directory) / "symlink"
            symlink.symlink_to(path)
            with self.assertRaisesRegex(ValueError, "private regular"):
                acceptance.private_json(symlink)

    def test_protocol_proof_does_not_persist_prompt_credentials_or_model_text(self):
        frame = {"id": 3, "result": {"stopReason": "end_turn", "text": "provider-secret"}, "error": {"code": -1, "message": "bearer-secret"}}
        observed = acceptance.safe_event(frame)
        serialized = json.dumps(observed)
        self.assertNotIn("provider-secret", serialized)
        self.assertNotIn("bearer-secret", serialized)
        self.assertEqual(observed["stop_reason"], "end_turn")

    def test_missing_ledger_credentials_prevent_provider_launch(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "admission.json"
            path.write_text(json.dumps(admission()))
            path.chmod(0o600)
            request = entry()
            request["admission_file"] = str(path)
            with patch.dict(os.environ, {}, clear=True), patch.object(acceptance.subprocess, "Popen") as launch:
                with self.assertRaisesRegex(ValueError, "host-controlled transport"):
                    acceptance.run_entry(request, "http://127.0.0.1:3847")
                launch.assert_not_called()

    def test_remote_plaintext_origin_refuses_before_credentials_leave_host(self):
        credentials = {"HSM_COMPANY_API_BEARER": "synthetic-transport", "HSM_COMPANY_PRINCIPAL_TOKEN": "synthetic-principal"}
        for origin in ("http://example.invalid", "http://localhost.example.invalid"):
            with self.subTest(origin=origin), patch.dict(os.environ, credentials, clear=True), patch.object(acceptance, "build_opener") as opening:
                with self.assertRaisesRegex(ValueError, "HTTPS"):
                    acceptance.ledger_readback(origin, "company", "run")
                opening.assert_not_called()

    def test_ledger_redirect_does_not_forward_credentials_or_launch_provider(self):
        hits = []
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass
            def do_GET(self):
                hits.append(self.path)
                self.send_response(302)
                self.send_header("Location", "/redirect-target")
                self.end_headers()
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            with tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / "admission.json"
                path.write_text(json.dumps(admission()))
                path.chmod(0o600)
                request = entry()
                request["admission_file"] = str(path)
                credentials = {"HSM_COMPANY_API_BEARER": "synthetic-transport", "HSM_COMPANY_PRINCIPAL_TOKEN": "synthetic-principal"}
                with patch.dict(os.environ, credentials, clear=True), patch.object(acceptance.subprocess, "Popen") as launch:
                    with self.assertRaises(HTTPError):
                        acceptance.run_entry(request, f"http://127.0.0.1:{server.server_port}")
                    launch.assert_not_called()
            self.assertEqual(hits, ["/api/company/companies/company/agent-runs/run/story"])
        finally:
            server.shutdown()
            worker.join(timeout=5)
            server.server_close()
            self.assertFalse(worker.is_alive(), "redirect fixture must own and join its server")

    def test_existing_report_cannot_be_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "proof.json"
            acceptance.write_immutable(path, {"status": "blocked"})
            with self.assertRaises(FileExistsError):
                acceptance.write_immutable(path, {"status": "pass"})
            self.assertEqual(json.loads(path.read_text())["status"], "blocked")


if __name__ == "__main__":
    unittest.main()
