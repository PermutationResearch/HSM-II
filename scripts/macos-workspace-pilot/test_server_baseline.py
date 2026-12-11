"""Public contract tests with explicit synthetic DTOs, never operational evidence."""
import copy
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.parse import urlsplit

import server_baseline as server
from boundary import native_interpreter
from native_proof import digest

SCOPE = {
    'company_id': '11111111-1111-4111-8111-111111111111',
    'task_id': '22222222-2222-4222-8222-222222222222',
    'run_id': '33333333-3333-4333-8333-333333333333',
    'dispatch_generation': '44444444-4444-4444-8444-444444444444',
    'call_id': '55555555-5555-4555-8555-555555555555',
}


def fixtures(scope=None, runtime='sha256:' + 'a' * 64, interpreter='sha256:' + 'b' * 64):
    """The exact reserved server wire contract, populated only with test values."""
    scope = dict(scope or SCOPE)
    receipt = dict(scope, schema=server.RECEIPT_SCHEMA, diagnostic_kind=server.KIND,
                   fixture_sha256=server.FIXTURE_SHA256, profile_sha256='sha256:' + 'c' * 64,
                   executable_sha256=interpreter, source_tree_before_sha256='sha256:' + 'd' * 64,
                   source_tree_after_sha256='sha256:' + 'd' * 64,
                   staged_output_sha256='sha256:' + 'e' * 64,
                   expected_output_sha256='sha256:' + 'e' * 64, publication_errno=1,
                   exit_code=0, cleanup='confirmed', network='denied')
    response = dict(scope, schema=server.SCHEMA, backend=server.BACKEND,
                    diagnostic_kind=server.KIND, status='success', ok=True,
                    workspace_baseline=copy.deepcopy(receipt), runtime_artifact_sha256=runtime,
                    general_runtime_enabled=False, replayed=False)
    common = dict(scope, runtime_artifact_sha256=runtime)
    admission = dict(common, schema=server.SCHEMA, backend=server.BACKEND,
                     diagnostic_kind=server.KIND, general_runtime_enabled=False,
                     governance={'auth_mode': 'principal_token', 'principal_token_id':
                                 '66666666-6666-4666-8666-666666666666', 'authenticated_principal': 'owner'})
    tool = dict(common, execution_backend=server.BACKEND, tool_name=server.TOOL, success=True,
                task_key=f"workspace-baseline:{scope['run_id']}:{scope['dispatch_generation']}")
    terminal = dict(common, schema=server.SCHEMA, backend=server.BACKEND, status='success',
                    success=True, general_runtime_enabled=False)
    payloads = [admission, dict(tool, event_type='tool_start'),
                dict(tool, event_type='tool_complete', workspace_baseline=copy.deepcopy(receipt)), terminal]
    events = []
    for index, (kind, payload) in enumerate(zip((
        'workspace_baseline_admitted', 'workspace_baseline_tool_start',
        'workspace_baseline_tool_complete', 'workspace_baseline_terminal',
    ), payloads), 1):
        events.append({'id': f'77777777-7777-4777-8777-{index:012d}', 'seq': index,
                       'event_type': kind, 'actor': 'owner', 'payload': payload})
    return {
        'selftest': response,
        'task': {'task': {'id': scope['task_id'], 'company_id': scope['company_id']}},
        'run': {'run': {'id': scope['run_id'], 'task_id': scope['task_id'],
                         'company_id': scope['company_id'], 'external_system': 'hsm',
                         'status': 'success', 'finished_at': '2026-11-28T00:00:00Z',
                         'meta': {'execution_backend': server.BACKEND, 'diagnostic_kind': server.KIND,
                                  'dispatch_generation': scope['dispatch_generation'], 'call_id': scope['call_id'],
                                  'runtime_artifact_sha256': runtime, 'general_runtime_enabled': False,
                                  'workspace_baseline': copy.deepcopy(receipt)}}},
        'task_events': {'task_id': scope['task_id'], 'events': events},
        'run_story': {'schema': 'hsm.company_os.run_story.v1',
                      'scope': {'company_id': scope['company_id'], 'run_id': scope['run_id']},
                      'run': {'id': scope['run_id'], 'task_id': scope['task_id'], 'status': 'success',
                              'terminal': True, 'settlement_pending': False}, 'receipts': {}},
    }


