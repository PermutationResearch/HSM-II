#!/usr/bin/env python3
"""Prove authenticated host transport only in owned fresh/upgrade database lanes."""
import argparse
import copy
import hashlib
import json
import os
import secrets
import signal
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

import host_agent
from boundary import native_interpreter
from control_plane_runtime import desired_policy, governance_receipts, sql_denied, sql_json, sql_probe
from integration_runtime import Api, LANES, OwnedServer, workflow_environment
from native_proof import digest, save_report
from server_baseline import NoRedirect, redact, valid_uuid

TABLES = ('company_macos_host_credentials', 'company_macos_host_revocations',
          'company_macos_host_acknowledgements', 'company_macos_host_events')
SOURCES = ('src/company_os/workspace_security_control/host_transport/mod.rs',
           'src/company_os/workspace_security_control/host_transport/auth.rs',
           'src/company_os/workspace_security_control/host_transport/operator.rs',
           'src/company_os/workspace_security_control/host_transport/ingress.rs',
           'src/company_os/workspace_security_control/host_transport/snapshot.rs',
           'src/company_os/http_ops.rs', 'src/company_os/work_package_governance.rs',
           'crates/company-os-core/src/workspace_security/macos_host.rs',
           'migrations/20261129073000__macos_workspace_host_transport.sql',
           'scripts/macos-workspace-pilot/host_agent.py')


def require(condition, message):
    if not condition:
        raise ValueError(message)


def write_private(path, value):
    path = Path(path)
    with open(path, 'x', encoding='utf-8', opener=lambda name, flags: os.open(name, flags, 0o600)) as stream:
        stream.write(value if isinstance(value, str) else json.dumps(value))


def host_request(origin, bearer, path, token=None, body=None, expected=200, principal=None):
    headers = {'Authorization': 'Bearer ' + bearer, 'Content-Type': 'application/json'}
    if token is not None:
        headers['x-hsm-macos-host-token'] = token
    if principal is not None:
        headers['x-hsm-principal-token'] = principal
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    request = urllib.request.Request(origin + path, headers=headers,
        data=None if body is None else json.dumps(body).encode())
    try:
        response = opener.open(request, timeout=10)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        data, status = response.read(256 * 1024 + 1), response.status
    require(status == expected, f'host API status {status}, expected {expected}')
    require(len(data) <= 256 * 1024, 'host API response exceeded bound')
    value = json.loads(data)
    require(isinstance(value, dict), 'host API response must be an object')
    return value


def assert_blocked(value):
    require(value.get('runtimeIntegration') == 'blocked' and value.get('activationAvailable') is False,
            'host transport enabled runtime integration')


def host_status(value, company):
    require(set(value) == {'schema', 'companyId', 'runtimeIntegration', 'activationAvailable',
                           'sync', 'telemetry', 'completeness'}, 'host snapshot shape mismatch')
    assert_blocked(value)
    require(value['schema'] == 'company_os.macos_workspace_host_status.v1'
            and value['companyId'] == company, 'host snapshot company/schema mismatch')
    require(value['sync']['status'] in host_agent.STATUSES and len(value['sync']['acks']) <= 100,
            'host snapshot sync contract mismatch')
    require(value['telemetry']['status'] in ('not_connected', 'host_reports_only')
            and len(value['telemetry']['events']) <= 100, 'host snapshot telemetry contract mismatch')
    for row in value['telemetry']['events']:
        require(row['source'] == 'authenticated_host_report' and row['observation']['kind'] in
                ('collector_heartbeat', 'policy_cached', 'observation_gap'), 'host report promoted to server diagnostic')
    require(value['completeness'] == {'limit': 100, 'acksReturned': len(value['sync']['acks']),
            'eventsReturned': len(value['telemetry']['events']), 'truncated': False}, 'host snapshot completeness mismatch')
    return value


