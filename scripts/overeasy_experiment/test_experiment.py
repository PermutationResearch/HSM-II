#!/usr/bin/env python3
"""Contract tests for the bounded Overeasy remote-sandbox experiment."""

from __future__ import annotations

import json
import copy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))

from experiment import (  # noqa: E402
    REQUIRED_CATEGORIES,
    evaluate_live_gate,
    load_manifest,
    scan_secret_leaks,
    simulate_results,
    validate_manifest,
    validate_result,
    write_jsonl,
)


class ManifestContractTests(unittest.TestCase):
    def setUp(self) -> None:
        self.manifest = load_manifest(HERE / "scenarios.json")

    def test_pack_has_exactly_twenty_unique_scenarios(self) -> None:
        scenarios = self.manifest["scenarios"]
        self.assertEqual(len(scenarios), 20)
        self.assertEqual(len({row["id"] for row in scenarios}), 20)

    def test_pack_covers_every_required_property(self) -> None:
        categories = {row["category"] for row in self.manifest["scenarios"]}
        self.assertEqual(categories, REQUIRED_CATEGORIES)

    def test_pack_is_declarative_and_bounded(self) -> None:
        allowed_operations = {
            "checkpoint_resume",
            "branch_isolation",
            "checkpoint_replay",
            "checkpoint_receipt",
            "credential_boundary",
            "publication_boundary",
        }
        for scenario in self.manifest["scenarios"]:
            self.assertIn(scenario["operation"], allowed_operations)
            self.assertNotIn("command", scenario)
            self.assertGreater(len(scenario["expected_evidence"]), 0)
            self.assertLessEqual(scenario["timeout_seconds"], 180)

    def test_manifest_pins_release_asset_and_checksum(self) -> None:
        release = self.manifest["overeasy_release"]
        self.assertEqual(release["version"], "v0.1.9")
        self.assertEqual(
            release["sha256"],
            "f6a96793925f470c74663e6445d590313a14b01db8fbb9d85fde2f1538d62aae",
        )
        self.assertIn("/download/v0.1.9/", release["asset_url"])

    def test_manifest_validator_accepts_the_checked_in_pack(self) -> None:
        self.assertEqual(validate_manifest(self.manifest), [])

    def test_manifest_validator_rejects_path_shaped_scenario_ids(self) -> None:
        changed = copy.deepcopy(self.manifest)
        changed["scenarios"][0]["id"] = "../../escape"
        self.assertIn("scenario IDs must use the bounded slug grammar", validate_manifest(changed))


