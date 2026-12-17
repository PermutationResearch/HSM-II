import stat
import types
import unittest

from scripts.attestation_host_readiness import device_state, probe


class AttestationHostReadinessTest(unittest.TestCase):
    def test_reports_device_visibility_without_claiming_verification(self):
        def fake_stat(path):
            if path == "/dev/tdx_guest":
                return types.SimpleNamespace(st_mode=stat.S_IFCHR)
            if path == "/dev/nvidia0":
                return types.SimpleNamespace(st_mode=stat.S_IFREG)
            raise FileNotFoundError(path)

        result = probe(fake_stat, lambda: "Linux", lambda: "x86_64")
        self.assertEqual(result["devices"]["tdx_guest"], "present")
        self.assertEqual(result["devices"]["sev_snp_guest"], "absent")
        self.assertEqual(result["devices"]["nvidia_gpu"], "not_character_device")
        self.assertEqual(result["attestation"], "not_verified")

    def test_permission_failure_is_unknown_not_absent(self):
        def denied(_path):
            raise PermissionError("denied")

        self.assertEqual(device_state("/dev/tdx_guest", denied), "unknown")


if __name__ == "__main__":
    unittest.main()
