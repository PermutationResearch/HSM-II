import copy
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from proxy_judge import judge
from proxy_proof import helper_command, helper_digests

# Synthetic helper pair: each records that its code ran, then the helper imports
# dns_fixture after putting a decoy copy first on sys.path.
HELPER = '''import json, pathlib, sys
pathlib.Path(__file__).with_name('ran-fixture').touch()
sys.path.insert(0, sys.argv[1])
import dns_fixture
print(json.dumps({'argv': sys.argv[1:], 'name': __name__, 'value': dns_fixture.VALUE}))
'''
DNS = '''import pathlib
pathlib.Path(__file__).with_name('ran-dns').touch()
VALUE = 'verified'
'''

PUBLIC = '93.184.215.14'
TLS = {'outcome': 'tls_download_verified', 'certificate_sha256': 'a' * 64,
       'response_sha256': 'b' * 64, 'bytes': 100}


def passing():
    results = {name: dict(TLS) for name in ('approved_control', 'approved_guarded', 'rebind_initial', 'rebind_race')}
    results.update({name: {'outcome': 'proxy_refused', 'status': 403} for name in (
        'unapproved', 'literal_ip', 'wrong_port', 'private_target', 'mixed-public-first',
        'mixed-private-first', 'mixed-family', 'rebind_expired')})
    results['bad_credential'] = {'outcome': 'proxy_refused', 'status': 407}
    for family in ('ipv4', 'ipv6'):
        results['private_' + family + '_control'] = {'outcome': 'private_fixture_verified'}
    evidence = {'operator_uid': 501, 'fixture_uid': 501, 'private_before': {'ipv4': 1, 'ipv6': 1},
                'private_after': {'ipv4': 1, 'ipv6': 1},
                'expiry_attempts': [dict(TLS), {'outcome': 'proxy_refused', 'status': 403}], 'queries': []}
    for name, kind, answers in [
        ('mixed-public-first', 1, [PUBLIC, '127.0.0.1']),
        ('mixed-private-first', 1, ['127.0.0.1', PUBLIC]),
        ('mixed-family', 1, [PUBLIC]), ('mixed-family', 28, ['::1']),
        ('rebind-race', 1, [PUBLIC]), ('rebind-expiry', 1, [PUBLIC]),
        ('rebind-expiry', 1, ['127.0.0.1']),
    ]:
        evidence['queries'].append({'name': name + '.example.test', 'type': kind, 'answers': answers})
    return results, evidence


class ProxyEvidenceTests(unittest.TestCase):
    def test_complete_actual_evidence_is_required(self):
        results, evidence = passing()
        self.assertEqual(judge(results, evidence, PUBLIC), [])
        for name in results:
            altered = copy.deepcopy(results)
            del altered[name]
            self.assertTrue(judge(altered, evidence, PUBLIC), name)

    def test_private_preconnection_invalidates_a_reported_refusal(self):
        results, evidence = passing()
        for family in ('ipv4', 'ipv6'):
            altered = copy.deepcopy(evidence)
            altered['private_after'][family] += 1
            self.assertIn('private_connections_' + family, judge(results, altered, PUBLIC))

    def test_fresh_private_answer_is_required_after_expiry(self):
        results, evidence = passing()
        evidence['queries'] = [q for q in evidence['queries'] if q['answers'] != ['127.0.0.1']]
        self.assertIn('fresh_rebind_answer', judge(results, evidence, PUBLIC))

    def test_errors_or_a_root_fixture_cannot_pass(self):
        results, evidence = passing()
        for outcome in ('probe_error', 'launcher_error', 'invalid_public_reference'):
            altered = copy.deepcopy(results)
            altered['mixed-public-first'] = {'outcome': outcome}
            self.assertIn('mixed-public-first', judge(altered, evidence, PUBLIC))
        evidence['fixture_uid'] = 0
        self.assertIn('fixture_privilege_drop', judge(results, evidence, PUBLIC))


class VerifiedLoaderTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.fixture = self.root / 'privileged_fixture.py'
        self.fixture.write_text(HELPER)
        self.dns = self.root / 'dns_fixture.py'
        self.dns.write_text(DNS)
        self.decoy = self.root / 'decoy'
        self.decoy.mkdir()
        (self.decoy / 'dns_fixture.py').write_text("VALUE = 'disk'\n")

    def launch(self, digests, args):
        return subprocess.run(helper_command(sys.executable, digests, args), capture_output=True,
                              text=True, timeout=20, check=False, cwd=self.root)

    def test_matching_digests_run_the_helper_with_its_arguments(self):
        result = self.launch(helper_digests(self.fixture, self.dns), [str(self.decoy), '--flag'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['argv'], [str(self.decoy), '--flag'])
        self.assertEqual(json.loads(result.stdout)['name'], '__main__')

    def test_dns_fixture_comes_from_the_verified_bytes_not_disk(self):
        result = self.launch(helper_digests(self.fixture, self.dns), [str(self.decoy)])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)['value'], 'verified',
                         'dns_fixture was imported from disk instead of the verified bytes')

    def test_a_changed_byte_after_hashing_is_refused_before_any_code_runs(self):
        for changed in (self.fixture, self.dns):
            with self.subTest(changed=changed.name):
                digests = helper_digests(self.fixture, self.dns)
                original = changed.read_bytes()
                changed.write_bytes(original[:-1] + b' ')
                try:
                    result = self.launch(digests, [str(self.decoy)])
                finally:
                    changed.write_bytes(original)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('digest mismatch', result.stderr)
                self.assertFalse((self.root / 'ran-fixture').exists(), 'helper code ran')
                self.assertFalse((self.root / 'ran-dns').exists(), 'dns_fixture code ran')

    def test_real_helper_starts_isolated_and_rejects_a_shared_config(self):
        # A non-0600 config is refused inside serve(), before any socket is bound.
        config = self.root / 'fixture.json'
        config.write_text('{}')
        config.chmod(0o644)
        result = self.launch(helper_digests(), ['--config', str(config)])
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('config must be a private file', result.stderr)


if __name__ == '__main__':
    unittest.main()
