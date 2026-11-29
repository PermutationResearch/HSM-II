#!/usr/bin/env python3
"""Disabled Mac runtime wiring through real private fresh/upgrade API lanes."""
import argparse
import copy
import json
import os
import secrets
import signal
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

import host_agent
from boundary import native_interpreter
from control_plane_runtime import desired_policy
from host_transport_runtime import assert_blocked, host_request, require, write_private
from integration_runtime import Api, LANES, OwnedServer, refusal_receipts, workflow_environment
from native_proof import digest, save_report
from proxy_proof import SQUID
from server_baseline import NoRedirect, redact, valid_uuid

BACKEND = 'hsm_operator_macos_runtime_integration_v1'
SCHEMA = 'hsm.company_os.macos_runtime_integration_selftest.v1'
RESERVED = ('macos_runtime_integration_admitted', 'macos_runtime_integration_tool_start',
            'macos_runtime_integration_tool_complete', 'macos_runtime_integration_terminal')


def operator_request(api, path, body, expected=200, method=None):
    headers = {'Authorization': 'Bearer ' + api.bearer, 'x-hsm-principal-token': api.principal,
               'x-hsm-principal-company-id': api.company, 'Content-Type': 'application/json'}
    request = urllib.request.Request(api.origin + path, headers=headers, data=json.dumps(body).encode(), method=method)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        response = opener.open(request, timeout=120)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        data, status = response.read(4 * 1024 * 1024 + 1), response.status
    require(status == expected, f'runtime check HTTP {status}, expected {expected}')
    require(len(data) <= 4 * 1024 * 1024, 'runtime check response exceeds bound')
    value = json.loads(data)
    require(isinstance(value, dict), 'runtime check response must be object')
    return value


def create_task(api, company, title, requires_human=False):
    value = api.request(f'/api/company/companies/{company}/tasks', {
        'title': title, 'owner_persona': 'owner', 'actor': 'owner',
        'specification': 'Fixed local runtime integration diagnostic only; general execution remains disabled.',
    }, expected=201)
    task = value.get('task', {}).get('id')
    require(valid_uuid(task), 'private task identity missing')
    if requires_human:
        gated = api.request(f'/api/company/tasks/{task}/requires-human', {
            'requires_human': True, 'actor': 'owner', 'reason': 'Fixed diagnostic must preserve human approval',
        })
        require(gated.get('task', {}).get('id') == task and gated['task'].get('requires_human') is True,
                'private task human approval gate was not set')
    return task


def enroll(api, company, origin, bearer, home, hidden):
    home.mkdir(mode=0o700)
    state = home / 'state'
    state.mkdir(mode=0o700)
    scope = {'company_id': company, 'workspace_id': str(uuid.uuid4()), 'host_id': str(uuid.uuid4())}
    base = f'/api/company/companies/{company}/workspace-security'
    request = {'request_id': str(uuid.uuid4()), 'workspace_id': scope['workspace_id'],
               'host_id': scope['host_id'], 'expires_in_seconds': 3600}
    issued = api.request(base + '/hosts/credentials', request, expected=201)
    token = issued['token']
    hidden.append(token)
    write_private(home / 'credential', token)
    write_private(home / 'bearer', bearer)
    # Bootstrap material is never acknowledged. Preparation replaces these paths
    # in a private copied config before the first runtime acknowledgement.
    write_private(home / 'unprepared', 'not prepared for execution\n')
    config = {'schema': host_agent.CONFIG_SCHEMA, 'origin': origin, **scope,
        'credential_id': issued['credentialId'], 'credential_file': str(home / 'credential'),
        'transport_bearer_file': str(home / 'bearer'), 'state_dir': str(state),
        'artifact_path': str(home / 'unprepared'), 'profile_path': None, 'proxy_path': str(SQUID)}
    config_path = home / 'config.json'
    write_private(config_path, config)
    policy = desired_policy(company, host_agent.file_digest(config['artifact_path']))
    policy['scope'], policy['allowed_https_hosts'] = scope, ['example.com']
    api.request(base + '/policies', {'policy': policy}, expected=201)
    return config_path, config, policy, issued['credentialId']


