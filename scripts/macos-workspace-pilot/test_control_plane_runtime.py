"""Control-plane evidence checks through public DTO and transport seams."""
import copy
import json
import subprocess
import tempfile
import unittest
from pathlib import Path

import control_plane_runtime as control
from test_integration_runtime import PASSWORD, environment

COMPANY = '11111111-1111-4111-8111-111111111111'
OTHER = '22222222-2222-4222-8222-222222222222'
RUN = '33333333-3333-4333-8333-333333333333'
SHA = 'sha256:' + 'a' * 64


def snapshot():
    return {'schema': 'company_os.macos_workspace_security_snapshot.v1', 'companyId': COMPANY,
            'platform': 'macos', 'runtimeIntegration': 'blocked', 'activationAvailable': False,
            'gate': {'state': 'pending', 'evidenceRef': None}, 'desiredPolicies': [],
            'sync': {'status': 'not_connected', 'acks': []},
            'telemetry': {'status': 'not_connected', 'events': []},
            'completeness': {'limit': 100, 'returned': 0, 'truncated': False}}


def diagnostic():
    raw = {'id': OTHER, 'task_id': COMPANY, 'event_type': 'workspace_baseline_terminal',
           'created_at': '2026-11-28T12:00:00Z',
           'payload': {'run_id': RUN, 'call_id': COMPANY, 'dispatch_generation': OTHER}}
    projected = {'eventId': OTHER, 'taskId': COMPANY, 'kind': raw['event_type'], 'source': 'server_diagnostic',
                 'decision': 'observed', 'reasonCode': None, 'observedAt': raw['created_at'],
                 'runId': RUN, 'callId': COMPANY, 'dispatchGeneration': OTHER}
    value = snapshot()
    value['telemetry'] = {'status': 'server_receipts_only', 'events': [projected]}
    value['completeness']['returned'] = 1
    return value, raw


