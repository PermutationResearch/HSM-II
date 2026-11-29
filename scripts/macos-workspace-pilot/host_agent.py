#!/usr/bin/env python3
"""Foreground Mac policy/report transport; never installs or enables a runtime."""
import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import re
import stat
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

from observer_wire import ObserverError

MAX_BYTES = 256 * 1024
CONFIG_SCHEMA = 'company_os.macos_workspace_host_client.v1'
STATE_SCHEMA = 'company_os.macos_workspace_host_client_state.v1'
SCOPE_KEYS = ('company_id', 'workspace_id', 'host_id')
CONFIG_KEYS = {'schema', 'origin', *SCOPE_KEYS, 'credential_id', 'credential_file',
               'transport_bearer_file', 'artifact_path', 'profile_path', 'proxy_path', 'state_dir'}
DIGEST = re.compile(r'sha256:[0-9a-f]{64}\Z')
STATUSES = {'not_connected', 'reported', 'mismatch', 'stale'}


class AgentError(Exception):
    """A fixed, secret-free reason suitable for operator output."""


class HttpFailure(AgentError):
    def __init__(self, status):
        self.status = status
        super().__init__('host_http_' + str(status))


def require(condition, reason):
    if not condition:
        raise AgentError(reason)


def identity(value):
    try:
        parsed = uuid.UUID(value) if isinstance(value, str) else None
        require(parsed is not None and parsed.int != 0 and str(parsed) == value, 'invalid_identity')
    except ValueError:
        raise AgentError('invalid_identity') from None
    return value


def closed(value, keys, reason='unsupported_response'):
    require(isinstance(value, dict) and set(value) == set(keys), reason)
    return value


def blocked(value):
    require(value.get('runtimeIntegration') == 'blocked' and value.get('activationAvailable') is False,
            'runtime_boundary_changed')


def private_directory(path):
    path = Path(path)
    info = path.lstat()
    require(not path.is_symlink() and stat.S_ISDIR(info.st_mode) and info.st_uid == os.getuid()
            and stat.S_IMODE(info.st_mode) == 0o700, 'private_directory_required')
    return path


def private_bytes(path):
    path = Path(path)
    private_directory(path.parent)
    descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(descriptor, 'rb') as stream:
        info = os.fstat(stream.fileno())
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600 and info.st_size <= MAX_BYTES,
                'private_file_required')
        data = stream.read(MAX_BYTES + 1)
    require(len(data) <= MAX_BYTES, 'private_file_exceeds_bound')
    return data


def private_json(path):
    try:
        return json.loads(private_bytes(path))
    except (UnicodeError, json.JSONDecodeError):
        raise AgentError('private_json_invalid') from None


def atomic_json(path, value):
    path = Path(path)
    private_directory(path.parent)
    if os.path.lexists(path):
        private_bytes(path)
    data = json.dumps(value, separators=(',', ':'), ensure_ascii=True).encode() + b'\n'
    require(len(data) <= MAX_BYTES, 'state_exceeds_bound')
    descriptor, temporary = tempfile.mkstemp(prefix='.host-state-', dir=path.parent)
    try:
        with os.fdopen(descriptor, 'wb') as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        directory = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def origin(value):
    require(isinstance(value, str) and len(value) <= 2048, 'invalid_origin')
    try:
        target = urllib.parse.urlsplit(value)
        port = target.port
    except ValueError:
        raise AgentError('invalid_origin') from None
    require(not target.username and not target.password and not target.query and not target.fragment
            and target.path in ('', '/') and target.hostname and (port is None or 1 <= port <= 65535),
            'invalid_origin')
    loopback = target.hostname in ('localhost', '127.0.0.1', '::1')
    require(target.scheme == 'https' or (target.scheme == 'http' and loopback), 'https_or_loopback_required')
    return value.rstrip('/')


