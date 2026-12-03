"""Check the public private-workflow boundary without touching a live database."""
import copy
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from integration_runtime import LANES, refusal_receipts, workflow_environment

PASSWORD = 'ab' * 24
SCRIPT = Path(__file__).with_name('integration_runtime.py')


def environment(kind='fresh'):
    env = {'PATH': os.environ['PATH'], 'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1',
           'HSM_COMPANY_OS_AUTO_MIGRATE': '0', 'HSM_INTEGRATION_DATABASE_KIND': kind,
           'HSM_CONSOLE_URL': 'http://127.0.0.1:21953'}
    env.update({key: f'postgresql://{user}:{PASSWORD}@127.0.0.1:55021/integration_{kind}'
                for key, user in LANES.items()})
    return env


class IntegrationBoundaryTests(unittest.TestCase):
    def test_refusal_requires_new_scoped_reason_and_status_receipt(self):
        task = '11111111-1111-4111-8111-111111111111'
        receipt = {'id': '22222222-2222-4222-8222-222222222222', 'seq': 4,
                   'event_type': 'dispatch_refused', 'payload': {
                       'reason': 'host_only_execution_event', 'http_status': 403,
                       'detail': {'error': 'host_only_execution_event'}}}
        capture = {'task_id': task, 'events': [receipt]}
        self.assertEqual(refusal_receipts(capture, task, 'host_only_execution_event', 403, 3), [receipt])
        for change in (
            lambda value: value.update(events=[]),
            lambda value: value.update(task_id='another-task'),
            lambda value: value['events'][0].update(seq=3),
            lambda value: value['events'][0]['payload'].update(reason='another-refusal'),
            lambda value: value['events'][0]['payload'].update(http_status=400),
            lambda value: value['events'][0]['payload']['detail'].update(error='another-refusal'),
        ):
            changed = copy.deepcopy(capture)
            change(changed)
            with self.assertRaises(ValueError):
                refusal_receipts(changed, task, 'host_only_execution_event', 403, 3)

    def test_exact_fresh_and_upgrade_verifier_contracts_are_accepted(self):
        for kind in ('fresh', 'upgrade'):
            self.assertEqual(workflow_environment(environment(kind)), (kind, 'http://127.0.0.1:21953'))

    def test_shared_target_wrong_role_or_crossed_cluster_are_refused(self):
        for key, change in (
            ('HSM_COMPANY_OS_DATABASE_URL', lambda value: value.replace('integration_fresh', 'company_os')),
            ('HSM_COMPANY_OS_MIGRATION_DATABASE_URL', lambda value: value.replace('company_migration_login', 'company_executor_login')),
            ('HSM_COMPANY_OS_EXECUTOR_DATABASE_URL', lambda value: value.replace(':55021/', ':55022/')),
            ('HSM_CONSOLE_URL', lambda _value: 'http://127.0.0.1:3847'),
        ):
            env = environment()
            env[key] = change(env[key])
            with self.subTest(key=key), self.assertRaises(ValueError):
                workflow_environment(env)

    def test_dotenv_or_automatic_migrations_are_refused(self):
        for key in ('HSM_COMPANY_OS_IGNORE_ENV_FILES', 'HSM_COMPANY_OS_AUTO_MIGRATE'):
            env = environment()
            del env[key]
            with self.subTest(key=key), self.assertRaises(ValueError):
                workflow_environment(env)

    def test_cli_rejects_unsafe_inputs_without_launching_or_recording_credentials(self):
        env = copy.deepcopy(environment())
        env['HSM_COMPANY_OS_DATABASE_URL'] = env['HSM_COMPANY_OS_DATABASE_URL'].replace('integration_fresh', 'operating')
        with tempfile.TemporaryDirectory() as temporary:
            out = Path(temporary) / 'must-not-be-created'
            result = subprocess.run(['python3', '-B', str(SCRIPT), '--binary', '/missing/binary',
                                     '--evidence-dir', str(out)], env=env, capture_output=True,
                                    text=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertFalse(out.exists())
            self.assertNotIn(PASSWORD, result.stdout + result.stderr)
            self.assertFalse(json.loads(result.stdout)['passed'])


if __name__ == '__main__':
    unittest.main()
