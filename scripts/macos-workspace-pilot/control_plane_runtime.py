#!/usr/bin/env python3
"""Verify the inert Mac control plane on verifier-owned private database lanes."""
import argparse
import copy
import hashlib
import json
import os
import re
import secrets
import signal
import subprocess
import tempfile
import urllib.parse
import uuid
from datetime import datetime
from pathlib import Path

from boundary import native_interpreter
from integration_runtime import Api, LANES, OwnedServer, RESERVED, workflow_environment
from native_proof import digest, save_report
from server_baseline import collect, redact, valid_uuid

TABLE = 'company_macos_workspace_policy_revisions'
ROLES = {
    'HSM_COMPANY_OS_DATABASE_URL': 'hsm_company_runtime',
    'HSM_COMPANY_OS_MIGRATION_DATABASE_URL': 'hsm_company_migration_owner',
    'HSM_COMPANY_OS_EXECUTOR_DATABASE_URL': 'hsm_company_executor',
    'HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL': 'hsm_company_reconciler',
    'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL': 'hsm_company_readonly',
}
SOURCES = (
    'src/company_os/workspace_security_control/mod.rs',
    'src/company_os/workspace_security_control/http.rs',
    'src/company_os/workspace_security_control/projection.rs',
    'crates/company-os-core/src/workspace_security/macos_control.rs',
    'migrations/20261128120000__macos_workspace_desired_policies.sql',
)
SNAPSHOT_KEYS = {'schema', 'companyId', 'platform', 'runtimeIntegration', 'activationAvailable',
                 'gate', 'desiredPolicies', 'sync', 'telemetry', 'completeness'}
POLICY_KEYS = {'policyId', 'workspaceId', 'hostId', 'revisionId', 'policyDigest', 'profileDigest',
              'proxyDigest', 'allowedHttpsHosts', 'httpsPort', 'createdAt'}
EVENT_KEYS = {'eventId', 'source', 'kind', 'decision', 'reasonCode', 'observedAt', 'taskId',
             'runId', 'callId', 'dispatchGeneration'}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def desired_policy(company, artifact):
    """The exact closed MacosDesiredPolicyV1 wire, with explicit unknown pins."""
    return {'schema': 'company_os.macos_workspace_desired_policy.v1',
            'scope': {'company_id': company, 'workspace_id': str(uuid.uuid4()), 'host_id': str(uuid.uuid4())},
            'revision_id': str(uuid.uuid4()), 'allowed_https_hosts': ['registry.npmjs.org', 'pypi.org'],
            'https_port': 443, 'pins': {'artifact_sha256': artifact, 'profile_sha256': None, 'proxy_sha256': None}}


def policy_digest(policy):
    wire = copy.deepcopy(policy)
    wire['allowed_https_hosts'].sort()
    return 'sha256:' + hashlib.sha256(json.dumps(wire, separators=(',', ':'), ensure_ascii=True).encode()).hexdigest()


def policy_result(value, policy):
    require(isinstance(value, dict) and set(value) == {
        'policyId', 'revisionId', 'policyDigest', 'runtimeIntegration', 'activationAvailable'},
        'policy mutation response shape mismatch')
    require(valid_uuid(value['policyId']) and value['revisionId'] == policy['revision_id'] and
            value['policyDigest'] == policy_digest(policy) and value['runtimeIntegration'] == 'blocked' and
            value['activationAvailable'] is False, 'desired policy identity/digest or runtime boundary mismatch')
    return value


def governance_receipts(capture, reason, status, seen, actor='owner'):
    """Require fresh system receipts; caller-posted claims cannot satisfy denial."""
    rows = capture.get('events', []) if isinstance(capture, dict) else []
    matched = []
    for row in rows if isinstance(rows, list) else []:
        if (not isinstance(row, dict) or row.get('origin') != 'system' or row.get('actor') != actor or
                row.get('action') != 'company_mutation_refused'):
            continue
        payload = row.get('payload')
        if not isinstance(payload, dict):
            continue
        detail = payload.get('detail')
        if (valid_uuid(row.get('id')) and row['id'] not in seen and payload.get('http_status') == status and
                isinstance(detail, dict) and reason in (payload.get('reason'), detail.get('reason_code'))):
            matched.append(row)
    require(bool(matched), 'new system governance refusal receipt missing: ' + reason)
    return matched