class ControlPlaneEvidenceTests(unittest.TestCase):
    def test_policy_replay_requires_same_canonical_digest_and_blocked_runtime(self):
        policy = control.desired_policy(COMPANY, SHA)
        replay = copy.deepcopy(policy)
        replay['allowed_https_hosts'].reverse()
        self.assertEqual(control.policy_digest(policy), control.policy_digest(replay))
        result = {'policyId': OTHER, 'revisionId': policy['revision_id'],
                  'policyDigest': control.policy_digest(policy), 'runtimeIntegration': 'blocked',
                  'activationAvailable': False}
        self.assertEqual(control.policy_result(result, replay), result)
        for patch in ({'policyDigest': 'sha256:' + 'b' * 64}, {'activationAvailable': True},
                      {'runtimeIntegration': 'enabled'}, {'applied': True}):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                control.policy_result(dict(result, **patch), policy)

    def test_refusal_receipt_must_be_new_system_origin_and_match_http_status(self):
        row = {'id': OTHER, 'origin': 'system', 'actor': 'owner', 'action': 'company_mutation_refused',
               'payload': {'reason': 'macos_policy_revision_conflict', 'http_status': 409,
                           'detail': {'reason_code': 'macos_policy_revision_conflict'}}}
        capture = {'events': [row]}
        self.assertEqual(control.governance_receipts(capture, 'macos_policy_revision_conflict', 409, set()), [row])
        for changed, seen in (({'events': []}, set()), ({'events': [dict(row, origin='external')]}, set()),
                              ({'events': [dict(row, actor='forged-owner')]}, set()),
                              (capture, {OTHER}), (capture, set())):
            expected_status = 400 if changed is capture and not seen else 409
            with self.assertRaises(ValueError):
                control.governance_receipts(changed, 'macos_policy_revision_conflict', expected_status, seen)

    def test_disconnected_snapshot_cannot_claim_applied_or_active_state(self):
        control.validate_snapshot(snapshot(), COMPANY, [])
        for patch in ({'companyId': OTHER}, {'activationAvailable': True}, {'runtimeIntegration': 'enabled'},
                      {'sync': {'status': 'reported', 'acks': []}},
                      {'sync': {'status': 'not_connected', 'acks': [{'applied': True}]}}):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                control.validate_snapshot(dict(snapshot(), **patch), COMPANY, [])

    def test_dashboard_receipts_require_exact_canonical_identity_and_closed_fields(self):
        value, raw = diagnostic()
        control.validate_snapshot(value, COMPANY, [], [raw])
        for patch in ({'eventId': RUN}, {'source': 'host'}, {'runId': COMPANY},
                      {'hostId': COMPANY}, {'path': '/private/raw'}, {'decision': 'allowed'}):
            changed = copy.deepcopy(value)
            changed['telemetry']['events'][0].update(patch)
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                control.validate_snapshot(changed, COMPANY, [], [raw])

    def test_caller_event_identity_cannot_appear_in_diagnostic_dashboard(self):
        value, _raw = diagnostic()
        control.caller_event_excluded(value, RUN)
        forged = {'eventId': RUN, 'source': 'server_diagnostic', 'kind': 'dispatch_refused',
                  'decision': 'denied', 'reasonCode': 'workspace_baseline_selftest_disabled'}
        value['telemetry']['events'].append(forged)
        with self.assertRaises(ValueError):
            control.caller_event_excluded(value, RUN)

    def test_desired_projection_must_match_actual_saved_policy_pins(self):
        policy = control.desired_policy(COMPANY, SHA)
        result = {'policyId': OTHER, 'policyDigest': control.policy_digest(policy)}
        projected = {'policyId': OTHER, 'workspaceId': policy['scope']['workspace_id'],
                     'hostId': policy['scope']['host_id'], 'revisionId': policy['revision_id'],
                     'policyDigest': result['policyDigest'], 'profileDigest': None, 'proxyDigest': None,
                     'allowedHttpsHosts': policy['allowed_https_hosts'], 'httpsPort': 443,
                     'createdAt': '2026-11-28T12:00:00Z'}
        value = dict(snapshot(), desiredPolicies=[projected])
        control.validate_snapshot(value, COMPANY, [(policy, result)])
        for patch in ({'policyDigest': SHA}, {'hostId': COMPANY}, {'proxyDigest': SHA}, {'applied': True}):
            with self.subTest(patch=patch), self.assertRaises(ValueError):
                control.validate_snapshot(dict(value, desiredPolicies=[dict(projected, **patch)]), COMPANY, [(policy, result)])

    def test_sql_denial_requires_expected_sqlstate_not_an_unrelated_failure(self):
        ready = 'control_plane_probe_ready\n'
        control.sql_denied({'exit_code': 3, 'stdout': ready, 'stderr': 'ERROR: 42501: permission denied'}, '42501')
        for result in ({'exit_code': 0, 'stdout': ready, 'stderr': '42501:'},
                       {'exit_code': 3, 'stdout': ready, 'stderr': 'ERROR: 42P01: missing relation'},
                       {'exit_code': 3, 'stdout': '', 'stderr': 'ERROR: 42501: tenant context denied'}):
            with self.assertRaises(ValueError):
                control.sql_denied(result, '42501')

    def test_cli_refuses_operating_database_before_start_or_evidence_creation(self):
        env = environment()
        env['HSM_COMPANY_OS_DATABASE_URL'] = env['HSM_COMPANY_OS_DATABASE_URL'].replace('integration_fresh', 'company_os')
        with tempfile.TemporaryDirectory() as temporary:
            out = Path(temporary) / 'uncreated'
            result = subprocess.run(['python3', '-B', str(Path(control.__file__)), '--binary', '/missing/binary',
                                     '--evidence-dir', str(out)], env=env, capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertFalse(json.loads(result.stdout)['passed'])
            self.assertFalse(out.exists())
            self.assertNotIn(PASSWORD, result.stdout + result.stderr)


if __name__ == '__main__':
    unittest.main()
