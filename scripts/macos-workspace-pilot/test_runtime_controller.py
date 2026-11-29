"""Closed controller protocol, actual fixed recipe and cancellation group boundary."""
import contextlib
import json
import os
import signal
import subprocess
import sys
import time
import unittest
import uuid
from pathlib import Path

from boundary import native_interpreter
from proxy_proof import SQUID
from runtime_fixture_controller import CHECKS, INPUT_SCHEMA, MAX_RESULT, RESULT_SCHEMA
from runtime_group_proof import run_fixed_group_proof, running_members
from test_host_agent import HostFixture

HERE = Path(__file__).resolve().parent


@contextlib.contextmanager
def controller(argv):
    process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               env={'PATH': '/usr/bin:/bin'}, start_new_session=True, close_fds=True)
    try:
        if os.getpgid(process.pid) != process.pid:
            raise RuntimeError('fixed controller did not own its group')
        yield process
    finally:
        if running_members(process.pid):
            with contextlib.suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGTERM)
            deadline = time.monotonic() + 2
            while running_members(process.pid) and time.monotonic() < deadline:
                time.sleep(0.02)
            if running_members(process.pid):
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=3)
        for stream in (process.stdin, process.stdout, process.stderr):
            stream.close()


def input_for(fixture):
    return {'schema': INPUT_SCHEMA, 'scope': {'company_id': fixture.config['company_id'],
            **{key: str(uuid.uuid4()) for key in ('task_id', 'run_id', 'dispatch_generation', 'call_id')}},
            'host_config_path': str(fixture.config_path), 'principal_token': fixture.operator_principal,
            'transport_bearer': fixture.bearer, 'runtime_execution': 'disabled'}


@unittest.skipUnless(sys.platform == 'darwin' and SQUID.exists(), 'native Mac/Squid fixture required')
class RuntimeControllerTests(unittest.TestCase):
    def invoke(self, raw):
        with controller([str(native_interpreter()), '-B', str(HERE / 'runtime_fixture_controller.py')]) as process:
            stdout, stderr = process.communicate(raw, timeout=30)
            self.assertLessEqual(len(stdout), MAX_RESULT + 1)
            self.assertEqual(len(stdout.splitlines()), 1)
            return process.returncode, json.loads(stdout), stdout + stderr

    def test_real_fixed_controller_publishes_actual_pins_and_matches_its_journal_to_api(self):
        with HostFixture() as fixture:
            fixture.operator_enabled = True
            fixture.policy['allowed_https_hosts'] = ['example.com']
            value = input_for(fixture)
            before = fixture.config_path.read_bytes()
            code, result, output = self.invoke(json.dumps(value).encode())
            self.assertEqual(code, 0, result)
            self.assertEqual(result['schema'], RESULT_SCHEMA)
            self.assertEqual(result['scope'], value['scope'])
            self.assertTrue(result['passed'])
            self.assertEqual(result['checks'], dict.fromkeys(CHECKS, True))
            self.assertIsNone(result['failure_code'])
            self.assertEqual(result['runtimeIntegration'], 'blocked')
            self.assertFalse(result['activationAvailable'])
            self.assertEqual(fixture.config_path.read_bytes(), before, 'trusted base binding was rewritten')
            self.assertEqual({key: result[key] for key in ('artifact_sha256', 'profile_sha256', 'proxy_sha256')},
                             fixture.policy['pins'])
            self.assertNotIn(fixture.bearer.encode(), output)
            self.assertNotIn(fixture.credential.encode(), output)
            self.assertNotIn(fixture.operator_principal.encode(), output)
            retained = fixture.root / ('runtime-fixture-' + value['scope']['call_id'])
            self.assertTrue((retained / 'observer.jsonl').exists())
            self.assertTrue((retained / 'host-state/observer-state.json').exists())

    def test_input_is_closed_bounded_and_transport_secret_must_match_private_binding(self):
        with HostFixture() as fixture:
            for failure in ('extra', 'enabled', 'bearer', 'multiple', 'oversized'):
                with self.subTest(failure=failure):
                    value = input_for(fixture)
                    if failure == 'extra':
                        value['command'] = 'caller-command-must-not-run'
                    elif failure == 'enabled':
                        value['runtime_execution'] = 'enabled'
                    elif failure == 'bearer':
                        value['transport_bearer'] = 'wrong-transport-' + 'x' * 32
                    raw = json.dumps(value).encode()
                    if failure == 'multiple':
                        raw += b'\n{}'
                    elif failure == 'oversized':
                        raw = b'x' * 16385
                    code, result, output = self.invoke(raw)
                    self.assertEqual(code, 1)
                    self.assertFalse(result['passed'])
                    self.assertEqual(result['failure_code'], 'integration_failed')
                    self.assertEqual(set(result['checks']), set(CHECKS))
                    self.assertFalse(any(result['checks'].values()))
                    self.assertNotIn(fixture.bearer.encode(), output)
                    self.assertNotIn(fixture.operator_principal.encode(), output)
                    self.assertFalse((fixture.root / ('runtime-fixture-' + value['scope']['call_id'])).exists())

    def test_controller_group_cancellation_leaves_no_running_owned_leader_or_helper(self):
        with HostFixture() as fixture:
            root = fixture.root / 'cancel-fixture'
            root.mkdir(mode=0o700)
            report = run_fixed_group_proof(root)
            self.assertTrue(report['passed'], report)
            self.assertEqual(report['cleanup'], 'passed')


if __name__ == '__main__':
    unittest.main()