def retirement_checks(api, company, origin, bearer, work, capture, report, hidden):
    from lifecycle import group_alive
    from runtime_bridge import child_environment_clean, make_fixed_bridge, start_fixed_fixture

    base = f'/api/company/companies/{company}/workspace-security'

    def prepared(name, matching=True):
        home = work / name
        config_path, _config, policy, credential = enroll(api, company, origin, bearer, home, hidden)
        material = home / 'prepared'
        material.mkdir(mode=0o700)
        bridge = make_fixed_bridge(config_path, material)
        snapshot = bridge.prepare()
        require(bridge.session.proxy is None and bridge.session.workload is None and bridge.observer.worker is None,
                'runtime preparation started a process')
        require(snapshot['execution_enabled'] is False and snapshot['runtimeIntegration'] == 'blocked',
                'runtime preparation enabled execution')
        policy = copy.deepcopy(policy)
        policy['revision_id'], policy['pins'] = str(uuid.uuid4()), snapshot['pins']
        if not matching:
            policy['pins']['profile_sha256'] = 'sha256:' + 'f' * 64
        api.request(base + '/policies', {'policy': policy}, expected=201)
        return bridge, policy, credential

    bridge, _policy, _credential = prepared('mismatched-material', False)
    try:
        state = capture('mismatched-prepared-runtime', bridge.reconcile())
        require(state['phase'] == 'prepared' and state['reason'] == 'actual_pins_mismatch',
                'wrong desired pins matched prepared runtime')
        try:
            start_fixed_fixture(bridge)
        except host_agent.AgentError:
            pass
        else:
            raise ValueError('mismatched runtime material started fixed fixture')
        require(bridge.session.proxy is None and bridge.session.workload is None,
                'mismatched material created a process')
    finally:
        bridge.close()
    report['checks']['preparation_without_spawn_and_pin_mismatch_refusal'] = True

    expected = {'revision': 'policy_revision_changed', 'authorization': 'host_authorization_refused',
                'proxy': 'proxy_lost', 'observer': 'observer_source_failed', 'sync': 'policy_sync_failed'}
    for case, reason in expected.items():
        bridge, policy, credential = prepared('retire-' + case)
        active = None
        held_bearer = None
        try:
            require(bridge.reconcile()['phase'] == 'prepared_matching', 'real prepared pins did not match')
            active = start_fixed_fixture(bridge)
            require(child_environment_clean(bridge), 'fixed child inherited controller state')
            start = time.monotonic()
            if case == 'revision':
                changed = copy.deepcopy(policy)
                changed['revision_id'] = str(uuid.uuid4())
                api.request(base + '/policies', {'policy': changed}, expected=201)
            elif case == 'authorization':
                api.request(base + '/hosts/credentials/revoke', {'credential_id': credential})
            elif case == 'proxy':
                os.kill(bridge.session.proxy.pid, signal.SIGTERM)
            elif case == 'observer':
                bridge.observer.raw_path.unlink()
            else:
                original = Path(bridge.config['transport_bearer_file'])
                held_bearer = original.with_name('bearer-held')
                original.rename(held_bearer)
            state = active.wait(timeout=10)
            elapsed = time.monotonic() - start
            require(state['phase'] == 'retired' and state['reason'] == reason and elapsed < 10,
                    'fixed runtime did not retire for ' + case)
            require(all(process.poll() is not None and not group_alive(process.pid)
                        for process in (bridge.session.proxy, bridge.session.workload)),
                    'retired runtime left owned process groups')
            require(Path(bridge.config['observer_journal_path']).is_file(), 'retirement deleted observer journal')
            try:
                start_fixed_fixture(bridge)
            except host_agent.AgentError:
                pass
            else:
                raise ValueError('retired generation restarted')
            details = {'snapshot': state, 'elapsed_seconds': elapsed,
                       'journal_sha256': digest(Path(bridge.config['observer_journal_path'])), 'restart_refused': True}
            if case == 'authorization':
                local = host_agent.private_json(Path(bridge.config['state_dir']) / 'state.json')
                pending = host_agent.private_json(Path(bridge.config['state_dir']) / 'observer-state.json')
                journal_bytes = Path(bridge.config['observer_journal_path']).stat().st_size
                require(local['authorization_refused'] is True and journal_bytes > pending['offset'],
                        'revoked runtime failed to retain unuploaded terminal observations')
                details['retained_pending_event_ids'] = ([] if pending['pending'] is None else
                    [row['event_id'] for row in pending['pending']['body']['events']])
                details['unconsumed_journal_bytes'] = journal_bytes - pending['offset']
            capture('retirement-' + case, details)
            report['checks']['retirement_' + case] = True
        finally:
            if active is not None:
                active.close()
            bridge.close()
            if held_bearer is not None and held_bearer.exists():
                held_bearer.rename(Path(bridge.config['transport_bearer_file']))


