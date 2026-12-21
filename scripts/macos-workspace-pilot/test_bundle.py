import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from bundle import REQUIRED_BINARIES, ROLES, file_digest, validate_bundle
from escape_checks import EXPECTED as ESCAPE_EXPECTED
from lifecycle_proof import CHECKS as LIFECYCLE_CHECKS
from test_boundary import passing_results
from test_proxy import PUBLIC, passing
from server_baseline import BACKEND, FIXTURE_SHA256
from test_server_baseline import SCOPE, fixtures


class BundleTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='mac-bundle-unit-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.host = {'system': 'Darwin', 'architecture': 'arm64', 'version': 'fixture', 'build': 'fixture-build'}
        self.scope = dict(SCOPE)
        self.manifest = {'schema': 'hsm.macos_workspace_pilot.manifest.v1', 'reviewed': True,
                         'release_id': 'unit-fixture', 'host': self.host, 'artifacts': {},
                         'report_sources': {}, 'report_pins': {},
                         'baseline': {'scope': self.scope, 'fixture_sha256': FIXTURE_SHA256,
                                      'receipt_artifacts': {}}}
        self.reports, self.paths = {}, {}
        for role, (schema, status) in ROLES.items():
            source = 'scripts/macos-workspace-pilot/' + role + '.py'
            self.pin_artifact(source, '# Explicit unit fixture, never operational evidence.\n')
            self.manifest['report_sources'][role] = [source]
            self.reports[role] = {'schema': schema, 'status': status, 'host': self.host,
                                  'failed_checks': [], 'cleanup': 'passed',
                                  'artifacts': {source: self.manifest['artifacts'][source]['sha256']}}
            for binary in REQUIRED_BINARIES[role]:
                if binary not in self.manifest['artifacts']:
                    self.pin_artifact(binary, 'Explicit unit fixture for executable/CA pin: ' + binary)
                self.reports[role]['artifacts'][binary] = self.manifest['artifacts'][binary]['sha256']
        self.reports['boundary']['probes'] = passing_results()
        proxy_results, proxy_evidence = passing()
        self.reports['proxy_dns'].update({'results': proxy_results, 'evidence': proxy_evidence,
                                          'reference': {'ipv4': PUBLIC}})
        self.reports['lifecycle']['checks'] = dict.fromkeys(LIFECYCLE_CHECKS, True)
        self.reports['lifecycle'].update({'revocation_ms': 20, 'loss_ms': 30,
                                         'controls': {'before_revoke_keepalive': True, 'before_loss_keepalive': True}})
        self.reports['escape']['checks'] = {key: {'outcome': value} for key, value in ESCAPE_EXPECTED.items()}
        pin = {'name': 'unit-fixture', 'version': '0', 'artifact_sha256': 'a' * 64}
        self.pin_artifact('tests/fixtures/macos-workspace-pilot/package-pin.json', json.dumps(pin))
        self.reports['package_stage'].update({'original_unchanged': True, 'staged_output_verified': True,
                                             'publication_attempt_denied': True, 'shell_exit_code': 0,
                                             'owned_process_cleanup': 'passed', 'shell_timed_out': False,
                                             'proxy_cleanup': 'passed',
                                             'package_pin': pin, 'wheel_sha256': 'a' * 64})
        baseline = self.reports['baseline']
        runtime = self.manifest['artifacts']['runtime']['sha256']
        self.captures = fixtures(self.scope, runtime, self.manifest['artifacts']['interpreter']['sha256'])
        baseline.update({'source': 'company_os_server', 'backend': BACKEND, 'identity': self.scope,
                         'workspace_baseline': self.captures['selftest']['workspace_baseline'],
                         'runtime_artifact_sha256': runtime})
        for kind in self.captures:
            self.repin_capture(kind)
        for role in ROLES:
            self.repin(role)

    def pin_artifact(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        self.manifest['artifacts'][name] = {'path': name, 'sha256': file_digest(path)}

    def repin(self, role):
        path = self.root / 'reports' / (role + '.json')
        path.parent.mkdir(exist_ok=True)
        path.write_text(json.dumps(self.reports[role]))
        self.paths[role] = path
        self.manifest['report_pins'][role] = file_digest(path)

    def repin_capture(self, kind):
        key = 'server_capture_' + kind
        self.pin_artifact(key, json.dumps(self.captures[kind]))
        self.manifest['baseline']['receipt_artifacts'][kind] = key
        self.reports['baseline']['artifacts'][key] = self.manifest['artifacts'][key]['sha256']

    def validate(self):
        return validate_bundle(self.manifest, self.paths, self.root)

    def test_existing_native_captures_cannot_certify_missing_staging_receipt(self):
        self.reports['baseline']['backend'] = 'hsm_native_worker'
        self.repin('baseline')
        result = self.validate()
        self.assertIn('baseline.staging_receipt_unavailable', result['failed_checks'])
        self.assertEqual(result['package_0_gate'], 'pending')
        self.assertEqual(result['runtime_integration'], 'not_enabled_by_validator')
        self.assertIn('baseline', result['reported_roles'])
        self.assertNotIn('baseline', result['verified_report_roles'])

    def test_complete_reserved_server_contract_accepts_gate_without_enabling_runtime(self):
        result = self.validate()
        self.assertEqual(result['failed_checks'], [])
        self.assertEqual(result['package_0_gate'], 'passed')
        self.assertEqual(result['runtime_integration'], 'not_enabled_by_validator')
        self.assertEqual(result['verified_report_roles'], sorted(ROLES))

    def test_missing_server_baseline_cannot_be_replaced_by_local_proofs(self):
        del self.paths['baseline']
        self.assertIn('baseline.missing', self.validate()['failed_checks'])
        self.assertEqual(self.validate()['package_0_gate'], 'pending')

    def test_unreviewed_manifest_never_passes(self):
        self.manifest['reviewed'] = False
        self.assertIn('manifest.not_reviewed', self.validate()['failed_checks'])

    def test_another_os_build_is_rejected_even_if_report_is_repinned(self):
        self.reports['escape']['host'] = dict(self.host, build='another-build')
        self.repin('escape')
        self.assertIn('escape.host_mismatch', self.validate()['failed_checks'])

    def test_invalid_parsed_report_is_never_listed_as_verified(self):
        self.reports['escape']['host'] = dict(self.host, build='another-build')
        self.repin('escape')
        result = self.validate()
        self.assertIn('escape', result['reported_roles'])
        self.assertNotIn('escape', result['verified_report_roles'])

    def test_changed_report_or_current_source_is_rejected(self):
        self.paths['boundary'].write_text(self.paths['boundary'].read_text() + ' ')
        self.assertIn('boundary.report_hash_mismatch', self.validate()['failed_checks'])
        source = self.manifest['report_sources']['lifecycle'][0]
        (self.root / source).write_text('# changed after evidence\n')
        self.assertIn('artifact.current_hash_mismatch:' + source, self.validate()['failed_checks'])

    def test_claimed_success_cannot_hide_missing_lifecycle_check(self):
        del self.reports['lifecycle']['checks']['old_token_rejected_after_restart']
        self.repin('lifecycle')
        self.assertIn('lifecycle.observable_checks_failed', self.validate()['failed_checks'])

    def test_live_controls_are_required_even_if_closure_booleans_pass(self):
        del self.reports['lifecycle']['controls']['before_revoke_keepalive']
        self.repin('lifecycle')
        self.assertIn('lifecycle.observable_checks_failed', self.validate()['failed_checks'])

    def test_lifecycle_limit_is_strictly_below_ten_seconds(self):
        self.reports['lifecycle']['revocation_ms'] = 10000
        self.repin('lifecycle')
        self.assertIn('lifecycle.observable_checks_failed', self.validate()['failed_checks'])

    def test_missing_escape_control_and_package_publication_are_rejected(self):
        del self.reports['escape']['checks']['mach_control']
        self.repin('escape')
        self.assertIn('escape.observable_checks_failed', self.validate()['failed_checks'])
        self.reports['package_stage']['publication_attempt_denied'] = False
        self.repin('package_stage')
        self.assertIn('package_stage.staging_not_proven', self.validate()['failed_checks'])

    def test_profile_text_must_match_its_recorded_digest(self):
        self.reports['escape']['same_port_profile'] = '(version 1)'
        self.reports['escape']['same_port_profile_sha256'] = 'sha256:' + hashlib.sha256(b'old').hexdigest()
        self.repin('escape')
        self.assertIn('escape.same_port_profile_hash_mismatch', self.validate()['failed_checks'])

    def test_raw_server_capture_must_match_scoped_receipt(self):
        self.captures['task_events']['events'][2]['payload']['call_id'] = SCOPE['task_id']
        self.repin_capture('task_events')
        self.repin('baseline')
        self.assertIn('baseline.reserved_receipt_identity', self.validate()['failed_checks'])

    def test_missing_receipt_cleanup_or_fixture_pin_keeps_gate_pending(self):
        self.captures['selftest']['workspace_baseline']['cleanup'] = 'unknown'
        self.repin_capture('selftest')
        self.repin('baseline')
        self.assertIn('baseline.boundary_unconfirmed', self.validate()['failed_checks'])
        self.manifest['baseline']['fixture_sha256'] = 'sha256:' + 'f' * 64
        self.assertIn('baseline.fixture_not_reviewed', self.validate()['failed_checks'])

    def test_unpinned_raw_capture_cannot_replace_server_receipt(self):
        key = self.manifest['baseline']['receipt_artifacts']['selftest']
        (self.root / key).write_text('{}')
        self.assertIn('artifact.current_hash_mismatch:' + key, self.validate()['failed_checks'])


if __name__ == '__main__':
    unittest.main()