def instant(value):
    require(isinstance(value, str), 'event time missing')
    try:
        parsed = datetime.fromisoformat(value.replace('Z', '+00:00'))
    except ValueError:
        raise ValueError('event time invalid') from None
    require(parsed.tzinfo is not None, 'event time must include timezone')
    return parsed


def validate_snapshot(snapshot, company, policies, canonical_events=()):
    """Compare dashboard output with actual desired rows and canonical receipts."""
    require(isinstance(snapshot, dict) and set(snapshot) == SNAPSHOT_KEYS, 'snapshot shape mismatch')
    require(snapshot['schema'] == 'company_os.macos_workspace_security_snapshot.v1' and
            snapshot['companyId'] == company and snapshot['platform'] == 'macos', 'snapshot company/schema mismatch')
    require(snapshot['runtimeIntegration'] == 'blocked' and snapshot['activationAvailable'] is False,
            'snapshot enabled runtime')
    require(snapshot['sync'] == {'status': 'not_connected', 'acks': []}, 'snapshot invented host sync')
    gate = snapshot['gate']
    require(isinstance(gate, dict) and set(gate) == {'state', 'evidenceRef'} and
            gate['state'] in ('pending', 'passed') and
            (gate['evidenceRef'] is None or isinstance(gate['evidenceRef'], str)), 'snapshot gate shape mismatch')
    desired = snapshot['desiredPolicies']
    require(isinstance(desired, list) and len(desired) == len(policies), 'desired policy count mismatch')
    expected = {row['policyId']: (policy, row) for policy, row in policies}
    for row in desired:
        require(isinstance(row, dict) and set(row) == POLICY_KEYS and row.get('policyId') in expected,
                'desired policy projection missing or crossed tenant')
        policy, result = expected.pop(row['policyId'])
        require(row['workspaceId'] == policy['scope']['workspace_id'] and row['hostId'] == policy['scope']['host_id'] and
                row['revisionId'] == policy['revision_id'] and row['policyDigest'] == result['policyDigest'] and
                row['profileDigest'] == policy['pins']['profile_sha256'] and row['proxyDigest'] == policy['pins']['proxy_sha256'] and
                sorted(row['allowedHttpsHosts']) == sorted(policy['allowed_https_hosts']) and row['httpsPort'] == 443,
                'desired policy projection changed stored pins')
        instant(row['createdAt'])
    require(not expected, 'desired policy missing')
    telemetry = snapshot['telemetry']
    require(isinstance(telemetry, dict) and set(telemetry) == {'status', 'events'}, 'telemetry shape mismatch')
    events = telemetry['events']
    require(isinstance(events, list) and len(events) <= 100, 'telemetry bound mismatch')
    require(telemetry['status'] == ('server_receipts_only' if events else 'not_connected'), 'telemetry source status mismatch')
    expected_events = {row['id']: row for row in canonical_events}
    require(len(events) == len(expected_events), 'canonical dashboard receipt count mismatch')
    for row in events:
        require(isinstance(row, dict) and set(row) == EVENT_KEYS and row.get('eventId') in expected_events,
                'dashboard event is not an actual closed canonical receipt')
        raw = expected_events.pop(row['eventId'])
        payload = raw['payload']
        require(row['source'] == 'server_diagnostic' and row['kind'] == raw['event_type'] and
                row['taskId'] == raw['task_id'] and row['runId'] == payload.get('run_id') and
                row['callId'] == payload.get('call_id') and row['dispatchGeneration'] == payload.get('dispatch_generation') and
                row['decision'] == 'observed' and row['reasonCode'] is None and
                instant(row['observedAt']) == instant(raw['created_at']), 'dashboard receipt scope/source mismatch')
    require(not expected_events, 'canonical dashboard receipt missing')
    require(snapshot['completeness'] == {'limit': 100, 'returned': len(events), 'truncated': False},
            'private fixture snapshot completeness mismatch')


def caller_event_excluded(snapshot, event_id):
    require(valid_uuid(event_id), 'caller event identity missing')
    events = snapshot.get('telemetry', {}).get('events') if isinstance(snapshot, dict) else None
    require(isinstance(events, list) and all(row.get('eventId') != event_id for row in events),
            'caller-posted event was exposed as server diagnostic')


def sql_denied(result, expected_state):
    require('control_plane_probe_ready' in result['stdout'].splitlines(), 'SQL probe did not reach protected operation')
    require(result['exit_code'] != 0 and re.search(r'\b' + expected_state + r':', result['stderr']) is not None,
            'SQL operation did not fail with expected SQLSTATE ' + expected_state)


