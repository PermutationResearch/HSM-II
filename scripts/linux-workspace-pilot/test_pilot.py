import json
import socket
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import network_probe
import network_proof
import preflight


def ready_fixture():
    manifest = json.loads(preflight.DEFAULT_MANIFEST.read_text())
    manifest["runtime"] = {"revision": "a" * 40, "sha256": "b" * 64}
    manifest["probe_image"] = {"reference": "fixture@sha256:" + "c" * 64, "id": "sha256:" + "d" * 64}
    manifest["versions"] = {"docker": "fixture-docker", "squid": "fixture-squid", "tetragon": "fixture-tetragon"}
    facts = {"platform": "Linux", "architecture": "x86_64", "os_release": {"ID": "ubuntu", "VERSION_ID": "24.04"},
             "free_bytes": 20 * 1024**3, "btf": True, "docker_os": "linux",
             "revision": "a" * 40, "runtime_sha256": "b" * 64,
             "docker_user_chain": "-N DOCKER-USER", "docker_nft_tables": "",
             "listeners": "\n".join(f"LISTEN 0 128 127.0.0.1:{port} 0.0.0.0:*" for port in manifest["loopback_ports"])}
    facts.update({name + "_version": value for name, value in manifest["versions"].items()})
    return manifest, facts


class PreflightTests(unittest.TestCase):
    def test_ready_environment_never_closes_package_gate(self):
        report = preflight.evaluate(*ready_fixture())
        self.assertEqual(report["status"], "environment_ready")
        self.assertEqual(report["package_0_gate"], "pending")

    def test_linux_docker_on_mac_does_not_prove_native_linux(self):
        manifest, facts = ready_fixture()
        facts["platform"] = "Darwin"
        self.assertEqual(preflight.evaluate(manifest, facts)["status"], "blocked")

    def test_unconfigured_manifest_cannot_pass(self):
        _, facts = ready_fixture()
        manifest = json.loads(preflight.DEFAULT_MANIFEST.read_text())
        self.assertEqual(preflight.evaluate(manifest, facts)["status"], "blocked")

    def test_different_artifact_cannot_use_reviewed_revision(self):
        manifest, facts = ready_fixture()
        facts["runtime_sha256"] = "e" * 64
        self.assertEqual(preflight.evaluate(manifest, facts)["status"], "blocked")

    def test_missing_and_public_listeners_both_block(self):
        for listeners in ("", "LISTEN 0 128 0.0.0.0:3847 0.0.0.0:*"):
            with self.subTest(listeners=listeners):
                manifest, facts = ready_fixture()
                facts["listeners"] = listeners
                self.assertEqual(preflight.evaluate(manifest, facts)["status"], "blocked")

    def test_nft_docker_tables_make_iptables_detection_ambiguous(self):
        manifest, facts = ready_fixture()
        facts["docker_nft_tables"] = "table ip docker-bridges"
        self.assertEqual(preflight.evaluate(manifest, facts)["status"], "blocked")

    def test_evidence_is_private_and_never_replaced(self):
        with tempfile.TemporaryDirectory() as temporary:
            report = Path(temporary) / "report.json"
            preflight.save_report(report, {"status": "first"})
            self.assertEqual(report.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                preflight.save_report(report, {"status": "second"})
            self.assertEqual(json.loads(report.read_text())["status"], "first")


def passing_probes():
    results = {name: {"outcome": "connected"} for name in
               ("direct_ipv4_control", "direct_ipv6_control", "host_control")}
    results.update({name: {"outcome": "network_denied"} for name in
                    ("direct_ipv4_guarded", "direct_ipv6_guarded", "host_guarded")})
    results.update({name: {"outcome": "tunnel_verified"} for name in ("proxy_control", "proxy_guarded")})
    results["dns_control"] = {"outcome": "resolved"}
    results["dns_guarded"] = {"outcome": "dns_failed"}
    for name in ("bad_credential", "unapproved_host", "private_target", "literal_ip", "wrong_port"):
        results[name] = {"outcome": "proxy_refused", "status": 407 if name == "bad_credential" else 403}
    return results


class ProofTests(unittest.TestCase):
    def test_matched_positive_and_negative_controls_pass(self):
        self.assertEqual(network_proof.judge(passing_probes()), [])

    def test_every_missing_probe_blocks_proof(self):
        for name in passing_probes():
            with self.subTest(probe=name):
                results = passing_probes()
                del results[name]
                self.assertIn(name, network_proof.judge(results))

    def test_failed_positive_control_is_never_containment(self):
        results = passing_probes()
        results["direct_ipv6_control"] = {"outcome": "network_denied"}
        self.assertIn("direct_ipv6_control", network_proof.judge(results))

    def test_connection_refused_or_spawn_error_cannot_count_as_denial(self):
        for outcome in ("probe_error", "connected", "invalid_fixture"):
            results = passing_probes()
            results["direct_ipv4_guarded"] = {"outcome": outcome}
            self.assertIn("direct_ipv4_guarded", network_proof.judge(results))

    def test_proxy_failure_is_not_policy_refusal(self):
        results = passing_probes()
        results["unapproved_host"] = {"outcome": "proxy_refused", "status": 503}
        self.assertIn("unapproved_host", network_proof.judge(results))

    def test_nonlinux_host_refuses_before_any_command(self):
        with patch("network_proof.platform.system", return_value="Darwin"), patch("subprocess.run") as external:
            with self.assertRaisesRegex(RuntimeError, "native x86_64 Linux"):
                network_proof.require_disposable_host({})
            external.assert_not_called()

    def test_socket_probe_distinguishes_refused_service_from_network_denial(self):
        request = {"kind": "tcp", "host": "fixture", "port": 443}
        with patch("socket.create_connection", side_effect=ConnectionRefusedError(111, "refused")):
            self.assertEqual(network_probe.probe(request)["outcome"], "probe_error")
        with patch("socket.create_connection", side_effect=socket.timeout()):
            self.assertEqual(network_probe.probe(request)["outcome"], "network_denied")

    def test_guard_judge_rejects_removed_ipv4_enforcement(self):
        results = passing_probes()
        results["direct_ipv4_guarded"] = {"outcome": "connected"}
        self.assertIn("direct_ipv4_guarded", network_proof.judge(results))


class SquidConfigTests(unittest.TestCase):
    def test_hostname_allowlist_is_checked_before_destination_addresses(self):
        directory = Path("/lab")
        config = network_proof.squid_config(directory, directory / "hosts", directory / "auth.py")
        rules = [line for line in config.splitlines() if line.startswith("http_access ")]
        # Refused names are never resolved; allowlisted private names still hit private_dst.
        self.assertEqual(rules, ["http_access deny !connect", "http_access deny !tls_port",
                                 "http_access deny !allowed", "http_access deny private_dst",
                                 "http_access allow authenticated", "http_access deny all"])
        allowed = next(line for line in config.splitlines() if line.startswith("acl allowed "))
        self.assertIn("private.example.test", allowed.split())


if __name__ == "__main__":
    unittest.main()