def seed_expired(environ, company, workspace, host, credential, token):
    target = urllib.parse.urlsplit(environ['HSM_COMPANY_OS_MIGRATION_DATABASE_URL'])
    env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in environ}
    env.update(PGHOST=target.hostname, PGPORT=str(target.port), PGUSER=target.username,
               PGPASSWORD=target.password, PGDATABASE=target.path[1:], PGCONNECT_TIMEOUT='5')
    hashed = hashlib.sha256(token.encode()).hexdigest()
    source = ("SET ROLE hsm_company_migration_owner;\nBEGIN;\n"
              f"SELECT public.company_set_tenant_context('{company}'::uuid);\n"
              "INSERT INTO public.company_macos_host_credentials"
              "(id,company_id,workspace_id,host_id,token_hash,created_by,created_at,expires_at) VALUES("
              f"'{credential}'::uuid,'{company}'::uuid,'{workspace}'::uuid,'{host}'::uuid,'{hashed}',"
              "'owner',now()-interval '2 hours',now()-interval '1 hour');\nCOMMIT;\n")
    result = subprocess.run(['psql', '-X', '-qAt', '-v', 'ON_ERROR_STOP=1'], input=source,
                             env=env, capture_output=True, text=True, timeout=20)
    require(result.returncode == 0, 'private expired-credential fixture insertion failed')


def redaction_probe(api, company, capture):
    subject = str(uuid.uuid4())
    canary = 'hsmmh_' + 'a' * 64
    created = api.request(f'/api/company/companies/{company}/governance/events', {
        'actor': 'owner', 'action': 'host_token_redaction_probe', 'subject_type': 'macos_workspace_host',
        'subject_id': subject, 'payload': {'note': 'review ' + canary + ' now'}}, expected=201)
    event = created.get('event', {})
    capture('redaction-write-observation', {'event_id': event.get('id'),
        'observed_note': event.get('payload', {}).get('note')})
    readback = api.request(f'/api/company/companies/{company}/governance/events'
                          f'?action=host_token_redaction_probe&subject_id={subject}&limit=10')
    rows = readback.get('events', [])
    capture('redaction-read-observation', {'matching_events': len(rows),
        'notes': [row.get('payload', {}).get('note') for row in rows]})
    require(valid_uuid(event.get('id')) and len(rows) == 1 and rows[0]['id'] == event['id']
            and event.get('payload', {}).get('note') == 'review [redacted] now'
            and rows[0].get('payload', {}).get('note') == 'review [redacted] now',
            'host token prefix was not redacted before governance persistence')


