#!/usr/bin/env python3
"""Check the real broker launcher's claim, replacing only external dispatch."""
import os
import pathlib
import subprocess
import tempfile
import unittest


class BrokerKeyTest(unittest.TestCase):
    def test_mcp_reconnect_gets_a_new_transport_claim_only(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp) / "scripts"
            root.mkdir()
            launcher = root / "company-os-provider-broker"
            launcher.write_bytes(pathlib.Path(__file__).with_name(launcher.name).read_bytes())
            (root / "company-os-command-bootstrap.sh").write_text(
                'company_os_exec_typed_command() { printf "%s" "$HSM_COMMAND_IDEMPOTENCY_KEY"; }\n'
            )
            env = {
                "PATH": os.environ["PATH"],
                "HOME": tmp,
                "COMPANY_OS_BROKER_PROVIDER": "omp",
                "COMPANY_OS_BROKER_RUN_ID": "synthetic",
                "HSM_RUN_CAPABILITY_VERIFYING_KEY": "fixture",
            }

            def key(fd, *args):
                return subprocess.check_output(
                    ["bash", str(launcher), *args], env=env, stdin=fd, cwd=root
                )

            first, first_out = os.pipe()
            second, second_out = os.pipe()
            try:
                initial = key(first, "--mcp")
                self.assertTrue(initial.startswith(b"provider-broker:synthetic:"))
                self.assertEqual(initial, key(first, "--mcp"))
                self.assertNotEqual(initial, key(second, "--mcp"))
                launch = ("--provider", "omp", "--protocol", "acp")
                self.assertEqual(key(first, *launch), key(second, *launch))
                env["COMPANY_OS_BROKER_RUN_GRANT_SIGNATURE"] = "changed"
                self.assertNotEqual(initial, key(first, "--mcp"))
            finally:
                for fd in (first, first_out, second, second_out):
                    os.close(fd)


if __name__ == "__main__":
    unittest.main()