def load_config(path):
    value = private_json(path)
    require(isinstance(value, dict) and (set(value) == CONFIG_KEYS
            or set(value) == CONFIG_KEYS | {'observer_journal_path'}), 'unsupported_configuration')
    require(value['schema'] == CONFIG_SCHEMA, 'unsupported_configuration')
    value['origin'] = origin(value['origin'])
    for key in (*SCOPE_KEYS, 'credential_id'):
        identity(value[key])
    for key in ('credential_file', 'transport_bearer_file', 'artifact_path', 'state_dir'):
        require(isinstance(value[key], str) and Path(value[key]).is_absolute(), 'absolute_path_required')
    for key in ('profile_path', 'proxy_path'):
        require(value[key] is None or isinstance(value[key], str) and Path(value[key]).is_absolute(),
                'absolute_path_required')
    if 'observer_journal_path' in value:
        require(isinstance(value['observer_journal_path'], str)
                and Path(value['observer_journal_path']).is_absolute(), 'absolute_path_required')
    private_directory(value['state_dir'])
    return value


def secret(path):
    try:
        value = private_bytes(path).decode('ascii').strip()
    except UnicodeError:
        raise AgentError('credential_invalid') from None
    require(re.fullmatch(r'[\x21-\x7e]{24,512}', value) is not None, 'credential_invalid')
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        return None


class Transport:
    def __init__(self, config, deadline=None):
        self.origin = config['origin']
        self.base = ('/api/company/companies/' + config['company_id']
                     + '/workspace-security/hosts/' + config['host_id'])
        self.headers = {'Authorization': 'Bearer ' + secret(config['transport_bearer_file']),
                        'x-hsm-macos-host-token': secret(config['credential_file']),
                        'Content-Type': 'application/json'}
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
        self.deadline = deadline

    def request(self, suffix, body=None):
        data = None if body is None else json.dumps(body, separators=(',', ':')).encode()
        require(data is None or len(data) <= MAX_BYTES, 'request_exceeds_bound')
        request = urllib.request.Request(self.origin + self.base + suffix, data=data, headers=self.headers)
        timeout = 10 if self.deadline is None else min(10, self.deadline - time.monotonic())
        require(timeout > 0, 'host_transport_deadline')
        try:
            response = self.opener.open(request, timeout=timeout)
        except urllib.error.HTTPError as error:
            error.close()
            raise HttpFailure(error.code) from None
        except (OSError, urllib.error.URLError):
            raise AgentError('host_transport_unavailable') from None
        with response:
            require(200 <= response.status < 300, 'unexpected_http_response')
            data = response.read(MAX_BYTES + 1)
        require(self.deadline is None or time.monotonic() <= self.deadline, 'host_transport_deadline')
        require(len(data) <= MAX_BYTES, 'response_exceeds_bound')
        try:
            value = json.loads(data)
        except (UnicodeError, json.JSONDecodeError):
            raise AgentError('response_json_invalid') from None
        require(isinstance(value, dict), 'response_object_required')
        return value


def scope(config):
    return {key: config[key] for key in SCOPE_KEYS}


