"""Host client behavior through owned HTTP, protected files and restart seams."""
import copy
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import host_agent as agent


def private_json(path, value):
    path.write_text(json.dumps(value))
    path.chmod(0o600)


class HostFixture:
    def __enter__(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.root = Path(self.temporary.name)
        self.root.chmod(0o700)
        self.state = self.root / 'state'
        self.state.mkdir(mode=0o700)
        self.credential = 'host-secret-' + 'a' * 32
        self.bearer = 'transport-secret-' + 'b' * 32
        self.config = {'schema': agent.CONFIG_SCHEMA, 'origin': None,
                       **{key: str(uuid.uuid4()) for key in agent.SCOPE_KEYS},
                       'credential_id': str(uuid.uuid4()), 'credential_file': str(self.root / 'credential'),
                       'transport_bearer_file': str(self.root / 'bearer'), 'state_dir': str(self.state)}
        for name in ('artifact', 'profile', 'proxy'):
            p = self.root / name
            p.write_bytes(('actual-reviewed-' + name).encode())
            self.config[name + '_path'] = str(p)
        for name, value in [('credential', self.credential), ('bearer', self.bearer)]:
            p = self.root / name
            p.write_text(value)
            p.chmod(0o600)
        self.policy = {'schema': 'company_os.macos_workspace_desired_policy.v1',
                       'scope': agent.scope(self.config), 'revision_id': str(uuid.uuid4()),
                       'allowed_https_hosts': ['pypi.org', 'registry.npmjs.org'], 'https_port': 443,
                       'pins': {name + '_sha256': agent.file_digest(self.config[name + '_path'])
                                for name in ('artifact', 'profile', 'proxy')}}
        self.requests = []
        self.acknowledgements = {}
        self.events = {}
        self.ack_bodies = []
        self.telemetry_bodies = []
        self.observer_bodies = []
        self.observer_events = {}
        self.drop_observer_once = False
        self.drop_ack_once = False
        self.revoked = False
        self.operator_enabled = False
        self.operator_principal = 'owner-fixture-' + 'c' * 32
        self.response_patch = {}
        self.redirect = False
        fixture = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def reply(self, status, value):
                data = json.dumps(value).encode()
                self.send_response(status)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def authenticated(self):
                fixture.requests.append((self.command, self.path))
                if (fixture.revoked or self.headers.get('x-hsm-macos-host-token') != fixture.credential
                        or self.headers.get('Authorization') != 'Bearer ' + fixture.bearer):
                    self.reply(401, {'error': 'credential invalid'})
                    return False
                return True

            def operator_authenticated(self):
                fixture.requests.append((self.command, self.path))
                if (not fixture.operator_enabled or self.headers.get('Authorization') != 'Bearer ' + fixture.bearer
                        or self.headers.get('x-hsm-principal-token') != fixture.operator_principal
                        or self.headers.get('x-hsm-principal-company-id') != fixture.config['company_id']):
                    self.reply(401, {})
                    return False
                return True

            def do_GET(self):
                if self.path.endswith('/host-observer-status'):
                    if self.operator_authenticated():
                        self.reply(200, fixture.observer_snapshot())
                    return
                if not self.authenticated():
                    return
                if fixture.redirect:
                    self.send_response(302)
                    self.send_header('Location', fixture.config['origin'] + '/must-not-receive-credentials')
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
                self.reply(200, dict({'schema': 'company_os.macos_workspace_host_policy.v1',
                    'scope': agent.scope(fixture.config), 'credentialId': fixture.config['credential_id'],
                    'policy': fixture.policy, 'policyDigest': agent.policy_digest(fixture.policy),
                    'runtimeIntegration': 'blocked', 'activationAvailable': False}, **fixture.response_patch))

            def do_POST(self):
                if self.path.endswith('/policies'):
                    if not self.operator_authenticated():
                        return
                    body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                    if set(body) != {'policy'} or body['policy']['scope'] != agent.scope(fixture.config):
                        self.reply(400, {})
                        return
                    fixture.policy = body['policy']
                    self.reply(201, {'policyId': str(uuid.uuid4()), 'revisionId': fixture.policy['revision_id'],
                                     'policyDigest': agent.policy_digest(fixture.policy),
                                     'runtimeIntegration': 'blocked', 'activationAvailable': False})
                    return
                if not self.authenticated():
                    return
                body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                if self.path.endswith('/acknowledgements'):
                    fixture.ack_bodies.append(body)
                    fixture.acknowledgements.setdefault(body['request_id'], body)
                    if fixture.drop_ack_once:
                        fixture.drop_ack_once = False
                        self.connection.shutdown(socket.SHUT_RDWR)
                        self.connection.close()
                        return
                    self.reply(200, {'requestId': body['request_id'], 'credentialId': fixture.config['credential_id'],
                                    'status': 'reported' if body['acknowledgement']['pins'] == fixture.policy['pins'] else 'mismatch',
                                    'receivedAt': '2026-11-29T08:00:00Z',
                                    'runtimeIntegration': 'blocked', 'activationAvailable': False})
                elif self.path.endswith('/telemetry'):
                    fixture.telemetry_bodies.append(body)
                    replayed = sum(row['event_id'] in fixture.events for row in body['events'])
                    fixture.events.update({row['event_id']: row for row in body['events']})
                    self.reply(200, {'accepted': len(body['events']) - replayed, 'replayed': replayed,
                                     'runtimeIntegration': 'blocked', 'activationAvailable': False})
                elif self.path.endswith('/observer-events'):
                    fixture.observer_bodies.append(body)
                    replayed = sum(row['event_id'] in fixture.observer_events for row in body['events'])
                    fixture.observer_events.update({row['event_id']: row for row in body['events']})
                    if fixture.drop_observer_once:
                        fixture.drop_observer_once = False
                        self.connection.shutdown(socket.SHUT_RDWR)
                        self.connection.close()
                        return
                    self.reply(200, {'accepted': len(body['events']) - replayed, 'replayed': replayed,
                                     'runtimeIntegration': 'blocked', 'activationAvailable': False})
                else:
                    self.reply(404, {})

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever)
        self.thread.start()
        self.config['origin'] = 'http://127.0.0.1:' + str(self.server.server_port)
        self.config_path = self.root / 'config.json'
        self.save_config()
        return self

    def save_config(self):
        private_json(self.config_path, self.config)

    def state_json(self):
        return json.loads((self.state / 'state.json').read_text())

    def observer_snapshot(self):
        received = datetime.now(timezone.utc).isoformat()
        events, latest = [], {}
        for event in list(self.observer_events.values()):
            row = {'eventId': event['event_id'], 'workspaceId': self.config['workspace_id'],
                   'hostId': self.config['host_id'], 'credentialId': self.config['credential_id'],
                   'credentialActive': not self.revoked, 'observedAtMs': event['observed_at_ms'],
                   'receivedAt': received, 'source': 'authenticated_host_report', 'observation': event['observation']}
            events.append(row)
            observation = event['observation']
            if observation['kind'] == 'observer_status':
                latest[observation['source']] = dict(row, observerId=observation['observer_id'],
                    observerSource=observation['source'], reportedState=observation['state'],
                    status='credential_inactive' if self.revoked else 'reported'
                    if observation['state'] == 'observing' else observation['state'], reason=observation['reason'])
        sources = [{key: value for key, value in row.items() if key not in ('eventId', 'observation')}
                   for row in latest.values()]
        return {'schema': 'company_os.macos_workspace_host_observer_status.v1', 'companyId': self.config['company_id'],
                'runtimeIntegration': 'blocked', 'activationAvailable': False, 'sources': sources, 'events': events[-100:],
                'completeness': {'limit': 100, 'sourceStatesReturned': len(sources), 'eventsReturned': min(100, len(events)),
                                 'sourceStatesTruncated': False, 'eventsTruncated': len(events) > 100}}

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        if self.thread.is_alive():
            raise RuntimeError('owned HTTP fixture failed to join')
        self.temporary.cleanup()