def sql_probe(environ, lane, company, statement):
    require(lane in ROLES and valid_uuid(company), 'SQL probe scope invalid')
    target = urllib.parse.urlsplit(environ[lane])
    env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in environ}
    env.update({'PGHOST': target.hostname, 'PGPORT': str(target.port), 'PGUSER': target.username,
                'PGPASSWORD': target.password, 'PGDATABASE': target.path[1:], 'PGCONNECT_TIMEOUT': '5'})
    source = (f'SET ROLE {ROLES[lane]};\nBEGIN;\n'
              f"SELECT public.company_set_tenant_context('{company}'::uuid);\n"
              f"SELECT 'control_plane_probe_ready';\n{statement}\nROLLBACK;\n")
    result = subprocess.run(['psql', '-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-v', 'VERBOSITY=verbose'],
                            input=source, env=env, capture_output=True, text=True, timeout=20)
    return {'exit_code': result.returncode, 'stdout': result.stdout, 'stderr': result.stderr}


def sql_json(result):
    require(result['exit_code'] == 0, 'private SQL read failed')
    require('control_plane_probe_ready' in result['stdout'].splitlines(), 'SQL context was not established')
    rows = [line for line in result['stdout'].splitlines() if line.strip()]
    require(bool(rows), 'private SQL read returned no observation')
    return json.loads(rows[-1])


