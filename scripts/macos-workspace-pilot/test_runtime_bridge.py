"""Actual policy/HTTP and owned-process seams for disabled Mac preparation."""
import contextlib
import copy
import os
import signal
import sys
import time
import unittest
import uuid
from pathlib import Path
from unittest import mock

import host_agent as host
from lifecycle import group_alive
from proxy_proof import SQUID
from runtime_bridge import child_environment_clean, make_fixed_bridge, start_fixed_fixture
from test_host_agent import HostFixture


@contextlib.contextmanager
def fixture_bridge(hosts=None):
    with HostFixture() as fixture:
        fixture.policy['allowed_https_hosts'] = ['example.com']
        root = fixture.root / 'runtime'
        root.mkdir(mode=0o700)
        bridge = make_fixed_bridge(fixture.config_path, root, hosts=hosts)
        try:
            yield fixture, bridge
        finally:
            bridge.close()


def publish_actual_policy(fixture, bridge):
    policy = copy.deepcopy(fixture.policy)
    policy['revision_id'] = str(uuid.uuid4())
    policy['pins'] = bridge.snapshot()['pins']
    fixture.policy = policy


@unittest.skipUnless(sys.platform == 'darwin' and SQUID.exists(), 'native Mac/Squid fixture required')
class RuntimeBridgeTests(unittest.TestCase):
    def test_prepare_and_matching_reconcile_never_spawn_and_use_actual_bytes(self):
        with fixture_bridge() as (fixture, bridge), mock.patch('subprocess.Popen', side_effect=AssertionError('unexpected spawn')):
            prepared = bridge.prepare()
            self.assertEqual(prepared['phase'], 'prepared')
            self.assertFalse(prepared['execution_enabled'])
            self.assertIsNone(prepared['policy_revision_id'])
            self.assertEqual(bridge.reconcile()['reason'], 'actual_pins_mismatch')
            for name, path in (('artifact_sha256', bridge.session.script), ('profile_sha256', bridge.session.profile),
                               ('proxy_sha256', SQUID)):
                self.assertEqual(prepared['pins'][name], host.file_digest(path))
            publish_actual_policy(fixture, bridge)
            matching = bridge.reconcile()
            self.assertEqual(matching['phase'], 'prepared_matching')
            self.assertEqual(matching['policy_revision_id'], fixture.policy['revision_id'])
            self.assertIsNone(bridge.session.proxy)
            self.assertIsNone(bridge.session.workload)
            self.assertFalse(matching['execution_enabled'])
            self.assertEqual(matching['runtimeIntegration'], 'blocked')

    def test_explicit_hosts_must_match_current_authenticated_policy_before_preparation(self):
        with fixture_bridge(hosts=('pypi.org',)) as (_, bridge):
            with self.assertRaisesRegex(host.AgentError, 'desired_hosts_mismatch'):
                bridge.prepare()
            self.assertIsNone(bridge.session)

    def test_preparation_uses_fresh_policy_instead_of_cached_host_allowlist(self):
        with fixture_bridge() as (fixture, bridge):
            host.run_once(bridge.config_path)  # Caches old policy; future artifacts do not exist yet.
            fixture.policy['allowed_https_hosts'] = ['pypi.org']
            fixture.policy['revision_id'] = str(uuid.uuid4())
            bridge.prepare()
            self.assertEqual(bridge.session.hosts, ('pypi.org',))

    def test_prepared_profile_tampering_refuses_fixed_spawn(self):
        with fixture_bridge() as (fixture, bridge):
            bridge.prepare()
            publish_actual_policy(fixture, bridge)
            bridge.reconcile()
            with bridge.session.profile.open('a') as stream:
                stream.write('\n; changed after pinning\n')
            with mock.patch('subprocess.Popen', side_effect=AssertionError('tampered fixture spawned')):
                with self.assertRaisesRegex(host.AgentError, 'matching_policy_required'):
                    start_fixed_fixture(bridge)
            self.assertEqual(bridge.phase, 'retired')
            self.assertIsNone(bridge.session.proxy)

    def test_session_start_refuses_changed_prepared_profile_before_any_spawn(self):
        with fixture_bridge() as (_, bridge):
            bridge.prepare()
            with bridge.session.profile.open('a') as stream:
                stream.write('\n; changed prepared material\n')
            with mock.patch('subprocess.Popen', side_effect=AssertionError('unverified prepared fixture attempted to spawn')):
                with self.assertRaisesRegex(RuntimeError, 'prepared fixed fixture bytes changed'):
                    bridge.session.start()
            self.assertIsNone(bridge.session.proxy)

    def test_bound_revision_change_retires_prepared_generation_without_rebinding(self):
        with fixture_bridge() as (fixture, bridge):
            bridge.prepare()
            publish_actual_policy(fixture, bridge)
            bridge.reconcile()
            bound = bridge.bound_revision
            fixture.policy['revision_id'] = str(uuid.uuid4())
            result = bridge.reconcile()
            self.assertEqual((result['phase'], result['reason']), ('retired', 'policy_revision_changed'))
            self.assertEqual(bridge.bound_revision, bound)
            with self.assertRaisesRegex(host.AgentError, 'fixed_generation_retired'):
                start_fixed_fixture(bridge)

    def test_fixed_active_generation_retires_and_joins_for_revision_auth_source_and_proxy_loss(self):
        cases = ('policy_revision_changed', 'host_authorization_refused', 'observer_source_failed', 'proxy_lost')
        for reason in cases:
            with self.subTest(reason=reason), fixture_bridge() as (fixture, bridge):
                bridge.prepare()
                publish_actual_policy(fixture, bridge)
                self.assertEqual(bridge.reconcile()['phase'], 'prepared_matching')
                active = start_fixed_fixture(bridge, poll_seconds=0.1)
                self.assertTrue(child_environment_clean(bridge))
                self.assertEqual(bridge.snapshot()['phase'], 'fixture_running')
                self.assertFalse(bridge.snapshot()['execution_enabled'])
                if reason == 'policy_revision_changed':
                    fixture.policy['revision_id'] = str(uuid.uuid4())
                elif reason == 'host_authorization_refused':
                    fixture.revoked = True
                elif reason == 'observer_source_failed':
                    bridge.observer.raw_path.rename(fixture.root / 'preserved-proxy-source')
                else:
                    os.kill(bridge.session.proxy.pid, signal.SIGKILL)
                stopped = active.wait(timeout=10)
                self.assertEqual((stopped['phase'], active.reason), ('retired', reason))
                self.assertFalse(active.worker.is_alive())
                self.assertFalse(bridge.observer.worker.is_alive())
                for process in (bridge.session.proxy, bridge.session.workload):
                    self.assertIsNotNone(process.poll())
                    self.assertFalse(group_alive(process.pid))
                self.assertTrue(Path(bridge.config['observer_journal_path']).exists())
                if reason == 'host_authorization_refused':
                    state = host.private_json(Path(bridge.config['state_dir']) / 'state.json')
                    self.assertTrue(state['authorization_refused'])
                    pending = (Path(bridge.config['state_dir']) / 'observer-state.json').read_bytes()
                    with self.assertRaisesRegex(host.AgentError, 'host_authorization_refused'):
                        bridge.report_once()
                    self.assertEqual((Path(bridge.config['state_dir']) / 'observer-state.json').read_bytes(), pending)
                with self.assertRaisesRegex(host.AgentError, 'fixed_generation_retired'):
                    start_fixed_fixture(bridge)

    def test_journal_loss_still_joins_the_owned_fixture_without_deleting_preserved_history(self):
        with fixture_bridge() as (fixture, bridge):
            bridge.prepare()
            publish_actual_policy(fixture, bridge)
            bridge.reconcile()
            active = start_fixed_fixture(bridge, poll_seconds=0.1)
            journal = Path(bridge.config['observer_journal_path'])
            historical = fixture.root / 'preserved-observer-journal'
            journal.rename(historical)
            result = active.wait(timeout=10)
            self.assertEqual(result['reason'], 'observer_source_failed')
            self.assertEqual(result['phase'], 'retired')
            self.assertTrue(historical.exists())
            self.assertFalse(bridge.observer.worker.is_alive())
            self.assertTrue(all(process.poll() is not None for process in (bridge.session.proxy, bridge.session.workload)))


class CheckedPolicySnapshotTests(unittest.TestCase):
    def test_fetch_is_current_authenticated_and_does_not_acknowledge_missing_artifacts(self):
        with HostFixture() as fixture:
            snapshot = host.fetch_policy_snapshot(fixture.config_path)
            self.assertEqual(snapshot['policy'], fixture.policy)
            self.assertEqual(snapshot['policy_sha256'], host.policy_digest(fixture.policy))
            self.assertTrue(0 <= time.monotonic() - snapshot['fetched_at_monotonic'] < 1)
            self.assertEqual(fixture.ack_bodies, [])
            self.assertEqual(fixture.telemetry_bodies, [])
            fixture.revoked = True
            with self.assertRaisesRegex(host.AgentError, 'host_http_401'):
                host.fetch_policy_snapshot(fixture.config_path)
            count = len(fixture.requests)
            with self.assertRaisesRegex(host.AgentError, 'host_authorization_refused'):
                host.fetch_policy_snapshot(fixture.config_path)
            self.assertEqual(len(fixture.requests), count)


if __name__ == '__main__':
    unittest.main()
