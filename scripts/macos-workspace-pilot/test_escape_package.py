import copy
import json
import os
import sys
import tempfile
import unittest

import escape_checks
import package_proof


class EscapeEvidenceTests(unittest.TestCase):
    def test_all_live_controls_and_guarded_operations_are_required(self):
        checks = {name: {'outcome': outcome} for name, outcome in escape_checks.EXPECTED.items()}
        self.assertEqual(escape_checks.judge(checks), [])
        for name in checks:
            altered = copy.deepcopy(checks)
            del altered[name]
            self.assertIn(name, escape_checks.judge(altered))
        checks['same_port_public_guarded'] = {'outcome': 'public_tls_verified'}
        self.assertIn('same_port_public_guarded', escape_checks.judge(checks))

    def test_launcher_errors_and_unknown_mach_service_are_not_denials(self):
        checks = {name: {'outcome': outcome} for name, outcome in escape_checks.EXPECTED.items()}
        for outcome in ('launcher_error', 'mach_lookup_error', 'probe_error'):
            checks['mach_guarded'] = {'outcome': outcome}
            self.assertIn('mach_guarded', escape_checks.judge(checks))


class PackageEvidenceTests(unittest.TestCase):
    def test_publication_or_wrong_archive_cannot_pass(self):
        valid = {'original_unchanged': True, 'staged_output_verified': True,
                 'publication_attempt_denied': True, 'shell_exit_code': 0,
                 'shell_timed_out': False,
                 'owned_process_cleanup': 'passed',
                 'package_pin': {'artifact_sha256': 'a' * 64}, 'wheel_sha256': 'a' * 64}
        self.assertEqual(package_proof.judge(valid), [])
        for key in ('original_unchanged', 'staged_output_verified', 'publication_attempt_denied'):
            report = copy.deepcopy(valid)
            report[key] = False
            self.assertIn(key, package_proof.judge(report))
        report = copy.deepcopy(valid)
        report['wheel_sha256'] = 'b' * 64
        self.assertIn('wheel_sha256', package_proof.judge(report))

    def test_unreviewed_pin_or_url_is_rejected(self):
        pin = json.loads(package_proof.PIN.read_text())
        package_proof.validate_pin(pin)
        for key, value in (('artifact_sha256', '0' * 64), ('url', 'https://example.com/other.whl')):
            altered = dict(pin, **{key: value})
            with self.assertRaises(ValueError):
                package_proof.validate_pin(altered)

    def test_timeout_joins_the_owned_process_group(self):
        program = ('import subprocess,signal,sys,time\n'
                   "child=subprocess.Popen([sys.executable,'-c','import time;time.sleep(30)'])\n"
                   'def stop(*_):\n child.wait(timeout=2)\n raise SystemExit(0)\n'
                   "signal.signal(signal.SIGTERM,stop)\nprint('child_ready',flush=True)\n"
                   'while True:time.sleep(0.01)\n')
        with tempfile.TemporaryDirectory() as temporary:
            result = package_proof.run_owned([sys.executable, '-c', program],
                                             dict(os.environ), temporary, timeout=0.5)
        self.assertIn(b'child_ready', result['stdout'])
        self.assertTrue(result['timed_out'])
        self.assertEqual(result['cleanup'], 'passed')


if __name__ == '__main__':
    unittest.main()