class BaselineContractTests(unittest.TestCase):
    def check(self, captures):
        return server.validate_captures(captures, SCOPE, 'sha256:' + 'a' * 64, 'sha256:' + 'b' * 64)

    def test_complete_fixed_server_contract_is_required(self):
        self.assertEqual(self.check(fixtures()), [])
        for kind in server.CAPTURE_KINDS:
            captures = fixtures()
            del captures[kind]
            self.assertTrue(self.check(captures), kind)

    def test_generic_client_completion_is_not_a_reserved_server_receipt(self):
        captures = fixtures()
        captures['task_events']['events'][2]['event_type'] = 'tool_complete'
        self.assertIn('reserved_receipts_missing', self.check(captures))

    def test_unknown_fields_bad_observations_and_cross_scope_are_rejected(self):
        for key, value, expected in (
            ('command', 'unapproved', 'receipt_shape'), ('cleanup', 'unknown', 'boundary_unconfirmed'),
            ('source_tree_after_sha256', 'sha256:' + 'f' * 64, 'original_changed'),
            ('publication_errno', 0, 'publication_not_denied'), ('exit_code', True, 'fixture_exit'),
            ('call_id', SCOPE['task_id'], 'receipt_scope'), ('fixture_sha256', 'sha256:' + 'f' * 64, 'fixture_pin'),
        ):
            with self.subTest(key=key):
                captures = fixtures()
                captures['selftest']['workspace_baseline'][key] = value
                self.assertIn(expected, self.check(captures))

    def test_wrong_runtime_or_nonterminal_run_cannot_pass(self):
        captures = fixtures()
        captures['selftest']['runtime_artifact_sha256'] = 'sha256:' + 'f' * 64
        self.assertIn('server_runtime_mismatch', self.check(captures))
        captures = fixtures()
        captures['run_story']['run']['terminal'] = False
        self.assertIn('run_story_not_proven', self.check(captures))

    def test_other_generation_missing_admission_or_wrong_order_cannot_pass(self):
        captures = fixtures()
        captures['task_events']['events'][2]['payload']['dispatch_generation'] = SCOPE['task_id']
        self.assertIn('reserved_receipt_identity', self.check(captures))
        captures = fixtures()
        captures['task_events']['events'][0]['payload']['governance']['auth_mode'] = 'unscoped_bearer'
        self.assertIn('owner_admission_not_proven', self.check(captures))
        captures = fixtures()
        captures['task_events']['events'][2]['seq'] = 1
        self.assertIn('receipt_order', self.check(captures))


class CollectorTests(unittest.TestCase):
    def test_only_explicit_numeric_loopback_origin_is_accepted(self):
        self.assertEqual(server.validate_origin('http://127.0.0.1:39123/'), 'http://127.0.0.1:39123')
        for value in ('http://example.com:39123', 'http://localhost:39123', 'http://127.0.0.1',
                      'http://user@127.0.0.1:39123', 'http://127.0.0.1:39123/path', 'https://127.0.0.1:39123'):
            with self.subTest(value=value), self.assertRaises(ValueError):
                server.validate_origin(value)

    def test_secret_redaction_preserves_credential_ids(self):
        secret = 'synthetic-owner-material-only'
        value = {'bootstrap': {'principal_token': secret, 'principal_token_id': SCOPE['call_id']},
                 'message': 'echo ' + secret}
        safe = server.redact(value, (secret,))
        self.assertNotIn(secret, json.dumps(safe))
        self.assertEqual(safe['bootstrap']['principal_token_id'], SCOPE['call_id'])

    def test_collector_sends_only_fixed_request_and_saves_real_capture_objects(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            runtime = root / 'runtime'
            runtime.write_bytes(b'explicit unit binary fixture')
            for source in server.RUST_SOURCES:
                path = root / source
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text('explicit unit source fixture')
            captures = fixtures(runtime=digest(runtime), interpreter=digest(native_interpreter()))
            observed_requests = []

            class Reply(io.BytesIO):
                def __enter__(self):
                    return self

                def __exit__(self, *_):
                    self.close()

            class Transport:
                def open(self, request, timeout):
                    path = urlsplit(request.full_url).path
                    if request.data:
                        body = json.loads(request.data)
                        observed_requests.append(body)
                        self.assert_fixed(body)
                        value = captures['selftest']
                    elif path.endswith('/story'):
                        value = captures['run_story']
                    elif path.endswith('/events'):
                        value = captures['task_events']
                    elif '/agent-runs/' in path:
                        value = captures['run']
                    else:
                        value = captures['task']
                    return Reply(json.dumps(value).encode())

                @staticmethod
                def assert_fixed(body):
                    if set(body) != {'request_id'}:
                        raise AssertionError('collector introduced execution parameters')

            with patch('server_baseline.urllib.request.build_opener', return_value=Transport()):
                result = server.collect('http://127.0.0.1:39123', SCOPE['company_id'],
                                        'unit-bearer', 'unit-owner', runtime, root / 'evidence', root,
                                        task_id=SCOPE['task_id'])
            self.assertEqual(result['status'], 'baseline_proven')
            self.assertEqual(len(observed_requests), 1)
            self.assertEqual(json.loads((root / 'evidence/selftest.json').read_text()), captures['selftest'])
            for path in (root / 'evidence').iterdir():
                self.assertEqual(path.stat().st_mode & 0o777, 0o600)


if __name__ == '__main__':
    unittest.main()