class HostAgentTests(unittest.TestCase):
    def test_real_http_roundtrip_caches_policy_and_reports_explicit_coverage_gaps(self):
        with HostFixture() as fixture:
            result = agent.run_once(fixture.config_path)
            self.assertEqual(result, {'status': 'reported', 'syncStatus': 'reported', 'pending': False,
                                     'runtimeIntegration': 'blocked', 'activationAvailable': False})
            state = fixture.state_json()
            self.assertEqual(state['cached_policy'], fixture.policy)
            self.assertIsNone(state['pending'])
            events = list(fixture.events.values())
            self.assertEqual(len(events), 4)
            self.assertEqual({row['observation']['kind'] for row in events},
                             {'collector_heartbeat', 'policy_cached', 'observation_gap'})
            self.assertEqual({row['observation']['reason'] for row in events
                              if row['observation']['kind'] == 'observation_gap'},
                             {'process_observation_unavailable', 'proxy_observation_unavailable'})
            self.assertEqual(os.stat(fixture.state / 'state.json').st_mode & 0o777, 0o600)
            self.assertNotIn(fixture.credential, json.dumps(state))
            self.assertNotIn(fixture.bearer, json.dumps(state))

    def test_acknowledgement_uses_observed_file_pins_not_server_desired_claims(self):
        with HostFixture() as fixture:
            expected = agent.file_digest(fixture.config['artifact_path'])
            fixture.policy['pins']['artifact_sha256'] = 'sha256:' + 'c' * 64
            fixture.config['profile_path'] = None
            fixture.save_config()
            result = agent.run_once(fixture.config_path)
            observed = fixture.ack_bodies[0]['acknowledgement']['pins']
            self.assertEqual(observed['artifact_sha256'], expected)
            self.assertIsNone(observed['profile_sha256'])
            self.assertEqual(result['syncStatus'], 'mismatch')

    def test_lost_upload_response_retains_exact_request_across_client_restart(self):
        with HostFixture() as fixture:
            fixture.drop_ack_once = True
            with self.assertRaises(agent.AgentError):
                agent.run_once(fixture.config_path)
            pending = copy.deepcopy(fixture.state_json()['pending'])
            self.assertIsNotNone(pending, 'an uncertain upload must remain retryable after restart')
            self.assertIsNotNone(pending['acknowledgement'])
            self.assertIsNotNone(pending['telemetry'])
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.ack_bodies[0], fixture.ack_bodies[1])
            self.assertEqual(fixture.telemetry_bodies[0], pending['telemetry'])
            self.assertIsNone(fixture.state_json()['pending'])

    def test_revoked_authentication_stops_followup_requests_and_marks_disconnected(self):
        with HostFixture() as fixture:
            agent.run_once(fixture.config_path)
            fixture.revoked = True
            with self.assertRaisesRegex(agent.AgentError, 'host_http_401'):
                agent.run_once(fixture.config_path)
            count = len(fixture.requests)
            with self.assertRaisesRegex(agent.AgentError, 'host_authorization_refused'):
                agent.run_once(fixture.config_path)
            self.assertEqual(len(fixture.requests), count)
            self.assertTrue(fixture.state_json()['authorization_refused'])
            self.assertEqual(fixture.state_json()['last_sync_status'], 'not_connected')

    def test_foreign_scope_or_digest_cannot_reach_acknowledgement(self):
        for patch in ({'scope': {key: str(uuid.uuid4()) for key in agent.SCOPE_KEYS}},
                      {'policyDigest': 'sha256:' + 'd' * 64}, {'activationAvailable': True}):
            with self.subTest(patch=patch), HostFixture() as fixture:
                fixture.response_patch = patch
                with self.assertRaises(agent.AgentError):
                    agent.run_once(fixture.config_path)
                self.assertEqual(fixture.ack_bodies, [])
                self.assertEqual(fixture.telemetry_bodies, [])
                self.assertIsNone(fixture.state_json()['cached_policy'])

    def test_private_configuration_and_credentials_are_required_before_network(self):
        for kind in ('config_permissions', 'credential_symlink'):
            with self.subTest(kind=kind), HostFixture() as fixture:
                if kind == 'config_permissions':
                    fixture.config_path.chmod(0o644)
                else:
                    original = Path(fixture.config['credential_file'])
                    original.rename(original.with_suffix('.original'))
                    original.symlink_to(original.with_suffix('.original'))
                with self.assertRaises((agent.AgentError, OSError)):
                    agent.run_once(fixture.config_path)
                self.assertEqual(fixture.requests, [])

    def test_second_state_writer_is_refused_without_network_or_state_replacement(self):
        with HostFixture() as fixture, agent.writer(fixture.state):
            with self.assertRaisesRegex(agent.AgentError, 'another_host_writer_is_running'):
                agent.run_once(fixture.config_path)
            self.assertEqual(fixture.requests, [])
            self.assertFalse((fixture.state / 'state.json').exists())

    def test_redirects_are_not_followed_and_nonloopback_http_is_refused(self):
        with HostFixture() as fixture:
            fixture.redirect = True
            with self.assertRaisesRegex(agent.AgentError, 'host_http_302'):
                agent.run_once(fixture.config_path)
            self.assertEqual(len(fixture.requests), 1)
            self.assertNotIn('must-not-receive-credentials', fixture.requests[0][1])
        for value in ('http://example.com', 'http://127.0.0.2', 'https://token@example.com',
                      'https://example.com/?token=secret'):
            with self.assertRaises(agent.AgentError):
                agent.origin(value)
        self.assertEqual(agent.origin('https://example.com'), 'https://example.com')

    def test_missing_artifact_reports_gap_without_inventing_an_acknowledgement(self):
        with HostFixture() as fixture:
            Path(fixture.config['artifact_path']).unlink()
            result = agent.run_once(fixture.config_path)
            self.assertEqual(result['syncStatus'], 'not_connected')
            self.assertEqual(fixture.ack_bodies, [])
            self.assertIn({'kind': 'observation_gap', 'reason': 'artifact_read_failed'},
                          [event['observation'] for event in fixture.events.values()])

    def test_bounded_foreground_cli_retries_transient_failure_without_secret_output(self):
        with HostFixture() as fixture:
            fixture.drop_ack_once = True
            result = subprocess.run([sys.executable, '-B', agent.__file__, '--config', str(fixture.config_path),
                                     '--iterations', '2', '--interval-seconds', '1'],
                                    capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            rows = [json.loads(line) for line in result.stdout.splitlines()]
            self.assertEqual([row['status'] for row in rows], ['failed', 'reported'])
            self.assertEqual(fixture.ack_bodies[0], fixture.ack_bodies[1])
            self.assertNotIn(fixture.credential, result.stdout + result.stderr)
            self.assertNotIn(fixture.bearer, result.stdout + result.stderr)


if __name__ == '__main__':
    unittest.main()
