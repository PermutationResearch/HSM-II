#!/usr/bin/env python3
"""Pinned fixed operator integration recipe. Input credentials never reach a child."""
import hmac
import json
import os
import sys
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

# Imports resolve only from the trusted fixed controller's own source directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))

import host_agent as host
import runtime_bridge
from observer_wire import SOURCES, parse_record
from owned_observer_proof import connect_request

INPUT_SCHEMA = 'company_os.macos_runtime_integration_driver_input.v1'
RESULT_SCHEMA = 'company_os.macos_runtime_integration_driver_result.v1'
SCOPE_KEYS = ('company_id', 'task_id', 'run_id', 'dispatch_generation', 'call_id')
CHECKS = ('prepared_before_spawn', 'actual_policy_pins_matched', 'fixed_session_observed',
          'clean_child_environment', 'owned_workers_joined', 'default_execution_disabled')
MAX_INPUT = 16 * 1024
MAX_RESULT = 8 * 1024


def empty_result(scope=None):
    return {'schema': RESULT_SCHEMA, 'scope': scope, 'passed': False,
            'checks': dict.fromkeys(CHECKS, False), 'policy_revision_id': None, 'policy_sha256': None,
            'observer_id': None, 'coordinator_sha256': None, 'profile_sha256': None,
            'proxy_sha256': None, 'artifact_sha256': None, 'config_sha256': None,
            'failure_code': 'integration_failed', 'runtimeIntegration': 'blocked', 'activationAvailable': False}


def validate_input(value):
    host.closed(value, ('schema', 'scope', 'host_config_path', 'principal_token',
                        'transport_bearer', 'runtime_execution'), 'fixed_driver_input_invalid')
    host.require(value['schema'] == INPUT_SCHEMA and value['runtime_execution'] == 'disabled',
                 'fixed_driver_input_invalid')
    host.closed(value['scope'], SCOPE_KEYS, 'fixed_driver_scope_invalid')
    for identity in value['scope'].values():
        host.identity(identity)
    host.require(isinstance(value['host_config_path'], str) and len(value['host_config_path']) <= 4096
                 and Path(value['host_config_path']).is_absolute(), 'fixed_driver_binding_invalid')
    for key in ('principal_token', 'transport_bearer'):
        token = value[key]
        host.require(isinstance(token, str) and 24 <= len(token) <= 512
                     and all(33 <= ord(char) <= 126 for char in token), 'fixed_driver_credential_invalid')
    return value


class OperatorApi:
    def __init__(self, config, principal, bearer):
        self.origin = config['origin']
        self.base = '/api/company/companies/' + config['company_id'] + '/workspace-security'
        self.headers = {'Authorization': 'Bearer ' + bearer, 'x-hsm-principal-token': principal,
                        'x-hsm-principal-company-id': config['company_id'], 'Content-Type': 'application/json'}
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), host.NoRedirect())

    def request(self, suffix, body=None):
        data = None if body is None else json.dumps(body, separators=(',', ':')).encode()
        request = urllib.request.Request(self.origin + self.base + suffix, data=data, headers=self.headers)
        try:
            response = self.opener.open(request, timeout=5)
        except urllib.error.HTTPError as error:
            error.close()
            raise host.AgentError('fixed_operator_request_failed') from None
        except (OSError, urllib.error.URLError):
            raise host.AgentError('fixed_operator_request_failed') from None
        with response:
            host.require(response.status == (200 if body is None else 201), 'fixed_operator_response_invalid')
            raw = response.read(host.MAX_BYTES + 1)
        host.require(len(raw) <= host.MAX_BYTES, 'fixed_operator_response_invalid')
        try:
            value = json.loads(raw)
        except (UnicodeError, ValueError):
            raise host.AgentError('fixed_operator_response_invalid') from None
        host.require(isinstance(value, dict), 'fixed_operator_response_invalid')
        return value


def publish_prepared_policy(bridge, operator):
    policy = bridge.latest_sync['policy'] if bridge.latest_sync is not None else host.fetch_policy_snapshot(bridge.config_path)['policy']
    host.require(policy is not None and policy['allowed_https_hosts'] == ['example.com'], 'fixed_policy_required')
    policy = dict(policy, revision_id=str(uuid.uuid4()), pins=bridge.snapshot()['pins'])
    value = operator.request('/policies', {'policy': policy})
    host.closed(value, ('policyId', 'revisionId', 'policyDigest', 'runtimeIntegration', 'activationAvailable'))
    host.blocked(value)
    host.identity(value['policyId'])
    host.require(value['revisionId'] == policy['revision_id'] and value['policyDigest'] == host.policy_digest(policy),
                 'fixed_policy_publication_mismatch')
    return policy