def policy_digest(policy):
    closed(policy, {'schema', 'scope', 'revision_id', 'allowed_https_hosts', 'https_port', 'pins'},
           'unsupported_desired_policy')
    require(policy['schema'] == 'company_os.macos_workspace_desired_policy.v1'
            and policy['https_port'] == 443, 'unsupported_desired_policy')
    closed(policy['scope'], SCOPE_KEYS, 'policy_scope_invalid')
    for value in policy['scope'].values():
        identity(value)
    identity(policy['revision_id'])
    hosts = policy['allowed_https_hosts']
    require(isinstance(hosts, list) and 1 <= len(hosts) <= 64 and all(isinstance(host, str) for host in hosts)
            and len(set(hosts)) == len(hosts),
            'policy_hosts_invalid')
    for host in hosts:
        require(isinstance(host, str) and len(host) <= 253 and '.' in host
                and re.fullmatch(r'[0-9.]+', host) is None
                and all(1 <= len(label) <= 63 and re.fullmatch(r'[a-z0-9](?:[a-z0-9-]*[a-z0-9])?', label)
                        for label in host.split('.')), 'policy_hosts_invalid')
    pins = closed(policy['pins'], {'artifact_sha256', 'profile_sha256', 'proxy_sha256'}, 'policy_pins_invalid')
    require(all(value is None and key != 'artifact_sha256' or isinstance(value, str) and DIGEST.fullmatch(value)
                for key, value in pins.items()), 'policy_pins_invalid')
    wire = {'schema': policy['schema'], 'scope': {key: policy['scope'][key] for key in SCOPE_KEYS},
            'revision_id': policy['revision_id'], 'allowed_https_hosts': sorted(hosts), 'https_port': 443,
            'pins': {key: pins[key] for key in ('artifact_sha256', 'profile_sha256', 'proxy_sha256')}}
    return 'sha256:' + hashlib.sha256(json.dumps(wire, separators=(',', ':'), ensure_ascii=True).encode()).hexdigest()


def file_digest(path):
    with Path(path).open('rb') as stream:
        before = os.fstat(stream.fileno())
        require(stat.S_ISREG(before.st_mode), 'artifact_read_failed')
        value = 'sha256:' + hashlib.file_digest(stream, 'sha256').hexdigest()
        after = os.fstat(stream.fileno())
    require((before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns)
            == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns), 'artifact_changed_during_read')
    return value


@contextlib.contextmanager
def writer(state_dir):
    root = private_directory(state_dir)
    descriptor = os.open(root / '.writer.lock', os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(descriptor)
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                and stat.S_IMODE(info.st_mode) == 0o600, 'private_lock_required')
        try:
            fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise AgentError('another_host_writer_is_running') from None
        yield
    finally:
        os.close(descriptor)


def new_event(observation):
    return {'event_id': str(uuid.uuid4()), 'observed_at_ms': time.time_ns() // 1_000_000,
            'observation': observation}


def validate_ack_response(value, request_id, credential_id):
    closed(value, {'requestId', 'status', 'receivedAt', 'credentialId', 'runtimeIntegration', 'activationAvailable'})
    blocked(value)
    require(value['requestId'] == request_id and value['credentialId'] == credential_id
            and value['status'] in STATUSES and isinstance(value['receivedAt'], str), 'acknowledgement_response_invalid')
    return value['status']


def flush(transport, state, state_path, credential_id):
    pending = state['pending']
    if pending is None:
        return
    if pending['acknowledgement'] is not None:
        body = pending['acknowledgement']
        value = transport.request('/acknowledgements', body)
        state['last_sync_status'] = validate_ack_response(value, body['request_id'], credential_id)
        pending['acknowledgement'] = None
        atomic_json(state_path, state)
    if pending['telemetry'] is not None:
        body = pending['telemetry']
        value = transport.request('/telemetry', body)
        closed(value, {'accepted', 'replayed', 'runtimeIntegration', 'activationAvailable'})
        blocked(value)
        require(type(value['accepted']) is int and type(value['replayed']) is int
                and value['accepted'] >= 0 and value['replayed'] >= 0
                and value['accepted'] + value['replayed'] == len(body['events']), 'telemetry_response_invalid')
        pending['telemetry'] = None
        atomic_json(state_path, state)
    state['pending'] = None
    atomic_json(state_path, state)


