#!/usr/bin/env python3
"""Owned Mac observers through the real API in disposable fresh/upgrade lanes."""
import argparse
import base64
import copy
import json
import os
import secrets
import signal
import socket
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

import host_agent
from boundary import native_interpreter
from control_plane_runtime import desired_policy, governance_receipts
from host_transport_runtime import assert_blocked, host_request, require, seed_expired, write_private
from integration_runtime import Api, LANES, OwnedServer, workflow_environment
from lifecycle import Session, group_alive
from native_proof import digest, save_report
from observer_wire import parse_record
from proxy_proof import SQUID
from server_baseline import redact, valid_uuid

SCHEMA = 'company_os.macos_workspace_host_observer_events.v1'
STATUS_SCHEMA = 'company_os.macos_workspace_host_observer_status.v1'
SOURCES = {'owned_process_lifecycle', 'explicit_proxy_decisions'}


def event(observation, stamp=None):
    return {'event_id': str(uuid.uuid4()), 'observed_at_ms': stamp or time.time_ns() // 1_000_000,
            'observation': observation}


def status_event(source, state='observing', reason=None, stamp=None):
    return event({'kind': 'observer_status', 'observer_id': str(uuid.uuid4()),
                  'source': source, 'state': state, 'reason': reason}, stamp)


def snapshot(value, company):
    require(set(value) == {'schema', 'companyId', 'runtimeIntegration', 'activationAvailable',
                           'sources', 'events', 'completeness'}, 'observer snapshot shape mismatch')
    require(value['schema'] == STATUS_SCHEMA and value['companyId'] == company,
            'observer snapshot identity mismatch')
    assert_blocked(value)
    for row in value['sources']:
        require(row['source'] == 'authenticated_host_report' and row['observerSource'] in SOURCES
                and row['status'] in ('reported', 'stale', 'unavailable', 'stopped', 'credential_inactive'),
                'observer source provenance/status mismatch')
    for row in value['events']:
        require(row['source'] == 'authenticated_host_report' and row['observation']['kind'] in
                ('owned_process_lifecycle', 'proxy_decision', 'observer_status'),
                'observer event provenance mismatch')
    require(value['completeness'] == {'limit': 100, 'sourceStatesReturned': len(value['sources']),
        'eventsReturned': len(value['events']),
        'sourceStatesTruncated': value['completeness']['sourceStatesTruncated'],
        'eventsTruncated': value['completeness']['eventsTruncated']}, 'observer completeness mismatch')
    require(len(value['events']) <= 100 and len(value['sources']) <= 100,
            'observer projection exceeded bounds')
    return value


def connect_status(port, credential, target):
    """Complete one real CONNECT without retaining request headers or bodies."""
    with socket.create_connection(('127.0.0.1', port), timeout=5) as stream:
        auth = base64.b64encode(credential.encode()).decode('ascii')
        stream.sendall((f'CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n'
                        f'Proxy-Authorization: Basic {auth}\r\n\r\n').encode('ascii'))
        data = bytearray()
        while b'\r\n\r\n' not in data and len(data) < 16384:
            part = stream.recv(1)
            if not part:
                break
            data.extend(part)
        require(b'\r\n\r\n' in data, 'owned proxy response incomplete')
        return int(bytes(data).split(b' ', 2)[1])


