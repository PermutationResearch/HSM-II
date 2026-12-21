import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from boundary import SYSTEM_READ_LITERALS, SYSTEM_READ_SUBPATHS, probe, profile
from native_proof import EXPECTED, judge, save_report


def passing_results():
    results = {}
    for name, guarded in EXPECTED.items():
        control = ("file_read" if name == "outside_read" else
                   "file_written" if name.endswith("write") else "fixture_reached")
        results[name + "_control"] = {"outcome": control}
        results[name + "_guarded"] = {"outcome": guarded}
    return results


class EvidenceTests(unittest.TestCase):
    def test_complete_matched_controls_are_accepted(self):
        self.assertEqual(judge(passing_results()), [])

    def test_bypass_or_missing_check_is_rejected(self):
        for key in passing_results():
            with self.subTest(key=key):
                results = passing_results()
                del results[key]
                self.assertIn(key, judge(results))
        results = passing_results()
        results["other_ipv4_guarded"] = {"outcome": "fixture_reached"}
        self.assertIn("other_ipv4_guarded", judge(results))

    def test_refusal_timeout_and_launcher_error_are_not_containment(self):
        for outcome in ("probe_error", "launcher_error", "child_error", "invalid_fixture"):
            with self.subTest(outcome=outcome):
                results = passing_results()
                results["other_ipv4_guarded"] = {"outcome": outcome}
                self.assertIn("other_ipv4_guarded", judge(results))
        results = passing_results()
        results["proxy_control"] = {"outcome": "policy_denied"}
        self.assertIn("proxy_control", judge(results))

    def test_evidence_is_private_and_never_overwritten(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "evidence.json"
            save_report(path, {"package_0_gate": "pending"})
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            with self.assertRaises(FileExistsError):
                save_report(path, {"package_0_gate": "passed"})
            self.assertEqual(json.loads(path.read_text()), {"package_0_gate": "pending"})

    def test_child_spawn_denial_is_not_a_network_denial(self):
        with patch("boundary.subprocess.run", side_effect=PermissionError(1, "denied")):
            result = probe({"mode": "child", "request": {"mode": "tcp", "host": "127.0.0.1", "port": 1}})
        self.assertEqual(result["outcome"], "child_error")

    def test_invalid_profile_inputs_are_rejected(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            stage = root / "stage"
            stage.mkdir()
            tool = root / "tool"
            tool.touch()
            probe = stage / "probe.py"
            probe.touch()
            for port in (0, -1, 65536, True, "80"):
                with self.subTest(port=port), self.assertRaises(ValueError):
                    profile(stage, tool, probe, port)
            with self.assertRaises(ValueError):
                profile(stage, tool, tool, 12345)
            odd_stage = root / 'newline\nstage'
            odd_stage.mkdir()
            odd = odd_stage / 'probe.py'
            odd.touch()
            with self.assertRaises(ValueError):
                profile(odd_stage, tool, odd, 12345)


# Host data the sandboxed child must never read: Homebrew service data/config,
# keychains, home directories, and system databases.
FORBIDDEN_READS = ("/opt/homebrew/var", "/opt/homebrew/etc", "/Library/Keychains", "/Users",
                   "/private/var/db", "/private/etc")
RUST_TWIN = Path(__file__).resolve().parents[2] / "src/harness/macos_workspace_baseline.rs"


class ProfileTextTests(unittest.TestCase):
    PORT = 31337

    def generated(self):
        with tempfile.TemporaryDirectory() as temporary:
            stage = Path(temporary) / "stage"
            stage.mkdir()
            probe_file = stage / "probe.py"
            probe_file.touch()
            tool = Path(temporary) / "tool"
            tool.touch()
            return profile(stage, tool, probe_file, self.PORT)

    def test_profile_is_deny_default(self):
        self.assertTrue(self.generated().startswith("(version 1)\n(deny default)\n"),
                        "profile must open with (deny default)")

    def test_no_read_grant_covers_host_data(self):
        text = self.generated()
        reads = [line for line in text.splitlines() if line.startswith("(allow file-read*")]
        subpaths = [p for line in reads for p in re.findall(r'\(subpath "([^"]*)"\)', line)]
        literals = [p for line in reads for p in re.findall(r'\(literal "([^"]*)"\)', line)]
        self.assertIn("/System", subpaths)
        for forbidden in FORBIDDEN_READS:
            for granted in subpaths:
                with self.subTest(forbidden=forbidden, granted=granted):
                    self.assertFalse(forbidden == granted or forbidden.startswith(granted.rstrip("/") + "/"),
                                     f"read subpath {granted} exposes {forbidden}")
            self.assertNotIn(forbidden, literals)

    def test_network_is_only_the_proxy_port(self):
        rules = [line for line in self.generated().splitlines() if "network" in line]
        self.assertEqual(rules, [f'(allow network-outbound (remote tcp "localhost:{self.PORT}"))'])

    def test_python_and_rust_read_lists_match(self):
        source = RUST_TWIN.read_text()
        for name, python_list in (("SYSTEM_READ_SUBPATHS", SYSTEM_READ_SUBPATHS),
                                  ("SYSTEM_READ_LITERALS", SYSTEM_READ_LITERALS)):
            with self.subTest(name=name):
                block = re.search(name + r": \[&str; \d+\] = \[(.*?)\];", source, re.S)
                self.assertIsNotNone(block, f"{name} not found in {RUST_TWIN.name}")
                self.assertEqual(set(re.findall(r'"([^"]*)"', block[1])), set(python_list))


if __name__ == "__main__":
    unittest.main()