def read_state(config):
    expected_scope = scope(config)
    state_path = Path(config['state_dir']) / 'state.json'
    state = (private_json(state_path) if state_path.exists() else
             {'schema': STATE_SCHEMA, 'scope': expected_scope, 'credential_id': config['credential_id'],
              'cached_policy': None, 'pending': None, 'last_sync_status': 'not_connected',
              'last_error': None, 'pending_gap': None, 'authorization_refused': False})
    closed(state, {'schema', 'scope', 'credential_id', 'cached_policy', 'pending', 'last_sync_status',
                   'last_error', 'pending_gap', 'authorization_refused'}, 'unsupported_state')
    require(state['schema'] == STATE_SCHEMA and state['scope'] == expected_scope
            and state['credential_id'] == config['credential_id'], 'state_scope_or_credential_changed')
    require(not state['authorization_refused'], 'host_authorization_refused')
    return state


def checked_policy(value, config):
    closed(value, {'schema', 'scope', 'credentialId', 'policy', 'policyDigest',
                   'runtimeIntegration', 'activationAvailable'})
    blocked(value)
    require(value['schema'] == 'company_os.macos_workspace_host_policy.v1'
            and value['scope'] == scope(config) and value['credentialId'] == config['credential_id'],
            'policy_response_scope_invalid')
    policy = value['policy']
    digest = None if policy is None else policy_digest(policy)
    require(value['policyDigest'] == digest and (policy is None or policy['scope'] == scope(config)),
            'policy_digest_or_scope_invalid')
    return policy, digest


def budget(seconds):
    require(type(seconds) in (int, float) and 0.1 <= seconds <= 10, 'invalid_sync_budget')
    return time.monotonic() + seconds


def fetch_policy_snapshot(config_path, timeout_seconds=3):
    """A current authenticated fetch for preparation, never an execution grant."""
    config = load_config(config_path)
    with writer(config['state_dir']):
        state = read_state(config)
        try:
            policy, digest = checked_policy(Transport(config, budget(timeout_seconds)).request('/policy'), config)
        except HttpFailure as error:
            if error.status in (401, 403):
                state['authorization_refused'] = True
                state['last_sync_status'] = 'not_connected'
                state['last_error'] = str(error)
                atomic_json(Path(config['state_dir']) / 'state.json', state)
            raise
        return {'scope': scope(config), 'credential_id': config['credential_id'], 'policy': policy,
                'policy_sha256': digest, 'fetched_at_ms': time.time_ns() // 1_000_000,
                'fetched_at_monotonic': time.monotonic(), 'runtimeIntegration': 'blocked',
                'activationAvailable': False}