def actual_observation_matched(bridge, value, stopped=False):
    host.require(value.get('schema') == 'company_os.macos_workspace_host_observer_status.v1'
                 and value.get('companyId') == bridge.scope['company_id'], 'fixed_observer_response_invalid')
    host.blocked(value)
    expected_status = 'stopped' if stopped else 'reported'
    sources = [row for row in value.get('sources', []) if row.get('observerId') == bridge.observer.observer_id
               and row.get('workspaceId') == bridge.scope['workspace_id'] and row.get('hostId') == bridge.scope['host_id']]
    if {row.get('observerSource') for row in sources if row.get('status') == expected_status
            and row.get('credentialActive') is True} != set(SOURCES):
        return False
    journal = Path(bridge.config['observer_journal_path'])
    actual = [parse_record(line, bridge.scope) for line in journal.read_bytes().splitlines(keepends=True)]
    delivered = {row.get('eventId'): row for row in value.get('events', [])}
    relevant = [event for event in actual if event['observation']['kind'] in ('owned_process_lifecycle', 'proxy_decision')]
    if not relevant or any(event['event_id'] not in delivered
            or delivered[event['event_id']].get('observation') != event['observation']
            or delivered[event['event_id']].get('observedAtMs') != event['observed_at_ms']
            or delivered[event['event_id']].get('workspaceId') != bridge.scope['workspace_id']
            or delivered[event['event_id']].get('hostId') != bridge.scope['host_id'] for event in relevant):
        return False
    observations = [event['observation'] for event in relevant]
    return ({row['role'] for row in observations if row['kind'] == 'owned_process_lifecycle'
             and row['phase'] == ('exited' if stopped else 'spawned')} == {'workspace_leader', 'proxy_leader'}
            and {row['outcome'] for row in observations if row['kind'] == 'proxy_decision'}
            >= {'connect_completed', 'policy_denied', 'authentication_denied'})


def run_driver(value):
    result = empty_result()
    bridge = active = None
    try:
        validate_input(value)
        result['scope'] = dict(value['scope'])
        host.require(os.getpgrp() == os.getpid(), 'dedicated_controller_group_required')
        config = host.load_config(value['host_config_path'])
        host.require(config['company_id'] == value['scope']['company_id'], 'fixed_company_scope_mismatch')
        host.require(hmac.compare_digest(host.secret(config['transport_bearer_file']), value['transport_bearer']),
                     'fixed_transport_credential_mismatch')
        root = Path(value['host_config_path']).parent / ('runtime-fixture-' + value['scope']['call_id'])
        root.mkdir(mode=0o700)
        bridge = runtime_bridge.make_fixed_bridge(value['host_config_path'], root, hosts=('example.com',),
                                                  controller_owned_group=True)
        operator = OperatorApi(config, value['principal_token'], value['transport_bearer'])
        prepared = bridge.prepare()
        result['checks']['prepared_before_spawn'] = bridge.session.proxy is None and bridge.session.workload is None
        result['checks']['default_execution_disabled'] = prepared['execution_enabled'] is False
        policy = publish_prepared_policy(bridge, operator)
        matching = bridge.reconcile()
        host.require(matching['phase'] == 'prepared_matching' and matching['policy_revision_id'] == policy['revision_id'],
                     'fixed_policy_not_matching')
        result['checks']['actual_policy_pins_matched'] = matching['pins'] == policy['pins']
        result.update(policy_revision_id=matching['policy_revision_id'], policy_sha256=matching['policy_sha256'],
                      observer_id=matching['observer_id'], coordinator_sha256=host.file_digest(Path(runtime_bridge.__file__)),
                      config_sha256=matching['config_sha256'], **matching['pins'])
        active = runtime_bridge.start_fixed_fixture(bridge)
        host.require([connect_request(bridge.session), connect_request(bridge.session, port=80),
                      connect_request(bridge.session, credential='invalid:fixed-fixture')] == [200, 403, 407],
                     'fixed_connect_controls_failed')
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            bridge.reconcile()
            if actual_observation_matched(bridge, operator.request('/host-observer-status')):
                break
            time.sleep(0.1)
        else:
            raise host.AgentError('fixed_live_observation_missing')
        result['checks']['clean_child_environment'] = runtime_bridge.child_environment_clean(bridge)
        active.close()
        active.wait()
        bridge.report_once()
        result['checks']['fixed_session_observed'] = actual_observation_matched(
            bridge, operator.request('/host-observer-status'), stopped=True)
        result['checks']['owned_workers_joined'] = (
            all(process.poll() is not None for process in (bridge.session.proxy, bridge.session.workload))
            and not bridge.session.watcher.is_alive() and not bridge.observer.worker.is_alive()
            and not active.worker.is_alive())
        result['checks']['default_execution_disabled'] &= bridge.snapshot()['execution_enabled'] is False
        result['passed'] = all(result['checks'].values())
        result['failure_code'] = None if result['passed'] else 'integration_failed'
    except Exception:
        result['passed'], result['failure_code'] = False, 'integration_failed'
    finally:
        if bridge is not None:
            try:
                bridge.close()
            except Exception:
                result['passed'], result['failure_code'] = False, 'integration_failed'
                result['checks']['owned_workers_joined'] = False
    return result


def main():
    result = empty_result()
    try:
        raw = sys.stdin.buffer.read(MAX_INPUT + 1)
        host.require(len(raw) <= MAX_INPUT, 'fixed_input_exceeds_bound')
        result = run_driver(json.loads(raw))
    except Exception:
        pass
    data = json.dumps(result, separators=(',', ':'), ensure_ascii=True).encode()
    if len(data) > MAX_RESULT:
        result = empty_result(result['scope'])
        data = json.dumps(result, separators=(',', ':')).encode()
    sys.stdout.buffer.write(data + b'\n')
    sys.stdout.buffer.flush()
    return 0 if result['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