def exercise_host(api, origin, bearer, company, other_company, owner, other_owner,
                  server, work, environ, capture, report, hidden):
    base = f'/api/company/companies/{company}/workspace-security'
    scope = {'company_id': company, 'workspace_id': str(uuid.uuid4()), 'host_id': str(uuid.uuid4())}
    issue = {'request_id': str(uuid.uuid4()), 'workspace_id': scope['workspace_id'],
             'host_id': scope['host_id'], 'expires_in_seconds': 3600}
    seen = set()
    refusal_index = 0

    def refusal(path, body, status, reason, token=None, actor='owner', principal=None, receipt=True):
        nonlocal refusal_index
        value = (api.request(path, body, expected=status) if actor == 'owner' and token is None and principal is None
                 else host_request(origin, bearer, path, token, body, status, principal))
        require(reason in (value.get('error'), value.get('reason_code')), 'host refusal reason mismatch')
        capture('refusal-' + str(refusal_index), value)
        if receipt:
            rows = api.request(f'/api/company/companies/{company}/governance/events'
                               '?action=company_mutation_refused&limit=200')
            found = governance_receipts(rows, reason, status, seen, actor=actor)
            seen.update(row['id'] for row in found)
            capture('refusal-ledger-' + str(refusal_index), rows)
        refusal_index += 1

    refusal(base + '/hosts/credentials', issue, 503, 'macos_host_transport_disabled')
    server.stop()
    server.env['HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE'] = '1'
    server.env['HSM_MACOS_WORKSPACE_HOST_TRANSPORT'] = '1'
    server.start(False)
    report['checks']['host_transport_disabled_by_default_receipted'] = True
    issued = api.request(base + '/hosts/credentials', issue, expected=201)
    token = issued.get('token')
    require(isinstance(token, str) and token.startswith('hsmmh_') and len(token) == 70,
            'host credential must be show-once cryptographic token')
    hidden.append(token)
    assert_blocked(issued)
    require(issued['credentialId'] == issue['request_id'] and issued['companyId'] == company
            and issued['workspaceId'] == scope['workspace_id'] and issued['hostId'] == scope['host_id'],
            'issued credential identity mismatch')
    capture('credential-issued', issued)
    credential = issued['credentialId']
    host_actor = 'macos-host:' + credential
    path = base + '/hosts/' + scope['host_id']
    empty = capture('no-desired-policy', host_request(origin, bearer, path + '/policy', token))
    assert_blocked(empty)
    require(empty['policy'] is None and empty['policyDigest'] is None and empty['scope'] == scope,
            'host invented desired policy')
    # Transport or a company principal cannot substitute for a host credential.
    for presented in (None, 'hsmmh_' + 'b' * 64):
        value = host_request(origin, bearer, path + '/policy', presented, expected=401, principal=owner)
        require(value.get('error') == 'macos_host_credential_invalid', 'missing/invalid host token was accepted')
    api.company, api.principal = other_company, other_owner
    before_foreign = api.request(f'/api/company/companies/{other_company}/governance/events'
                                '?action=company_mutation_refused&limit=200')
    api.company, api.principal = company, owner
    foreign = f'/api/company/companies/{other_company}/workspace-security/hosts/{scope["host_id"]}/policy'
    value = host_request(origin, bearer, foreign, token, expected=401)
    require(value.get('error') == 'macos_host_credential_invalid', 'host token crossed company boundary')
    api.company, api.principal = other_company, other_owner
    after_foreign = api.request(f'/api/company/companies/{other_company}/governance/events'
                               '?action=company_mutation_refused&limit=200')
    require(after_foreign == before_foreign, 'unattributable credential wrote a target-tenant refusal')
    api.company, api.principal = company, owner
    refusal(base + '/hosts/' + str(uuid.uuid4()) + '/policy', None, 403, 'macos_host_scope_mismatch',
            token=token, actor=host_actor)
    report['checks']['mandatory_host_auth_and_independent_scope'] = True

    client_home = work / 'host-client'
    client_home.mkdir(mode=0o700)
    state_dir = client_home / 'state'
    state_dir.mkdir(mode=0o700)
    config = {'schema': host_agent.CONFIG_SCHEMA, 'origin': origin, **scope,
              'credential_id': credential, 'credential_file': str(client_home / 'credential'),
              'transport_bearer_file': str(client_home / 'bearer'), 'state_dir': str(state_dir)}
    for name in ('artifact', 'profile', 'proxy'):
        file = client_home / name
        write_private(file, 'owned transport proof ' + name + '\n')
        config[name + '_path'] = str(file)
    write_private(client_home / 'credential', token)
    write_private(client_home / 'bearer', bearer)
    policy = desired_policy(company, host_agent.file_digest(config['artifact_path']))
    policy['scope'] = scope
    policy['pins'] = {name + '_sha256': host_agent.file_digest(config[name + '_path'])
                      for name in ('artifact', 'profile', 'proxy')}
    created = capture('desired-policy', api.request(base + '/policies', {'policy': policy}, expected=201))
    require(created['policyDigest'] == host_agent.policy_digest(policy), 'server/client policy digests differ')
    config_path = client_home / 'config.json'
    write_private(config_path, config)
    report['disposable_workspace'] = {'workspace_id': scope['workspace_id'], 'host_id': scope['host_id'],
        'temporary_path': str(client_home), 'scope': 'owned synthetic artifact/profile/proxy files; no operating workspace or runtime'}
    result = capture('actual-host-client', host_agent.run_once(config_path))
    require(result['syncStatus'] == 'reported' and result['pending'] is False, 'real client roundtrip did not report matching pins')
    cache = host_agent.private_json(state_dir / 'state.json')
    require(cache['cached_policy'] == policy and cache['pending'] is None, 'actual host did not cache exact desired policy')
    connected = host_status(capture('connected-host-status', api.request(base + '/host-status')), company)
    require(connected['sync']['status'] == 'reported' and len(connected['sync']['acks']) == 1
            and connected['telemetry']['status'] == 'host_reports_only'
            and len(connected['telemetry']['events']) == 4, 'dashboard did not project actual host reports')
    observed = connected['sync']['acks'][0]
    require(observed['pins'] == policy['pins'] and observed['credentialId'] == credential
            and observed['credentialActive'] is True, 'host acknowledgement lost actual provenance or pins')
    report['checks']['actual_client_cache_pins_and_dashboard'] = True

    latest = sql_json(sql_probe(environ, 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL', company,
        'SELECT json_build_object(\'request_id\',request_id,\'acknowledgement\',acknowledgement) '
        f"FROM company_macos_host_acknowledgements WHERE credential_id='{credential}'::uuid;"))
    replay = host_request(origin, bearer, path + '/acknowledgements', token, latest)
    require(replay['requestId'] == latest['request_id'] and replay['receivedAt'] == observed['receivedAt'],
            'ack replay changed its identity or receipt time')
    changed = copy.deepcopy(latest)
    changed['acknowledgement']['pins']['artifact_sha256'] = 'sha256:' + 'e' * 64
    refusal(path + '/acknowledgements', changed, 409, 'macos_host_ack_conflict', token, host_actor)
    events = sql_json(sql_probe(environ, 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL', company,
        f"SELECT json_agg(event ORDER BY event_id) FROM company_macos_host_events WHERE credential_id='{credential}'::uuid;"))
    batch = {'schema': 'company_os.macos_workspace_host_events.v1', 'scope': scope, 'events': events}
    replay = host_request(origin, bearer, path + '/telemetry', token, batch)
    require(replay['accepted'] == 0 and replay['replayed'] == 4, 'telemetry retry was not idempotent')
    conflict = copy.deepcopy(events[0])
    conflict['observation'] = {'kind': 'observation_gap', 'reason': 'upload_failed'}
    fresh = host_agent.new_event({'kind': 'collector_heartbeat'})
    invalid = dict(batch, events=[fresh, conflict])
    refusal(path + '/telemetry', invalid, 409, 'macos_host_event_conflict', token, host_actor)
    after = host_status(capture('after-atomic-conflict', api.request(base + '/host-status')), company)
    require(len(after['telemetry']['events']) == 4 and all(row['eventId'] != fresh['event_id']
            for row in after['telemetry']['events']), 'conflicting batch partially committed')
    report['checks']['idempotent_retry_and_atomic_conflicts'] = True

    wrong_scope = copy.deepcopy(latest)
    wrong_scope['request_id'] = str(uuid.uuid4())
    wrong_scope['acknowledgement']['scope']['workspace_id'] = str(uuid.uuid4())
    refusal(path + '/acknowledgements', wrong_scope, 403, 'macos_host_scope_mismatch', token, host_actor)
    malformed = dict(latest, activationAvailable=True)
    refusal(path + '/acknowledgements', malformed, 400, 'macos_host_request_invalid', token, host_actor)
    future = copy.deepcopy(latest)
    future['request_id'] = str(uuid.uuid4())
    future['acknowledgement']['reported_at_ms'] = time.time_ns() // 1_000_000 + 60_000
    refusal(path + '/acknowledgements', future, 400, 'macos_host_request_invalid', token, host_actor)
    spoof = dict(batch, events=[dict(fresh, observation={'kind': 'server_diagnostic', 'receipt': {}})])
    refusal(path + '/telemetry', spoof, 400, 'macos_host_request_invalid', token, host_actor)
    extra_field = dict(batch, events=[dict(fresh, observation={
        'kind': 'collector_heartbeat', 'command': 'forbidden'})])
    refusal(path + '/telemetry', extra_field, 400, 'macos_host_request_invalid', token, host_actor)
    for invalid_events in ([fresh, fresh], [host_agent.new_event({'kind': 'collector_heartbeat'}) for _ in range(33)]):
        refusal(path + '/telemetry', dict(batch, events=invalid_events), 400,
                'macos_host_request_invalid', token, host_actor)
    no_principal = host_request(origin, bearer, base + '/policies', token, {'policy': policy}, expected=401)
    require(isinstance(no_principal.get('error'), str), 'host token gained operator mutation authority')
    require(api.request(base)['telemetry']['status'] == 'not_connected', 'host events contaminated canonical server diagnostics')
    report['checks']['closed_reports_scoped_refusals_and_no_runtime_authority'] = True

    stale = copy.deepcopy(latest)
    stale['request_id'] = str(uuid.uuid4())
    stale['acknowledgement']['reported_at_ms'] = time.time_ns() // 1_000_000 - 20_000
    require(host_request(origin, bearer, path + '/acknowledgements', token, stale)['status'] == 'stale',
            'old report was presented as fresh')
    updated = copy.deepcopy(policy)
    updated['revision_id'] = str(uuid.uuid4())
    api.request(base + '/policies', {'policy': updated}, expected=201)
    mismatch = host_status(capture('desired-revision-mismatch', api.request(base + '/host-status')), company)
    require(mismatch['sync']['status'] == 'mismatch', 'desired policy replacement did not retire the old match')
    require(host_agent.run_once(config_path)['syncStatus'] == 'reported', 'actual client did not observe replacement revision')
    report['checks']['freshness_and_current_revision_assessment'] = True

    expired_id, expired_token = str(uuid.uuid4()), 'hsmmh_' + secrets.token_hex(32)
    hidden.append(expired_token)
    seed_expired(environ, company, scope['workspace_id'], scope['host_id'], expired_id, expired_token)
    refusal(path + '/policy', None, 401, 'macos_host_credential_invalid', expired_token, 'macos-host:' + expired_id)
    revoked = capture('revoked-credential', api.request(base + '/hosts/credentials/revoke', {'credential_id': credential}))
    assert_blocked(revoked)
    refusal(path + '/policy', None, 401, 'macos_host_credential_invalid', token, host_actor)
    try:
        host_agent.run_once(config_path)
        raise ValueError('real host client continued after revocation')
    except host_agent.AgentError:
        pass
    require(host_agent.private_json(state_dir / 'state.json')['authorization_refused'], 'client did not retire revoked authorization')
    final = host_status(capture('revoked-host-status', api.request(base + '/host-status')), company)
    require(final['sync']['status'] == 'not_connected' and final['sync']['acks'][0]['credentialActive'] is False,
            'revoked credential left a connected status')
    report['checks']['expired_revoked_credentials_and_client_retirement'] = True

    for lane in ('HSM_COMPANY_OS_DATABASE_URL', 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL'):
        for table in TABLES:
            rows = sql_json(sql_probe(environ, lane, company,
                f"SELECT coalesce(json_agg(DISTINCT company_id),'[]'::json) FROM public.{table};"))
            require(rows == [company], 'host SQL tenant read leaked or lost scope')
            foreign_rows = sql_json(sql_probe(environ, lane, other_company,
                f"SELECT coalesce(json_agg(DISTINCT company_id),'[]'::json) FROM public.{table};"))
            require(foreign_rows == [], 'other tenant could read the populated host table')
    sql_denied(sql_probe(environ, 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL', company,
                        'SELECT token_hash FROM public.company_macos_host_credentials;'), '42501')
    columns = {'company_macos_host_credentials': 'created_by', 'company_macos_host_revocations': 'created_by',
               'company_macos_host_acknowledgements': 'body_digest', 'company_macos_host_events': 'body_digest'}
    for lane in LANES:
        for table, column in columns.items():
            for verb in ('UPDATE', 'DELETE'):
                statement = f'UPDATE public.{table} SET {column}={column}' if verb == 'UPDATE' else f'DELETE FROM public.{table}'
                outcome = sql_probe(environ, lane, company, statement + f" WHERE company_id='{company}'::uuid;")
                sql_denied(outcome, '23514' if lane == 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL' else '42501')
    api.company, api.principal = other_company, other_owner
    other = host_status(capture('other-company-host-status', api.request(
        f'/api/company/companies/{other_company}/workspace-security/host-status')), other_company)
    require(other['sync']['acks'] == [] and other['telemetry']['events'] == [], 'host snapshot crossed company')
    api.company, api.principal = company, owner
    report['governance_refusal_receipt_ids'] = sorted(seen)
    report['checks']['tenant_rls_and_append_only_role_boundaries'] = True


def run(binary, evidence_root, source_root, environ=None, redaction_only=False):
    environ = dict(os.environ if environ is None else environ)
    kind, origin = workflow_environment(environ)
    binary, source_root = Path(binary).resolve(), Path(source_root).resolve()
    require(binary.is_file() and os.access(binary, os.X_OK), 'explicit compiled candidate binary required')
    evidence_root = Path(evidence_root).resolve()
    evidence_root.mkdir(parents=True, mode=0o700, exist_ok=True)
    evidence = evidence_root / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(mode=0o700)
    hidden = [environ[key] for key in LANES]
    hidden += [urllib.parse.urlsplit(environ[key]).password for key in LANES]
    bearer, platform = secrets.token_hex(32), secrets.token_hex(32)
    hidden += [bearer, platform]
    report = {'schema': 'hsm.macos_workspace_host_transport.runtime.v1', 'passed': False,
              'scope': 'governance_redaction_only' if redaction_only else 'authenticated_host_transport',
              'database_lane': kind, 'checks': {}, 'cleanup': 'pending',
              'runtimeIntegration': 'blocked', 'activationAvailable': False,
              'driver_sha256': digest(Path(__file__)), 'runtime_artifact_sha256': digest(binary), 'artifacts': {}}
    server = None

    def capture(name, value):
        path = evidence / (name + '.json')
        save_report(path, redact(value, hidden))
        report['artifacts'][name] = digest(path)
        return value

    try:
        sources = ('src/company_os/work_package_governance.rs',) if redaction_only else SOURCES
        report['source_artifacts'] = {name: digest(source_root / name) for name in sources}
        with tempfile.TemporaryDirectory(prefix='mac-host-transport-', dir='/private/tmp') as temporary:
            work = Path(temporary)
            env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL', *LANES) if key in environ}
            env.update({'HOME': str(work / 'home'), 'TMPDIR': str(work), 'HSMII_HOME': str(work / 'hsmii'),
                'HSM_COMPANY_OS_AUTH_HOME': str(work / 'auth'), 'APP_ENV': 'development',
                'HSM_HARNESS_CHECKPOINT_DIR': str(work / 'checkpoints'),
                'HSM_HARNESS_TOOL_CHECKPOINT_DIR': str(work / 'tool-checkpoints'),
                'HSM_COMPANY_API_BEARER_TOKEN': bearer, 'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN': platform,
                'HSM_COMPANY_OS_PLATFORM_PRINCIPAL': 'mac-host-transport-fixture',
                'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'HSM_COMPANY_OS_AUTO_MIGRATE': '0',
                'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS': environ.get('HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS', ''),
                'HSM_COMPANY_OS_COMPANION': '1', 'HSM_CONSOLE_URL': origin,
                'HSM_MACOS_PACKAGE0_PYTHON_PATH': str(native_interpreter()),
                'HSM_MACOS_PACKAGE0_PYTHON_SHA256': digest(native_interpreter()), 'RUST_LOG': 'warn'})
            for key in ('HOME', 'HSMII_HOME', 'HSM_COMPANY_OS_AUTH_HOME', 'HSM_HARNESS_CHECKPOINT_DIR', 'HSM_HARNESS_TOOL_CHECKPOINT_DIR'):
                Path(env[key]).mkdir(mode=0o700)
            api = Api(origin, bearer, platform)
            server = OwnedServer(binary, work, env, api)
            try:
                server.start(False)
                companies = []
                for index in range(1 if redaction_only else 2):
                    created = api.request('/api/company/companies', {'slug': 'mac-host-' + uuid.uuid4().hex,
                        'display_name': f'Private host transport {kind} {index}', 'lifecycle': 'fixture',
                        'hsmii_home': str(work / f'company-{index}')}, expected=201)
                    company = created.get('company', {}).get('id')
                    owner = created.get('bootstrap', {}).get('governance', {}).get('principal_token')
                    require(valid_uuid(company) and isinstance(owner, str) and owner.startswith('hsmp_'),
                            'private bootstrap did not return owner authority')
                    hidden.append(owner)
                    capture('bootstrap-' + str(index), created)
                    companies.append((company, owner))
                company, owner = companies[0]
                api.company, api.principal = company, owner
                redaction_probe(api, company, capture)
                report['checks']['host_token_redaction_at_public_governance_boundary'] = True
                if not redaction_only:
                    other_company, other_owner = companies[1]
                    exercise_host(api, origin, bearer, company, other_company, owner, other_owner,
                                  server, work, environ, capture, report, hidden)
            finally:
                server.stop()
            report['cleanup'] = 'passed'
            report['passed'] = len(report['checks']) == (1 if redaction_only else 9) and all(report['checks'].values())
    except (OSError, ValueError, RuntimeError, host_agent.AgentError, subprocess.SubprocessError) as error:
        report['error'] = redact(str(error), hidden)
    finally:
        if server is not None:
            report['server_cleanup'] = server.outcomes
            capture('server-log', {'log': server.log.decode(errors='replace')})
        save_report(evidence / 'host-transport.json', report)
    return report, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--source-root', type=Path, default=Path.cwd())
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--redaction-only', action='store_true')
    args = parser.parse_args()

    def interrupted(_signum, _frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupted)
    try:
        report, evidence = run(args.binary, args.evidence_dir, args.source_root, redaction_only=args.redaction_only)
    except (OSError, ValueError, KeyboardInterrupt) as error:
        print(json.dumps({'passed': False, 'reason': type(error).__name__}))
        return 1
    print(json.dumps({'passed': report['passed'], 'database_lane': report['database_lane'],
        'scope': report['scope'], 'evidence': str(evidence), 'error': report.get('error')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