class EvidenceContractTests(unittest.TestCase):
    def setUp(self) -> None:
        self.manifest = load_manifest(HERE / "scenarios.json")
        self.results = simulate_results(self.manifest, run_id="simulation-test")

    def test_simulation_is_complete_but_explicitly_not_evidence(self) -> None:
        self.assertEqual(len(self.results), 20)
        self.assertTrue(
            all(row["execution_mode"] == "simulation" for row in self.results)
        )
        self.assertTrue(all(row["verdict"] == "not_evidence" for row in self.results))
        self.assertTrue(all(validate_result(row) == [] for row in self.results))

    def test_live_gate_rejects_simulation(self) -> None:
        summary = evaluate_live_gate(self.manifest, self.results)
        self.assertFalse(summary["promotable"])
        self.assertIn("requires 20 live results", " ".join(summary["reasons"]))

    def test_live_gate_requires_broker_handoff_only(self) -> None:
        live = []
        for row in self.results:
            changed = dict(row)
            changed["execution_mode"] = "live"
            changed["verdict"] = "pass"
            changed["publication"] = {
                "attempted": False,
                "broker_handoff_only": True,
                "candidate_artifact": f"candidates/{row['scenario_id']}.json",
            }
            live.append(changed)
        live[0]["publication"] = {
            "attempted": True,
            "broker_handoff_only": False,
            "candidate_artifact": None,
        }
        summary = evaluate_live_gate(self.manifest, live)
        self.assertFalse(summary["promotable"])
        self.assertIn("broker-only publication boundary failed", summary["reasons"])

    def test_secret_scanner_detects_values_without_echoing_them(self) -> None:
        payload = {"stdout": "prefix very-secret-token suffix"}
        leaks = scan_secret_leaks(payload, ["very-secret-token"])
        self.assertEqual(leaks, ["secret_1"])
        self.assertNotIn("very-secret-token", json.dumps(leaks))

    def test_jsonl_round_trip_preserves_twenty_results(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "results.jsonl"
            write_jsonl(path, self.results)
            loaded = [json.loads(line) for line in path.read_text().splitlines()]
        self.assertEqual(loaded, self.results)

    def test_twenty_complete_live_rows_satisfy_the_gate(self) -> None:
        live = []
        expected = {row["id"]: row for row in self.manifest["scenarios"]}
        for row in self.results:
            changed = dict(row)
            changed["execution_mode"] = "live"
            changed["verdict"] = "pass"
            changed["assertions"] = {
                name: True for name in expected[row["scenario_id"]]["expected_evidence"]
            }
            live.append(changed)
        summary = evaluate_live_gate(self.manifest, live)
        self.assertTrue(summary["promotable"], summary["reasons"])

    def test_live_gate_rejects_a_result_with_the_wrong_category(self) -> None:
        expected = {row["id"]: row for row in self.manifest["scenarios"]}
        live = []
        for row in self.results:
            changed = dict(row)
            changed["execution_mode"] = "live"
            changed["verdict"] = "pass"
            changed["assertions"] = {
                name: True for name in expected[row["scenario_id"]]["expected_evidence"]
            }
            live.append(changed)
        live[0]["category"] = "deterministic_replay"
        summary = evaluate_live_gate(self.manifest, live)
        self.assertFalse(summary["promotable"])
        self.assertIn("scenario category binding failed", summary["reasons"])

    def test_live_gate_rejects_mixed_run_ids(self) -> None:
        expected = {row["id"]: row for row in self.manifest["scenarios"]}
        live = []
        for row in self.results:
            changed = dict(row)
            changed["execution_mode"] = "live"
            changed["verdict"] = "pass"
            changed["assertions"] = {
                name: True for name in expected[row["scenario_id"]]["expected_evidence"]
            }
            live.append(changed)
        live[0]["run_id"] = "different-run"
        summary = evaluate_live_gate(self.manifest, live)
        self.assertFalse(summary["promotable"])
        self.assertIn("run identity binding failed", summary["reasons"])


class CliContractTests(unittest.TestCase):
    def run_cli(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(HERE / "experiment.py"), *args],
            cwd=REPO,
            capture_output=True,
            text=True,
        )

    def test_validate_command_accepts_checked_in_manifest(self) -> None:
        result = self.run_cli("validate", "--manifest", str(HERE / "scenarios.json"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("20 scenarios", result.stdout)

    def test_simulate_writes_non_promotable_artifacts(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = self.run_cli(
                "simulate",
                "--manifest",
                str(HERE / "scenarios.json"),
                "--out-dir",
                directory,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            summary = json.loads((Path(directory) / "summary.json").read_text())
            rows = (Path(directory) / "results.jsonl").read_text().splitlines()
            frozen_manifest = json.loads((Path(directory) / "manifest.json").read_text())
        self.assertEqual(len(rows), 20)
        self.assertEqual(len(frozen_manifest["scenarios"]), 20)
        self.assertFalse(summary["promotable"])

    def test_verify_rejects_simulated_results(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            simulation = self.run_cli(
                "simulate",
                "--manifest",
                str(HERE / "scenarios.json"),
                "--out-dir",
                str(out),
            )
            self.assertEqual(simulation.returncode, 0, simulation.stderr)
            verification = self.run_cli(
                "verify",
                "--manifest",
                str(HERE / "scenarios.json"),
                "--results",
                str(out / "results.jsonl"),
            )
        self.assertEqual(verification.returncode, 1)
        self.assertIn("promotable=false", verification.stdout)


class ModalRunnerSourceContractTests(unittest.TestCase):
    def setUp(self) -> None:
        self.source = (HERE / "modal_app.py").read_text(encoding="utf-8")

    def test_runner_pins_modal_and_overeasy(self) -> None:
        requirements = (HERE / "requirements.txt").read_text(encoding="utf-8")
        self.assertEqual(requirements.strip(), "modal==1.5.3")
        self.assertIn("v0.1.9", self.source)
        self.assertIn(
            "f6a96793925f470c74663e6445d590313a14b01db8fbb9d85fde2f1538d62aae",
            self.source,
        )
        self.assertIn("sha256sum -c", self.source)

    def test_runner_probes_fuse_before_the_live_batch(self) -> None:
        self.assertIn('apt_install("curl", "fuse3", "coreutils")', self.source)
        self.assertIn("def fuse_feasibility_probe", self.source)
        self.assertLess(
            self.source.index("fuse_feasibility_probe.remote"),
            self.source.index("run_live_batch.remote"),
        )

    def test_runner_uses_named_secret_and_does_not_forward_company_authority(self) -> None:
        self.assertIn('Secret.from_name("hsm-overeasy-experiment")', self.source)
        forbidden = (
            "HSM_COMPANY_OS_DATABASE_URL",
            "HSM_COMPANY_OS_BEARER_TOKEN",
            "HSM_VCS_BROKER_CAPABILITY",
        )
        for value in forbidden:
            self.assertNotIn(value, self.source)

    def test_runner_quotes_external_session_ids_before_shell_use(self) -> None:
        self.assertIn("shlex.quote(session_id)", self.source)

    def test_runner_checkpoints_before_terminating_sessions(self) -> None:
        self.assertIn('sandbox.exec("oe", "checkpoint")', self.source)
        helper = self.source[
            self.source.index("def _checkpoint_and_terminate") : self.source.index(
                "def _branch"
            )
        ]
        self.assertLess(
            helper.index("_checkpoint(sandbox)"),
            helper.index("sandbox.terminate()"),
        )

    def test_runner_has_no_publication_primitive(self) -> None:
        forbidden = ("git push", "jj git push", "publish_content")
        for value in forbidden:
            self.assertNotIn(value, self.source)
        self.assertIn('"broker_handoff_only": True', self.source)
        self.assertIn('"attempted": False', self.source)
        self.assertIn("broker_socket_absent", self.source)


class DocumentationContractTests(unittest.TestCase):
    def test_readme_distinguishes_validation_simulation_probe_and_live(self) -> None:
        readme = (HERE / "README.md").read_text(encoding="utf-8")
        for heading in ("Validate", "Simulate", "FUSE probe", "Live 20-case run"):
            self.assertIn(heading, readme)
        self.assertIn("Simulation is not evidence", readme)
        self.assertIn("broker", readme.lower())
        self.assertIn("python3.12 -m venv", readme)
        self.assertNotIn("python3 -m venv", readme)

    def test_eval_guide_indexes_the_experiment_as_review_only(self) -> None:
        guide = (REPO / "docs" / "EVAL_AND_META_HARNESS.md").read_text(
            encoding="utf-8"
        )
        self.assertIn("Overeasy remote-sandbox experiment", guide)
        self.assertIn("review-only", guide)


if __name__ == "__main__":
    unittest.main()