def run(binary, evidence_root, source_root, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, origin = workflow_environment(environ)
    binary, source_root = Path(binary).resolve(), Path(source_root).resolve()
    require(binary.is_file() and os.access(binary, os.X_OK), 'an explicit compiled candidate binary is required')
    evidence_root = Path(evidence_root).resolve()
    evidence_root.mkdir(parents=True, mode=0o700, exist_ok=True)
    evidence = evidence_root / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(mode=0o700)
    hidden = [environ[key] for key in LANES]
    hidden.extend(urllib.parse.urlsplit(environ[key]).password for key in LANES)
    bearer, platform = secrets.token_hex(32), secrets.token_hex(32)
    hidden.extend((bearer, platform))
    report = {'schema': 'hsm.macos_workspace_security.control_plane_runtime.v1', 'passed': False,
              'database_lane': kind, 'runtimeIntegration': 'blocked', 'activationAvailable': False,
              'cleanup': 'pending', 'checks': {}, 'driver_sha256': digest(Path(__file__)),
              'runtime_artifact_sha256': digest(binary), 'artifacts': {}}
    server = None

    def capture(name, value):
        path = evidence / (name + '.json')
        save_report(path, redact(value, hidden))
        report['artifacts'][name] = digest(path)
        return value

    try:
        report['source_artifacts'] = {name: digest(source_root / name) for name in SOURCES}
        with tempfile.TemporaryDirectory(prefix='mac-control-plane-', dir='/private/tmp') as temporary:
            work = Path(temporary)
            env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL', *LANES) if key in environ}
            env.update({'HOME': str(work / 'home'), 'TMPDIR': str(work), 'HSMII_HOME': str(work / 'hsmii'),
                        'HSM_COMPANY_OS_AUTH_HOME': str(work / 'auth'), 'APP_ENV': 'development',
                        'HSM_HARNESS_CHECKPOINT_DIR': str(work / 'checkpoints'),
                        'HSM_HARNESS_TOOL_CHECKPOINT_DIR': str(work / 'tool-checkpoints'),
                        'HSM_COMPANY_API_BEARER_TOKEN': bearer,
                        'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN': platform,
                        'HSM_COMPANY_OS_PLATFORM_PRINCIPAL': 'mac-control-plane-fixture',
                        'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'HSM_COMPANY_OS_AUTO_MIGRATE': '0',
                        'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS':
                            environ.get('HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS', ''),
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
                    created = api.request('/api/company/companies', {'slug': 'mac-control-' + uuid.uuid4().hex,
                        'display_name': f'Private Mac control plane {kind} {index}', 'lifecycle': 'fixture',
                        'hsmii_home': str(work / f'company-{index}')}, expected=201)
                    company = created.get('company', {}).get('id')
                    owner = created.get('bootstrap', {}).get('governance', {}).get('principal_token')
                    require(valid_uuid(company) and isinstance(owner, str) and owner.startswith('hsmp_'),
                            'private company bootstrap missing genuine owner authority')
                    hidden.append(owner)
                    capture('bootstrap-' + str(index), created)
                    companies.append((company, owner))
                company, owner = companies[0]
                other_company, other_owner = companies[1]
                api.company, api.principal = company, owner
                base = f'/api/company/companies/{company}/workspace-security'
                policy = desired_policy(company, report['runtime_artifact_sha256'])
                seen_receipts = set()
                refusal_index = 0

                def deny(path, body, status, reason):
                    nonlocal refusal_index
                    response = capture(f'refusal-{refusal_index}', api.request(path, body, expected=status))
                    require(reason in (response.get('reason_code'), response.get('error')), 'API refusal reason mismatch')
                    ledger = capture(f'governance-refusal-{refusal_index}', api.request(
                        f'/api/company/companies/{company}/governance/events?action=company_mutation_refused&limit=200'))
                    seen_receipts.update(row['id'] for row in governance_receipts(ledger, reason, status, seen_receipts))
                    refusal_index += 1

                deny(base + '/policies', {'policy': policy}, 403, 'macos_security_control_plane_disabled')
                report['checks']['control_plane_disabled_by_default_receipted'] = True
                server.stop()
                server.env['HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE'] = '1'
                server.start(True)
                empty = capture('initial-snapshot', api.request(base))
                validate_snapshot(empty, company, [])
                report['checks']['initial_snapshot_honest_and_blocked'] = True
                created = capture('created-policy', policy_result(api.request(base + '/policies', {'policy': policy}, expected=201), policy))
                replay_policy = copy.deepcopy(policy)
                replay_policy['allowed_https_hosts'].reverse()
                replay = capture('replayed-policy', policy_result(api.request(base + '/policies', {'policy': replay_policy}), policy))
                require(replay == created, 'immutable policy replay changed identity or digest')
                changed = copy.deepcopy(policy)
                changed['allowed_https_hosts'] = ['example.com']
                deny(base + '/policies', {'policy': changed}, 409, 'macos_policy_revision_conflict')
                invalid = copy.deepcopy(policy)
                invalid['allowed_https_hosts'] = ['*.example.com']
                deny(base + '/policies', {'policy': invalid}, 400, 'macos_policy_request_invalid')
                deny(base + '/policies', {'policy': policy, 'activationAvailable': True}, 400, 'macos_policy_request_invalid')
                deny(base + '/policies', {'policy': policy, 'actor': 'forged-owner'}, 400, 'macos_policy_request_invalid')
                report['checks']['immutable_replay_and_invalid_requests_receipted'] = True
                api.company, api.principal = other_company, other_owner
                other_base = f'/api/company/companies/{other_company}/workspace-security'
                other_policy = desired_policy(other_company, report['runtime_artifact_sha256'])
                other_created = capture('other-created-policy', policy_result(api.request(other_base + '/policies',
                    {'policy': other_policy}, expected=201), other_policy))
                before_other = capture('other-governance-before-crossed-request', api.request(
                    f'/api/company/companies/{other_company}/governance/events?action=company_mutation_refused&limit=200'))
                api.company, api.principal = company, owner
                deny(other_base + '/policies', {'policy': other_policy}, 403, 'company_mutation_company_mismatch')
                api.company, api.principal = other_company, other_owner
                after_other = capture('other-governance-after-crossed-request', api.request(
                    f'/api/company/companies/{other_company}/governance/events?action=company_mutation_refused&limit=200'))
                require(after_other == before_other, 'cross-company refusal was attributed to target tenant')
                validate_snapshot(capture('other-scoped-snapshot', api.request(other_base)), other_company, [(other_policy, other_created)])
                api.company, api.principal = company, owner
                validate_snapshot(capture('desired-snapshot', api.request(base)), company, [(policy, created)])
                report['checks']['cross_company_authority_and_scoped_reads'] = True

                for lane in ('HSM_COMPANY_OS_DATABASE_URL', 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL'):
                    observed = capture('sql-isolation-' + ROLES[lane], sql_probe(environ, lane, company,
                        f"SELECT json_agg(json_build_object('id',id,'company_id',company_id,'policy_digest',policy_digest)) FROM public.{TABLE};"))
                    require(sql_json(observed) == [{'id': created['policyId'], 'company_id': company,
                                                  'policy_digest': created['policyDigest']}], 'tenant SQL read leaked or lost policies')
                for lane, role in ROLES.items():
                    for verb in ('UPDATE', 'DELETE'):
                        statement = (f'UPDATE public.{TABLE} SET policy_digest=policy_digest' if verb == 'UPDATE' else f'DELETE FROM public.{TABLE}')
                        statement += f" WHERE id='{created['policyId']}'::uuid;"
                        result = capture('sql-denied-' + role + '-' + verb.lower(), sql_probe(environ, lane, company, statement))
                        sql_denied(result, '23514' if lane == 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL' else '42501')
                validate_snapshot(capture('snapshot-after-sql-denials', api.request(base)), company, [(policy, created)])
                report['checks']['sql_isolation_and_immutable_roles'] = True

                task = api.request(f'/api/company/companies/{company}/tasks', {'title': 'Fixed diagnostic for security projection',
                    'owner_persona': 'owner', 'actor': 'owner', 'requires_human': False,
                    'specification': 'Fixed pinned diagnostic only; desired policies do not activate runtime.'}, expected=201).get('task', {}).get('id')
                require(valid_uuid(task), 'private task identity missing')
                caller_payload = {'reason': 'workspace_baseline_selftest_disabled',
                                  'run_id': str(uuid.uuid4()), 'call_id': str(uuid.uuid4()),
                                  'dispatch_generation': str(uuid.uuid4())}
                caller_response = capture('caller-posted-dispatch-refused', api.request(
                    f'/api/company/tasks/{task}/execution-events',
                    {'event_type': 'dispatch_refused', 'actor': 'owner', 'payload': caller_payload}))
                caller_event = caller_response.get('event', {})
                require(valid_uuid(caller_event.get('id')) and caller_event.get('event_type') == 'dispatch_refused' and
                        caller_event.get('actor') == 'owner' and caller_event.get('payload') == caller_payload,
                        'generic caller event did not persist through its existing public contract')
                caller_event_id = caller_event['id']
                after_caller = capture('snapshot-after-caller-event', api.request(base))
                caller_event_excluded(after_caller, caller_event_id)
                validate_snapshot(after_caller, company, [(policy, created)])
                report['excluded_caller_event_id'] = caller_event_id
                report['checks']['caller_event_not_server_diagnostic'] = True
                baseline = collect(origin, company, bearer, owner, binary, evidence / 'baseline', source_root, task_id=task)
                require(baseline['status'] == 'baseline_proven', 'canonical fixed diagnostic did not pass')
                raw = json.loads((evidence / 'baseline/task_events.json').read_text())
                canonical = [dict(row, task_id=task) for row in raw['events'] if row['event_type'] in RESERVED and
                             row.get('payload', {}).get('run_id') == baseline['identity']['run_id']]
                require(len(canonical) == 4, 'canonical reserved receipt set incomplete')
                dashboard = capture('diagnostic-dashboard-snapshot', api.request(base))
                caller_event_excluded(dashboard, caller_event_id)
                validate_snapshot(dashboard, company, [(policy, created)], canonical)
                report['baseline_report'] = str(evidence / 'baseline/baseline.json')
                report['identity'] = baseline['identity']
                report['governance_refusal_receipt_ids'] = sorted(seen_receipts)
                report['checks']['dashboard_events_match_actual_canonical_receipts'] = True
            finally:
                server.stop()
            report['cleanup'] = 'passed'
            report['passed'] = len(report['checks']) == 7 and all(report['checks'].values())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        report['passed'] = False
        report['error'] = redact(str(error), hidden)
    except KeyboardInterrupt:
        report['passed'] = False
        report['error'] = 'private control-plane verification interrupted'
        raise
    finally:
        if server is not None:
            report['server_cleanup'] = server.outcomes
            capture('server-log', {'log': server.log.decode(errors='replace')})
        save_report(evidence / 'control-plane.json', report)
    return report, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, default=Path('target/debug/hsm_console'))
    parser.add_argument('--source-root', type=Path, default=Path.cwd())
    parser.add_argument('--evidence-dir', type=Path, default=os.environ.get('HSM_MACOS_CONTROL_PLANE_EVIDENCE_DIR'))
    args = parser.parse_args()
    if args.evidence_dir is None:
        parser.error('--evidence-dir or HSM_MACOS_CONTROL_PLANE_EVIDENCE_DIR is required')

    def interrupt(_signum, _frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupt)
    try:
        report, evidence = run(args.binary, args.evidence_dir, args.source_root)
    except (OSError, ValueError, KeyboardInterrupt) as error:
        print(json.dumps({'passed': False, 'error': type(error).__name__ + ': ' + str(error)}))
        return 1
    print(json.dumps({'passed': report['passed'], 'database_lane': report['database_lane'],
                      'evidence': str(evidence), 'error': report.get('error')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