def _run_once(config_path, deadline=None, include_snapshot=False):
    config = load_config(config_path)
    expected_scope = scope(config)
    state_path = Path(config['state_dir']) / 'state.json'
    with writer(config['state_dir']):
        transport = Transport(config, deadline)
        state = read_state(config)
        phase = 'upload'
        try:
            flush(transport, state, state_path, config['credential_id'])
            observing = set()
            if 'observer_journal_path' in config:
                from observer_delivery import deliver
                observing = deliver(config, transport, private_json, atomic_json)
            phase = 'fetch'
            value = transport.request('/policy')
            policy, digest = checked_policy(value, config)
            fetched_ms, fetched_monotonic = time.time_ns() // 1_000_000, time.monotonic()
            pins = None
            events = [new_event({'kind': 'collector_heartbeat'})]
            for source, reason in (('owned_process_lifecycle', 'process_observation_unavailable'),
                                   ('explicit_proxy_decisions', 'proxy_observation_unavailable')):
                if source not in observing:
                    events.append(new_event({'kind': 'observation_gap', 'reason': reason}))
            acknowledgement = None
            if policy is None:
                require(value['policyDigest'] is None, 'policy_digest_invalid')
                state['last_sync_status'] = 'not_connected'
            else:
                state['cached_policy'] = policy
                atomic_json(state_path, state)
                events.append(new_event({'kind': 'policy_cached', 'revision_id': policy['revision_id'], 'policy_sha256': digest}))
                try:
                    pins = {name + '_sha256': file_digest(config[name + '_path'])
                            if config[name + '_path'] is not None else None for name in ('artifact', 'profile', 'proxy')}
                    acknowledgement = {'request_id': str(uuid.uuid4()), 'acknowledgement': {
                        'schema': 'company_os.macos_workspace_sync_ack.v1', 'scope': expected_scope,
                        'revision_id': policy['revision_id'], 'policy_sha256': digest, 'pins': pins,
                        'reported_at_ms': time.time_ns() // 1_000_000}}
                except (OSError, AgentError):
                    state['last_sync_status'] = 'not_connected'
                    events.append(new_event({'kind': 'observation_gap', 'reason': 'artifact_read_failed'}))
            if state['pending_gap']:
                events.append(new_event({'kind': 'observation_gap', 'reason': state['pending_gap']}))
            state['cached_policy'] = policy
            state['last_error'] = None
            state['pending_gap'] = None
            state['pending'] = {'acknowledgement': acknowledgement, 'telemetry': {
                'schema': 'company_os.macos_workspace_host_events.v1', 'scope': expected_scope, 'events': events}}
            atomic_json(state_path, state)
            phase = 'upload'
            flush(transport, state, state_path, config['credential_id'])
        except (OSError, AgentError, ObserverError) as error:
            if isinstance(error, HttpFailure) and error.status in (401, 403):
                state['authorization_refused'] = True
                state['last_sync_status'] = 'not_connected'
            state['last_error'] = str(error) if isinstance(error, (AgentError, ObserverError)) else 'host_io_failed'
            state['pending_gap'] = 'policy_fetch_failed' if phase == 'fetch' else 'upload_failed'
            atomic_json(state_path, state)
            raise AgentError(state['last_error']) from None
        result = {'status': 'reported', 'syncStatus': state['last_sync_status'], 'pending': state['pending'] is not None,
                  'runtimeIntegration': 'blocked', 'activationAvailable': False}
        if include_snapshot:
            return {'result': result, 'scope': expected_scope, 'credential_id': config['credential_id'],
                    'policy': policy, 'policy_sha256': digest, 'pins': pins,
                    'fetched_at_ms': fetched_ms, 'fetched_at_monotonic': fetched_monotonic}
        return result


def run_once(config_path):
    return _run_once(config_path)


def checked_sync(config_path, timeout_seconds=3):
    """Current validated sync data, explicitly not native execution authorization."""
    return _run_once(config_path, budget(timeout_seconds), include_snapshot=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--config', type=Path, required=True)
    parser.add_argument('--once', action='store_true')
    parser.add_argument('--iterations', type=int, default=1)
    parser.add_argument('--interval-seconds', type=int, default=5)
    args = parser.parse_args()
    if not 1 <= args.iterations <= 360 or not 1 <= args.interval_seconds <= 300 or args.once and args.iterations != 1:
        parser.error('use one to 360 iterations and one to 300 seconds between iterations')
    try:
        require(sys.platform == 'darwin', 'macos_host_required')
        result = 0
        for index in range(args.iterations):
            try:
                print(json.dumps(run_once(args.config)), flush=True)
                result = 0
            except (OSError, AgentError) as error:
                reason = str(error) if isinstance(error, AgentError) else 'host_io_failed'
                print(json.dumps({'status': 'failed', 'reason': reason,
                                  'runtimeIntegration': 'blocked', 'activationAvailable': False}), flush=True)
                result = 1
                if reason not in {'host_transport_unavailable', 'host_http_408', 'host_http_429',
                                  'host_http_500', 'host_http_502', 'host_http_503', 'host_http_504'}:
                    return result
            if index + 1 < args.iterations:
                time.sleep(args.interval_seconds)
        return result
    except AgentError as error:
        print(json.dumps({'status': 'failed', 'reason': str(error),
                          'runtimeIntegration': 'blocked', 'activationAvailable': False}))
        return 1
    except KeyboardInterrupt:
        return 130


if __name__ == '__main__':
    raise SystemExit(main())