def exercise(api, origin, bearer, companies, server, work, environ, capture, report, hidden):
    from owned_observer import OwnedObserver

    company, owner = companies[0]
    other_company, other_owner = companies[1]
    base = f'/api/company/companies/{company}/workspace-security'
    scope = {'company_id': company, 'workspace_id': str(uuid.uuid4()), 'host_id': str(uuid.uuid4())}
    path = base + '/hosts/' + scope['host_id'] + '/observer-events'
    batch = lambda events: {'schema': SCHEMA, 'scope': dict(scope), 'events': events}
    seen = set()

    def refusal(request_path, body, expected, reason, token, actor, receipted=True, principal=None):
        value = host_request(origin, bearer, request_path, token, body, expected, principal)
        require(reason in (value.get('error'), value.get('reason_code')), 'observer refusal reason mismatch')
        capture('refusal-' + str(len(report['refusals'])), value)
        if receipted:
            rows = api.request(f'/api/company/companies/{company}/governance/events'
                               '?action=company_mutation_refused&limit=200')
            matched = governance_receipts(rows, reason, expected, seen, actor=actor)
            seen.update(row['id'] for row in matched)
            capture('refusal-ledger-' + str(len(report['refusals'])), rows)
        report['refusals'].append({'status': expected, 'reason': reason, 'receipted': receipted})

    refusal(path, batch([status_event('owned_process_lifecycle')]), 503,
            'macos_host_transport_disabled', None, 'owner', False, owner)
    server.stop()
    server.env.update(HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE='1', HSM_MACOS_WORKSPACE_HOST_TRANSPORT='1')
    server.start(False)
    report['checks']['observer_transport_opt_in_and_runtime_blocked'] = True
    issue = {'request_id': str(uuid.uuid4()), 'workspace_id': scope['workspace_id'],
             'host_id': scope['host_id'], 'expires_in_seconds': 3600}
    issued = api.request(base + '/hosts/credentials', issue, expected=201)
    assert_blocked(issued)
    token, credential = issued['token'], issued['credentialId']
    hidden.append(token)
    capture('credential-issued', issued)
    actor = 'macos-host:' + credential
    empty = snapshot(capture('empty-observer-status', api.request(base + '/host-observer-status')), company)
    require(empty['sources'] == [] and empty['events'] == [], 'observer invented coverage without sources')
    for presented in (None, 'hsmmh_' + 'b' * 64):
        refusal(path, batch([status_event('owned_process_lifecycle')]), 401,
                'macos_host_credential_invalid', presented, actor, False, owner)
    operator_read = host_request(origin, bearer, base + '/host-observer-status', token, expected=401)
    require(isinstance(operator_read.get('error'), str), 'host token gained operator read authority')
    capture('host-token-operator-read-refused', operator_read)
    wrong_host = base + '/hosts/' + str(uuid.uuid4()) + '/observer-events'
    refusal(wrong_host, batch([status_event('owned_process_lifecycle')]), 403,
            'macos_host_scope_mismatch', token, actor)
    wrong_scope = batch([status_event('owned_process_lifecycle')])
    wrong_scope['scope']['workspace_id'] = str(uuid.uuid4())
    refusal(path, wrong_scope, 403, 'macos_host_scope_mismatch', token, actor)
    foreign = f'/api/company/companies/{other_company}/workspace-security/hosts/{scope["host_id"]}/observer-events'
    refusal(foreign, batch([status_event('owned_process_lifecycle')]), 401,
            'macos_host_credential_invalid', token, actor, False)
    require(host_request(origin, 'wrong-bearer', path, token, batch([status_event('owned_process_lifecycle')]),
                         expected=401).get('error') is not None, 'observer bypassed transport bearer')
    report['checks']['mandatory_bearer_host_auth_and_scope'] = True

    home = work / 'observer-client'
    home.mkdir(mode=0o700)
    state_dir = home / 'state'
    state_dir.mkdir(mode=0o700)
    config = {'schema': host_agent.CONFIG_SCHEMA, 'origin': origin, **scope,
        'credential_id': credential, 'credential_file': str(home / 'credential'),
        'transport_bearer_file': str(home / 'bearer'), 'state_dir': str(state_dir),
        'observer_journal_path': str(home / 'observer.ndjson')}
    for name in ('artifact', 'profile', 'proxy'):
        write_private(home / name, 'fixed observer proof ' + name + '\n')
        config[name + '_path'] = str(home / name)
    write_private(home / 'credential', token)
    write_private(home / 'bearer', bearer)
    config_path = home / 'config.json'
    write_private(config_path, config)
    policy = desired_policy(company, host_agent.file_digest(config['artifact_path']))
    policy['scope'] = scope
    policy['pins'] = {name + '_sha256': host_agent.file_digest(config[name + '_path'])
                      for name in ('artifact', 'profile', 'proxy')}
    capture('desired-policy', api.request(base + '/policies', {'policy': policy}, expected=201))
    observer = OwnedObserver(Path(config['observer_journal_path']), scope)
    session = Session(work / 'owned-session', observer=observer)

    def read_status(name=None):
        value = snapshot(api.request(base + '/host-observer-status'), company)
        return capture(name, value) if name else value

    def deliver_until(predicate):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            result = host_agent.run_once(config_path)
            require(result['pending'] is False, 'observer client retained failed delivery')
            value = read_status()
            if predicate(value):
                return value
            time.sleep(0.2)
        raise ValueError('real observer delivery did not reach expected state')

    try:
        session.start()
        require(connect_status(session.port, session.credential, 'example.com:443') == 200,
                'real allowed CONNECT failed')
        require(connect_status(session.port, session.credential, 'example.com:80') == 403,
                'real disallowed CONNECT failed')
        require(connect_status(session.port, 'pilot:invalid', 'example.com:443') == 407,
                'real unauthenticated CONNECT failed')

        def observed(value):
            observations = [row['observation'] for row in value['events']]
            outcomes = {row['outcome'] for row in observations if row['kind'] == 'proxy_decision'}
            roles = {row['role'] for row in observations if row['kind'] == 'owned_process_lifecycle'
                     and row['phase'] == 'spawned'}
            return (outcomes >= {'connect_completed', 'policy_denied', 'authentication_denied'}
                    and roles == {'workspace_leader', 'proxy_leader'} and
                    {row['observerSource'] for row in value['sources'] if row['status'] == 'reported'} == SOURCES)

        connected = capture('real-observers-connected', deliver_until(observed))
        require(all(row['observerId'] == observer.observer_id for row in connected['sources']),
                'real source generation lost its identity')
        legacy = capture('legacy-host-status-with-observers', api.request(base + '/host-status'))
        assert_blocked(legacy)
        require(all(row['observation']['kind'] in ('collector_heartbeat', 'policy_cached', 'observation_gap')
                    for row in legacy['telemetry']['events']), 'observer events leaked into accepted v1 projection')
        report['checks']['real_owned_process_and_squid_journal_to_api'] = True
        report['checks']['legacy_v1_projection_compatible'] = True
        report['native_components'] = {'squid_sha256': digest(SQUID),
            'interpreter_sha256': digest(native_interpreter()),
            'sandbox_sha256': digest(Path('/usr/bin/sandbox-exec')),
            'owned_squid_configuration_sha256': digest(session.config)}
    finally:
        session.close()
    require(all(process is None or process.poll() is not None and not group_alive(process.pid)
                for process in (session.proxy, session.workload)), 'owned observer processes remain alive')
    stopped = capture('real-observers-stopped', deliver_until(lambda value:
        {row['observerSource'] for row in value['sources'] if row['status'] == 'stopped'} == SOURCES
        and {row['observation']['role'] for row in value['events']
             if row['observation']['kind'] == 'owned_process_lifecycle'
             and row['observation']['phase'] == 'exited'} == {'workspace_leader', 'proxy_leader'}))
    producer_events = [parse_record(line, scope) for line in
                       Path(config['observer_journal_path']).read_bytes().splitlines(keepends=True)]
    capture('actual-producer-events', {'scope': scope, 'observerId': observer.observer_id,
                                      'events': producer_events})
    delivered = {row['eventId']: row for row in stopped['events']}
    require(all(row['event_id'] in delivered and delivered[row['event_id']]['observation'] == row['observation']
                for row in producer_events), 'actual producer events lost or changed in API delivery')
    report['checks']['real_exit_stop_reports_and_owned_cleanup'] = True

    # Replay exact real producer events, including status, without refreshing receipt ages.
    originals = [{'event_id': row['eventId'], 'observed_at_ms': row['observedAtMs'],
                  'observation': row['observation']} for row in stopped['events']]
    original_times = {row['eventId']: row['receivedAt'] for row in stopped['events']}
    for index in range(0, len(originals), 32):
        part = originals[index:index + 32]
        replay = host_request(origin, bearer, path, token, batch(part))
        require(replay['accepted'] == 0 and replay['replayed'] == len(part), 'observer retry duplicated events')
        assert_blocked(replay)
    replayed = read_status('exact-replay-status')
    require({row['eventId']: row['receivedAt'] for row in replayed['events']} == original_times,
            'observer replay refreshed receipt time')
    server.stop()
    server.start(False)
    restarted = read_status('observer-status-after-server-restart')
    require({row['eventId']: row['receivedAt'] for row in restarted['events']} == original_times,
            'server restart changed observer receipts')
    conflict = copy.deepcopy(originals[0])
    conflict['observed_at_ms'] -= 1
    fresh = status_event('owned_process_lifecycle', 'stopped')
    refusal(path, batch([fresh, conflict]), 409, 'macos_host_event_conflict', token, actor)
    require(all(row['eventId'] != fresh['event_id'] for row in read_status()['events']),
            'conflicting observer batch partially committed')
    report['checks']['exact_retry_receipt_age_and_atomic_conflict'] = True

    malformed = batch([status_event('owned_process_lifecycle')])
    malformed['events'][0]['observation']['argv'] = ['private-canary']
    refusal(path, malformed, 400, 'macos_host_request_invalid', token, actor)
    future = status_event('owned_process_lifecycle', stamp=time.time_ns() // 1_000_000 + 60_000)
    refusal(path, batch([future]), 400, 'macos_host_request_invalid', token, actor)
    duplicate = status_event('owned_process_lifecycle')
    refusal(path, batch([duplicate, duplicate]), 400, 'macos_host_request_invalid', token, actor)
    # Old ingress cannot silently accept the new observer vocabulary.
    old = dict(batch([status_event('owned_process_lifecycle')]), schema='company_os.macos_workspace_host_events.v1')
    refusal(path.rsplit('/', 1)[0] + '/telemetry', old, 400, 'macos_host_request_invalid', token, actor)
    report['checks']['closed_metadata_future_duplicate_and_v1_refusal'] = True

    Path(config['observer_journal_path']).rename(home / 'observer-held.ndjson')
    missing = capture('missing-real-observer-journal', deliver_until(lambda value:
        len(value['sources']) == 2 and all(row['status'] == 'unavailable'
            and row['reason'] == 'source_missing' for row in value['sources'])))
    require(all(row['reportedState'] == 'unavailable' for row in missing['sources']),
            'missing journal produced a source heartbeat')
    report['checks']['actual_journal_loss_reports_gap'] = True

    # Source state is independent from the latest100 event history.
    stale = [status_event(source, stamp=time.time_ns() // 1_000_000 - 60_000) for source in SOURCES]
    host_request(origin, bearer, path, token, batch(stale))
    stale_view = read_status('stale-observer-status')
    require(all(row['status'] == 'stale' for row in stale_view['sources']), 'old observation claimed current coverage')
    gaps = [status_event(source, 'unavailable', 'source_missing') for source in SOURCES]
    host_request(origin, bearer, path, token, batch(gaps))
    for _ in range(4):
        rows = [event({'kind': 'proxy_decision', 'observer_id': str(uuid.uuid4()),
            'proxy_instance_id': str(uuid.uuid4()), 'source_event_sha256': 'sha256:' + 'a' * 64,
            'destination_host': None, 'destination_port': None, 'outcome': 'policy_denied',
            'http_status': 403, 'request_bytes': 0, 'reply_bytes': 0}) for _ in range(32)]
        host_request(origin, bearer, path, token, batch(rows))
    capped = read_status('capped-observer-status')
    require(len(capped['events']) == 100 and capped['completeness']['eventsTruncated'] is True
            and len(capped['sources']) == 2
            and all(row['status'] == 'unavailable' and row['reason'] == 'source_missing'
                    for row in capped['sources']), 'event cap hid current source gaps')
    legacy = capture('legacy-host-status-after-observer-cap', api.request(base + '/host-status'))
    require(bool(legacy['telemetry']['events']) and all(row['observation']['kind'] in
        ('collector_heartbeat', 'policy_cached', 'observation_gap') for row in legacy['telemetry']['events']),
        'new stream starved old event projection')
    report['checks']['stale_sources_and_independent_capped_projection'] = True

    expired_id, expired_token = str(uuid.uuid4()), 'hsmmh_' + secrets.token_hex(32)
    hidden.append(expired_token)
    seed_expired(environ, company, scope['workspace_id'], scope['host_id'], expired_id, expired_token)
    refusal(path, batch([status_event('owned_process_lifecycle')]), 401,
            'macos_host_credential_invalid', expired_token, 'macos-host:' + expired_id)
    assert_blocked(capture('credential-revoked', api.request(base + '/hosts/credentials/revoke',
                                                            {'credential_id': credential})))
    refusal(path, batch([status_event('owned_process_lifecycle')]), 401,
            'macos_host_credential_invalid', token, actor)
    inactive = read_status('inactive-observer-status')
    require(all(row['status'] == 'credential_inactive' and row['credentialActive'] is False
                for row in inactive['sources']), 'revocation left connected observer coverage')
    try:
        host_agent.run_once(config_path)
    except host_agent.AgentError:
        pass
    else:
        raise ValueError('observer-attached client continued after revocation')
    require(host_agent.private_json(state_dir / 'state.json')['authorization_refused'] is True,
            'observer-attached client did not retire revoked authorization')
    report['checks']['expiry_revocation_refusals_and_projection'] = True
    api.company, api.principal = other_company, other_owner
    foreign_view = snapshot(capture('other-company-observers', api.request(
        f'/api/company/companies/{other_company}/workspace-security/host-observer-status')), other_company)
    require(foreign_view['sources'] == [] and foreign_view['events'] == [], 'observer snapshot crossed company')
    api.company, api.principal = company, owner
    report['checks']['cross_company_projection_isolation'] = True
    report['refusal_receipt_ids'] = sorted(seen)


def run(binary, evidence_root, source_root, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, origin = workflow_environment(environ)
    binary, source_root = Path(binary).resolve(), Path(source_root).resolve()
    require(binary.is_file() and os.access(binary, os.X_OK), 'compiled candidate binary required')
    evidence = Path(evidence_root).resolve() / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(parents=True, mode=0o700)
    hidden = [environ[key] for key in LANES]
    bearer, platform = secrets.token_hex(32), secrets.token_hex(32)
    hidden += [bearer, platform]
    report = {'schema': 'hsm.macos_workspace_observers.runtime.v1', 'passed': False,
        'database_lane': kind, 'checks': {}, 'refusals': [], 'cleanup': 'pending',
        'runtimeIntegration': 'blocked', 'activationAvailable': False,
        'coverage': 'owned leader lifecycle and completed owned Squid requests only',
        'driver_sha256': digest(Path(__file__)), 'runtime_artifact_sha256': digest(binary), 'artifacts': {}}
    server = None

    def capture(name, value):
        path = evidence / (name + '.json')
        save_report(path, redact(value, hidden))
        report['artifacts'][name] = digest(path)
        return value

    try:
        paths = [Path(__file__).resolve().relative_to(source_root)]
        for folder in ('src/company_os/workspace_security_control/host_transport',
                       'crates/company-os-core/src/workspace_security'):
            paths.extend(path.relative_to(source_root) for path in (source_root / folder).glob('*.rs'))
        for name in ('host_agent.py', 'lifecycle.py', 'owned_observer.py', 'observer_delivery.py', 'observer_wire.py'):
            paths.append(Path('scripts/macos-workspace-pilot') / name)
        report['source_artifacts'] = {str(path): digest(source_root / path) for path in paths}
        with tempfile.TemporaryDirectory(prefix='mac-observers-', dir='/private/tmp') as temporary:
            work = Path(temporary)
            env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL', *LANES) if key in environ}
            env.update({'HOME': str(work / 'home'), 'TMPDIR': str(work), 'HSMII_HOME': str(work / 'hsmii'),
                'HSM_COMPANY_OS_AUTH_HOME': str(work / 'auth'), 'APP_ENV': 'development',
                'HSM_HARNESS_CHECKPOINT_DIR': str(work / 'checkpoints'),
                'HSM_HARNESS_TOOL_CHECKPOINT_DIR': str(work / 'tool-checkpoints'),
                'HSM_COMPANY_API_BEARER_TOKEN': bearer, 'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN': platform,
                'HSM_COMPANY_OS_PLATFORM_PRINCIPAL': 'mac-observer-fixture',
                'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'HSM_COMPANY_OS_AUTO_MIGRATE': '0',
                'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS': environ.get('HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS', ''),
                'HSM_COMPANY_OS_COMPANION': '1', 'HSM_CONSOLE_URL': origin,
                'HSM_MACOS_PACKAGE0_PYTHON_PATH': str(native_interpreter()),
                'HSM_MACOS_PACKAGE0_PYTHON_SHA256': digest(native_interpreter()), 'RUST_LOG': 'warn'})
            for key in ('HOME', 'HSMII_HOME', 'HSM_COMPANY_OS_AUTH_HOME',
                        'HSM_HARNESS_CHECKPOINT_DIR', 'HSM_HARNESS_TOOL_CHECKPOINT_DIR'):
                Path(env[key]).mkdir(mode=0o700)
            api = Api(origin, bearer, platform)
            server = OwnedServer(binary, work, env, api)
            try:
                server.start(False)
                companies = []
                for index in range(2):
                    created = api.request('/api/company/companies', {'slug': 'mac-observer-' + uuid.uuid4().hex,
                        'display_name': f'Private observers {kind} {index}', 'lifecycle': 'fixture',
                        'hsmii_home': str(work / f'company-{index}')}, expected=201)
                    company = created.get('company', {}).get('id')
                    owner = created.get('bootstrap', {}).get('governance', {}).get('principal_token')
                    require(valid_uuid(company) and isinstance(owner, str) and owner.startswith('hsmp_'),
                            'private company bootstrap failed')
                    hidden.append(owner)
                    capture('bootstrap-' + str(index), created)
                    companies.append((company, owner))
                api.company, api.principal = companies[0]
                exercise(api, origin, bearer, companies, server, work, environ, capture, report, hidden)
            finally:
                server.stop()
            report['cleanup'] = 'passed'
            report['passed'] = len(report['checks']) == 11 and all(report['checks'].values())
    except (OSError, ValueError, RuntimeError, host_agent.AgentError, subprocess.SubprocessError) as error:
        report['error'] = redact(str(error), hidden)
    finally:
        if server is not None:
            report['server_cleanup'] = server.outcomes
            capture('server-log', {'log': server.log.decode(errors='replace')})
        save_report(evidence / 'observers.json', report)
    return report, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--source-root', type=Path, default=Path.cwd())
    parser.add_argument('--evidence-dir', type=Path, required=True)
    args = parser.parse_args()

    def interrupted(_signum, _frame):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, interrupted)
    try:
        report, evidence = run(args.binary, args.evidence_dir, args.source_root)
    except (OSError, ValueError, KeyboardInterrupt) as error:
        print(json.dumps({'passed': False, 'reason': type(error).__name__}))
        return 1
    print(json.dumps({'passed': report['passed'], 'database_lane': report['database_lane'],
                      'evidence': str(evidence), 'error': report.get('error')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