def exercise(api, origin, bearer, companies, server, work, source_root, capture, report, hidden):
    company, owner = companies[0]
    other_company, other_owner = companies[1]
    task = create_task(api, company, 'Disabled Mac runtime integration')
    base = f'/api/company/companies/{company}'
    path = base + '/tasks/' + task + '/macos-runtime-integration-selftest'
    seen, cursor = set(), 0

    def refusal(request_path, body, status, reason):
        nonlocal cursor
        value = operator_request(api, request_path, body, status)
        require(reason in (value.get('error'), value.get('reason_code')), 'runtime refusal code mismatch')
        rows = api.request(base + '/tasks/' + task + f'/events?after_seq={cursor}&limit=2000')
        matched = refusal_receipts(rows, task, reason, status, cursor)
        require(not seen.intersection(row['id'] for row in matched), 'runtime refusal reused prior receipt')
        seen.update(row['id'] for row in matched)
        cursor = max(row['seq'] for row in matched)
        capture('refusal-' + str(len(seen)), {'response': value, 'ledger': rows})

    refusal(path, {'request_id': str(uuid.uuid4())}, 403, 'macos_runtime_selftest_disabled')
    report['checks']['operator_check_disabled_by_default_receipted'] = True
    server.stop()
    server.env.update(HSM_COMPANY_WORKSPACE_RUNTIME='macos_pilot', HSM_MACOS_RUNTIME_INTEGRATION_SELFTEST='1')
    server.start(False)
    missing = operator_request(api, path, {'request_id': str(uuid.uuid4())}, expected=503)
    require(missing.get('reason_code') == 'macos_runtime_configuration_missing', 'missing startup configuration code mismatch')
    missing_rows = api.request(base + '/tasks/' + task + f'/events?after_seq={cursor}&limit=2000')
    capture('missing-startup-configuration-refusal', {'http_status': 503, 'response': missing, 'ledger': missing_rows})
    matched = refusal_receipts(missing_rows, task, 'macos_runtime_configuration_missing', 503, cursor)
    require(not any(row.get('event_type') in RESERVED for row in missing_rows.get('events', [])),
            'missing configuration reached fixed runtime admission')
    seen.update(row['id'] for row in matched)
    cursor = max(row['seq'] for row in matched)
    report['checks']['startup_configuration_refusal_is_receipted_before_admission'] = True
    server.stop()
    server.env.update(HSM_MACOS_WORKSPACE_SECURITY_CONTROL_PLANE='1', HSM_MACOS_WORKSPACE_HOST_TRANSPORT='1')
    server.start(False)
    config_path, config, _policy, _credential = enroll(api, company, origin, bearer, work / 'runtime-host', hidden)
    server.stop()
    server.env.update({
        'HSM_COMPANY_WORKSPACE_RUNTIME': 'macos_pilot',
        'HSM_MACOS_RUNTIME_INTEGRATION_SELFTEST': '1',
        'HSM_MACOS_RUNTIME_PYTHON_PATH': str(native_interpreter()),
        'HSM_MACOS_RUNTIME_PYTHON_SHA256': digest(native_interpreter()),
        'HSM_MACOS_RUNTIME_CONTROLLER_PATH': str(source_root / 'scripts/macos-workspace-pilot/runtime_fixture_controller.py'),
        'HSM_MACOS_RUNTIME_CONTROLLER_SHA256': digest(source_root / 'scripts/macos-workspace-pilot/runtime_fixture_controller.py'),
        'HSM_MACOS_RUNTIME_COORDINATOR_PATH': str(source_root / 'scripts/macos-workspace-pilot/runtime_bridge.py'),
        'HSM_MACOS_RUNTIME_COORDINATOR_SHA256': digest(source_root / 'scripts/macos-workspace-pilot/runtime_bridge.py'),
        'HSM_MACOS_RUNTIME_HOST_CONFIG_PATH': str(config_path),
    })
    server.start(False)
    composition_result = subprocess.run([str(server.binary), '--dump-composition'], env=server.env,
        cwd=work, capture_output=True, text=True, timeout=30, check=True)
    composition = json.loads(composition_result.stdout)
    shell = composition['composition']['runtime_api']['workspace_shell']
    require(shell['selected_runtime'] == 'macos_pilot' and shell['execution_enabled'] is False
            and shell['activation_available'] is False, 'runtime composition misreported selected Mac lane')
    capture('selected-disabled-runtime-composition', composition)
    report['checks']['selected_runtime_composition_is_honest'] = True
    # The server and controller select the recipe, not any request parameter.
    refusal(path, {'request_id': str(uuid.uuid4()), 'argv': ['/usr/bin/true']},
            400, 'macos_runtime_request_invalid')
    refusal(path, {'request_id': '00000000-0000-0000-0000-000000000000'},
            400, 'macos_runtime_request_invalid')
    report['checks']['closed_operator_request_receipted'] = True
    token = host_agent.secret(config['credential_file'])
    denied = capture('host-token-cannot-admit-runtime', host_request(origin, bearer, path, token,
        {'request_id': str(uuid.uuid4())}, expected=401))
    require(isinstance(denied.get('error'), str), 'host token gained operator runtime authority')
    # An unrecognized principal is not attributed to a fabricated operator.
    api.company, api.principal = other_company, other_owner
    foreign_task = create_task(api, other_company, 'Foreign runtime binding refusal')
    foreign_path = f'/api/company/companies/{other_company}/tasks/{foreign_task}/macos-runtime-integration-selftest'
    foreign = operator_request(api, foreign_path, {'request_id': str(uuid.uuid4())}, expected=403)
    require(foreign.get('reason_code') == 'macos_runtime_host_company_mismatch', 'foreign binding was admitted')
    foreign_rows = api.request(f'/api/company/companies/{other_company}/tasks/{foreign_task}/events?limit=2000')
    refusal_receipts(foreign_rows, foreign_task, 'macos_runtime_host_company_mismatch', 403, 0)
    capture('foreign-binding-refusal', {'response': foreign, 'ledger': foreign_rows})
    api.company, api.principal = company, owner
    report['checks']['operator_scope_and_host_token_separation'] = True
    human_task = create_task(api, company, 'Runtime human approval remains required', requires_human=True)
    human_path = base + '/tasks/' + human_task + '/macos-runtime-integration-selftest'
    human = operator_request(api, human_path, {'request_id': str(uuid.uuid4())}, expected=403)
    require(human.get('reason_code') == 'macos_runtime_integration_task_requires_approval', 'human gate bypassed')
    human_rows = api.request(base + '/tasks/' + human_task + '/events?limit=2000')
    refusal_receipts(human_rows, human_task, 'macos_runtime_integration_task_requires_approval', 403, 0)
    capture('human-approval-refusal', {'response': human, 'ledger': human_rows})
    report['checks']['normal_task_approval_preserved'] = True
    nonce = str(uuid.uuid4())
    result = capture('runtime-selftest', operator_request(api, path, {'request_id': nonce}))
    assert_blocked(result)
    require(result.get('schema') == SCHEMA and result.get('backend') == BACKEND and result.get('ok') is True
            and result.get('general_runtime_enabled') is False and result.get('status') == 'success',
            'fixed canonical runtime integration did not pass')
    identity = {key: result[key] for key in ('company_id', 'task_id', 'run_id', 'dispatch_generation', 'call_id')}
    require(identity['company_id'] == company and identity['task_id'] == task
            and all(valid_uuid(value) for value in identity.values()), 'runtime result identity mismatch')
    proof = result['macos_runtime_integration']
    driver = proof['driver']
    require(driver['scope'] == identity and driver['passed'] is True
            and len(driver['checks']) == 6 and all(value is True for value in driver['checks'].values()),
            'actual coordinator proof incomplete')
    require(proof['bash_refusal']['reason_code'] == 'macos_runtime_execution_disabled'
            and proof['bash_refusal']['completion_receipted'] is True
            and proof['bash_refusal']['forms_checked'] == ['argv', 'command']
            and valid_uuid(proof['bash_refusal']['command_call_id'])
            and proof['bash_refusal']['command_call_id'] != proof['bash_refusal']['call_id'],
            'canonical command/argv shell execution was not refused')
    require(result['runtime_artifact_sha256'] == report['runtime_artifact_sha256'], 'runtime binary pin mismatch')
    report['checks']['fixed_controller_through_canonical_tool_registry'] = True
    report['identity'] = identity
    events = capture('runtime-task-events', api.request(f'/api/company/tasks/{task}/events?limit=2000'))
    rows = events.get('events', [])
    require(set(RESERVED).issubset({row.get('event_type') for row in rows}), 'fixed runtime receipt chain incomplete')
    matched = refusal_receipts(events, task, 'macos_runtime_execution_disabled', 403, 0)
    require({row['payload']['detail']['call_id'] for row in matched} >= {
        proof['bash_refusal']['call_id'], proof['bash_refusal']['command_call_id']},
        'canonical command/argv Bash refusal ledger missing')
    actual_run = capture('runtime-run', api.request(base + '/agent-runs/' + identity['run_id']))
    capture('runtime-run-story', api.request(base + '/agent-runs/' + identity['run_id'] + '/story'))
    report['checks']['real_task_run_tool_refusal_and_terminal_receipts'] = True
    replay = capture('runtime-replay', operator_request(api, path, {'request_id': nonce}))
    require(replay['run_id'] == identity['run_id'] and replay['replayed'] is True
            and replay['macos_runtime_integration'] == proof, 'runtime retry changed fixed proof or spawned a new run')
    report['checks']['exact_idempotent_operator_retry'] = True
    forbidden = operator_request(api, base + '/agent-runs/' + identity['run_id'],
        {'status': 'success', 'expected_status': 'success',
         'meta': {'macos_runtime_integration': {'forged': True}}, 'finished_at': True},
        expected=409, method='PATCH')
    require('task_bound_run_lifecycle_writer_forbidden' in
            (forbidden.get('code'), forbidden.get('reason_code'), forbidden.get('error')),
            'caller changed canonical runtime result')
    protected = api.request(base + '/tasks/' + task + '/events?limit=2000')
    require(any(row.get('event_type') == 'dispatch_refused'
                and row.get('payload', {}).get('reason') == 'task_bound_run_lifecycle_writer_forbidden'
                and row.get('payload', {}).get('http_status') == 409 for row in protected.get('events', [])),
            'canonical result mutation refusal receipt missing')
    unchanged = api.request(base + '/agent-runs/' + identity['run_id'])
    require(unchanged.get('run', unchanged).get('meta', {}).get('macos_runtime_integration') == proof,
            'canonical proof changed after rejected caller mutation')
    capture('canonical-run-caller-write-refused', {'response': forbidden, 'ledger': protected})
    report['checks']['canonical_result_caller_write_refused_and_receipted'] = True
    forged_nonce = str(uuid.uuid4())
    forged_meta = {'execution_mode': 'pending', 'execution_backend': BACKEND,
        'operator': actual_run.get('run', actual_run).get('meta', {}).get('operator', 'owner'),
        'dispatch_generation': str(uuid.uuid4()), 'call_id': str(uuid.uuid4()),
        'macos_runtime_integration': copy.deepcopy(proof)}
    created = api.request(base + '/agent-runs', {'task_id': task, 'external_system': 'hsm',
        'external_run_id': f'macos-runtime-integration:{task}:{forged_nonce}', 'meta': forged_meta}, expected=201)
    forged_run = created.get('run', {}).get('id')
    require(valid_uuid(forged_run), 'observational forgery control did not create an observation')
    forged_meta['macos_runtime_integration']['driver']['scope'].update(
        run_id=forged_run, dispatch_generation=forged_meta['dispatch_generation'], call_id=forged_meta['call_id'])
    marked = operator_request(api, base + '/agent-runs/' + forged_run,
        {'status': 'success', 'expected_status': 'running', 'finished_at': True, 'meta': forged_meta}, method='PATCH')
    require(marked.get('run', marked).get('status') == 'success', 'observational success positive control failed')
    policy_before_forgery = host_agent.Transport(config).request('/policy')['policyDigest']
    refusal(path, {'request_id': forged_nonce}, 409, 'macos_runtime_integration_idempotency_conflict')
    require(host_agent.Transport(config).request('/policy')['policyDigest'] == policy_before_forgery,
            'forged observational replay started runtime controller')
    capture('observational-run-cannot-forge-integration', {'run': forged_run, 'response': marked})
    report['checks']['caller_observational_metadata_cannot_forge_operator_replay'] = True
    for event_type in RESERVED:
        refusal(f'/api/company/tasks/{task}/execution-events',
                {'event_type': event_type, 'actor': 'owner', 'payload': {}}, 403, 'host_only_execution_event')
    report['checks']['reserved_runtime_receipts_cannot_be_forged'] = True
    snapshot = capture('actual-runtime-policy-status', api.request(
        base + '/workspace-security/host-status'))
    observer = capture('actual-runtime-observer-status', api.request(
        base + '/workspace-security/host-observer-status'))
    assert_blocked(snapshot)
    assert_blocked(observer)
    require(any(row['credentialId'] == config['credential_id'] and row['policyDigest'] == driver['policy_sha256']
                and row['pins'] == {name: driver[name] for name in ('artifact_sha256', 'profile_sha256', 'proxy_sha256')}
                for row in snapshot['sync']['acks']), 'runtime acknowledgement not linked to actual desired policy')
    require(any(row['observerId'] == driver['observer_id'] for row in observer['sources']),
            'runtime owned observer generation missing from API')
    report['checks']['actual_runtime_material_and_observer_binding'] = True
    api.company, api.principal = other_company, other_owner
    foreign = api.request(f'/api/company/companies/{other_company}/workspace-security/host-observer-status')
    require(foreign['sources'] == [] and foreign['events'] == [], 'runtime observer reports crossed company')
    api.company, api.principal = company, owner
    report['checks']['runtime_reports_company_isolated'] = True
    retirement_checks(api, company, origin, bearer, work, capture, report, hidden)
    before_pin_probe = host_agent.Transport(config).request('/policy')['policyDigest']
    server.stop()
    server.env['HSM_MACOS_RUNTIME_COORDINATOR_SHA256'] = 'sha256:' + 'f' * 64
    server.start(False)
    bad_pin = capture('bad-coordinator-pin', operator_request(api, path, {'request_id': str(uuid.uuid4())}))
    assert_blocked(bad_pin)
    require(bad_pin['ok'] is False and bad_pin['general_runtime_enabled'] is False
            and bad_pin['status'] != 'success', 'mismatched controller dependency pin passed')
    require(host_agent.Transport(config).request('/policy')['policyDigest'] == before_pin_probe,
            'controller ran policy mutation despite wrong startup pin')
    bad_events = capture('bad-pin-terminal-receipts', api.request(f'/api/company/tasks/{task}/events?limit=2000'))
    require(any(row.get('event_type') == 'macos_runtime_integration_terminal'
                and row.get('payload', {}).get('run_id') == bad_pin['run_id']
                for row in bad_events.get('events', [])), 'failed pin probe lacks terminal receipt')
    report['checks']['wrong_startup_pin_fails_before_controller_policy_io'] = True
    server.stop()
    server.env['HSM_MACOS_RUNTIME_COORDINATOR_SHA256'] = digest(source_root / 'scripts/macos-workspace-pilot/runtime_bridge.py')
    server.env['HSM_COMPANY_WORKSPACE_RUNTIME'] = 'macos_pilot_typo'
    server.start(False)
    refusal(path, {'request_id': str(uuid.uuid4())}, 403, 'macos_runtime_selection_required')
    report['checks']['unknown_runtime_selection_refused'] = True
    server.stop()
    server.env.update(HSM_COMPANY_WORKSPACE_RUNTIME='macos_pilot', HSM_UNSAFE_HOST_BASH='1',
                      HSM_DOCKER_BASH='0', HSM_THREAD_WORKSPACE='0')
    server.start(False)
    override = capture('unsafe-flags-cannot-enable-runtime', operator_request(api, path, {'request_id': str(uuid.uuid4())}))
    require(override['ok'] is True and override['general_runtime_enabled'] is False
            and override['macos_runtime_integration']['bash_refusal']['forms_checked'] == ['argv', 'command']
            and override['macos_runtime_integration']['bash_refusal']['completion_receipted'] is True,
            'unsafe flags escaped selected disabled runtime')
    assert_blocked(override)
    report['checks']['unsafe_host_flags_cannot_bypass_mac_selection'] = True
    report['refusal_receipt_ids'] = sorted(seen)


def run(binary, evidence_root, source_root, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, origin = workflow_environment(environ)
    binary, source_root = Path(binary).resolve(), Path(source_root).resolve()
    evidence = Path(evidence_root).resolve() / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(parents=True, mode=0o700)
    bearer, platform = secrets.token_hex(32), secrets.token_hex(32)
    hidden = [environ[key] for key in LANES] + [bearer, platform]
    report = {'schema': 'hsm.macos_runtime_integration.runtime.v1', 'passed': False,
        'database_lane': kind, 'checks': {}, 'cleanup': 'pending', 'runtimeIntegration': 'blocked',
        'activationAvailable': False, 'runtime_artifact_sha256': digest(binary),
        'driver_sha256': digest(Path(__file__)), 'artifacts': {}}
    server = None

    def capture(name, value):
        path = evidence / (name + '.json')
        save_report(path, redact(value, hidden))
        report['artifacts'][name] = digest(path)
        return value

    try:
        paths = [Path(__file__).resolve().relative_to(source_root)]
        for folder, pattern in (('src/company_os/macos_runtime', '*.rs'), ('scripts/macos-workspace-pilot', '*.py')):
            paths.extend(path.relative_to(source_root) for path in (source_root / folder).glob(pattern))
        paths.extend(Path(name) for name in ('src/company_os/workspace_baseline/store.rs',
            'src/tools/registry.rs', 'src/tools/shell_tools.rs', 'src/harness/owned_process.rs',
            'src/company_os/event_schema_registry.rs',
            'crates/hsm-api-contract/src/worker_events.rs', 'src/company_os/runtime_composition.rs'))
        report['source_artifacts'] = {str(path): digest(source_root / path) for path in paths}
        with tempfile.TemporaryDirectory(prefix='mac-runtime-integration-', dir='/private/tmp') as temporary:
            work = Path(temporary)
            env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL', *LANES) if key in environ}
            env.update({'HOME': str(work / 'home'), 'TMPDIR': str(work), 'HSMII_HOME': str(work / 'hsmii'),
                'HSM_COMPANY_OS_AUTH_HOME': str(work / 'auth'), 'APP_ENV': 'development',
                'HSM_HARNESS_CHECKPOINT_DIR': str(work / 'checkpoints'),
                'HSM_HARNESS_TOOL_CHECKPOINT_DIR': str(work / 'tool-checkpoints'),
                'HSM_COMPANY_API_BEARER_TOKEN': bearer, 'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN': platform,
                'HSM_COMPANY_OS_PLATFORM_PRINCIPAL': 'mac-runtime-integration-fixture',
                'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'HSM_COMPANY_OS_AUTO_MIGRATE': '0',
                'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS': environ.get('HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS', ''),
                'HSM_COMPANY_OS_COMPANION': '1', 'HSM_CONSOLE_URL': origin, 'RUST_LOG': 'warn'})
            for key in ('HOME', 'HSMII_HOME', 'HSM_COMPANY_OS_AUTH_HOME',
                        'HSM_HARNESS_CHECKPOINT_DIR', 'HSM_HARNESS_TOOL_CHECKPOINT_DIR'):
                Path(env[key]).mkdir(mode=0o700)
            api = Api(origin, bearer, platform)
            server = OwnedServer(binary, work, env, api)
            try:
                server.start(False)
                companies = []
                for index in range(2):
                    created = api.request('/api/company/companies', {'slug': 'mac-runtime-' + uuid.uuid4().hex,
                        'display_name': f'Private runtime {kind} {index}', 'lifecycle': 'fixture',
                        'hsmii_home': str(work / f'company-{index}')}, expected=201)
                    company = created.get('company', {}).get('id')
                    owner = created.get('bootstrap', {}).get('governance', {}).get('principal_token')
                    require(valid_uuid(company) and isinstance(owner, str) and owner.startswith('hsmp_'),
                            'private company bootstrap failed')
                    hidden.append(owner)
                    capture('bootstrap-' + str(index), created)
                    companies.append((company, owner))
                api.company, api.principal = companies[0]
                exercise(api, origin, bearer, companies, server, work, source_root, capture, report, hidden)
            finally:
                server.stop()
            report['cleanup'] = 'passed'
            for line in server.log.decode(errors='replace').splitlines():
                require(not ('unregistered schema' in line and any(schema in line for schema in (
                    SCHEMA, 'hsm.company_os.workspace_baseline_selftest.v1'))),
                    'fixed Mac diagnostic receipt schema is unregistered')
            report['checks']['fixed_runtime_event_schema_registered'] = True
            report['passed'] = len(report['checks']) == 24 and all(value is True for value in report['checks'].values())
    except (OSError, ValueError, RuntimeError, host_agent.AgentError, subprocess.SubprocessError) as error:
        report['error'] = redact(str(error), hidden)
    finally:
        if server is not None:
            report['server_cleanup'] = server.outcomes
            capture('server-log', {'log': server.log.decode(errors='replace')})
        save_report(evidence / 'runtime-integration.json', report)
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
