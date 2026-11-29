"""Closed, metadata-only owned-observer wire. No execution or runtime authority."""
import json
import re
import time
import uuid

RECORD_SCHEMA = 'company_os.macos_workspace_host_observer_record.v1'
EVENTS_SCHEMA = 'company_os.macos_workspace_host_observer_events.v1'
SOURCES = ('owned_process_lifecycle', 'explicit_proxy_decisions')
REASONS = {'source_missing', 'source_stale', 'source_scope_mismatch', 'source_replaced',
           'source_truncated', 'source_malformed', 'source_limit_exceeded', 'observer_failed'}
MAX_JOURNAL = 8 * 1024 * 1024
MAX_RECORD = 4096
PORTABLE = (1 << 53) - 1
DIGEST = re.compile(r'sha256:[0-9a-f]{64}\Z')


class ObserverError(ValueError):
    """Fixed reasons only: never echo source records or local paths."""


def require(value, reason='source_malformed'):
    if not value:
        raise ObserverError(reason)


def closed(value, fields):
    require(isinstance(value, dict) and set(value) == set(fields))
    return value


def identity(value):
    try:
        parsed = uuid.UUID(value) if isinstance(value, str) else None
        require(parsed is not None and parsed.int and str(parsed) == value)
    except ValueError:
        raise ObserverError('source_malformed') from None


def integer(value, low=0, high=PORTABLE):
    require(type(value) is int and low <= value <= high)


def exact_host(value):
    return (isinstance(value, str) and len(value) <= 253 and '.' in value
            and re.fullmatch(r'[0-9.]+', value) is None
            and all(1 <= len(label) <= 63
                    and re.fullmatch(r'[a-z0-9](?:[a-z0-9-]*[a-z0-9])?', label)
                    for label in value.split('.')))


def validate_scope(value):
    closed(value, ('company_id', 'workspace_id', 'host_id'))
    for item in value.values():
        identity(item)


def validate_event(event, now_ms=None):
    closed(event, ('event_id', 'observed_at_ms', 'observation'))
    identity(event['event_id'])
    integer(event['observed_at_ms'], 1)
    now_ms = time.time_ns() // 1_000_000 if now_ms is None else now_ms
    require(event['observed_at_ms'] <= now_ms + 15000)
    observation = event['observation']
    require(isinstance(observation, dict))
    kind = observation.get('kind')
    if kind == 'owned_process_lifecycle':
        closed(observation, ('kind', 'observer_id', 'process_instance_id', 'role', 'phase', 'pid',
                             'spawned_executable_sha256', 'exit_code'))
        identity(observation['process_instance_id'])
        require(observation['role'] in ('workspace_leader', 'proxy_leader')
                and observation['phase'] in ('spawned', 'exited'))
        integer(observation['pid'], 1, (1 << 31) - 1)
        require(isinstance(observation['spawned_executable_sha256'], str)
                and DIGEST.fullmatch(observation['spawned_executable_sha256']))
        if observation['phase'] == 'spawned':
            require(observation['exit_code'] is None)
        else:
            integer(observation['exit_code'], -255, 255)
    elif kind == 'proxy_decision':
        closed(observation, ('kind', 'observer_id', 'proxy_instance_id', 'source_event_sha256',
                             'destination_host', 'destination_port', 'outcome', 'http_status',
                             'request_bytes', 'reply_bytes'))
        identity(observation['proxy_instance_id'])
        require(isinstance(observation['source_event_sha256'], str)
                and DIGEST.fullmatch(observation['source_event_sha256']))
        host, port = observation['destination_host'], observation['destination_port']
        require(host is None and port is None or exact_host(host) and type(port) is int and 1 <= port <= 65535)
        integer(observation['http_status'], 200, 599)
        expected = {'connect_completed': (200, 200), 'policy_denied': (403, 403),
                    'authentication_denied': (407, 407), 'proxy_failed': (400, 599)}
        require(observation['outcome'] in expected)
        low, high = expected[observation['outcome']]
        require(low <= observation['http_status'] <= high)
        integer(observation['request_bytes'])
        integer(observation['reply_bytes'])
    elif kind == 'observer_status':
        closed(observation, ('kind', 'observer_id', 'source', 'state', 'reason'))
        require(observation['source'] in SOURCES and observation['state'] in ('observing', 'stopped', 'unavailable'))
        require(observation['reason'] in REASONS if observation['state'] == 'unavailable'
                else observation['reason'] is None)
    else:
        raise ObserverError('source_malformed')
    identity(observation['observer_id'])
    return event


def record(scope, event):
    validate_scope(scope)
    validate_event(event)
    value = {'schema': RECORD_SCHEMA, 'scope': dict(scope), 'event': event}
    data = json.dumps(value, separators=(',', ':'), ensure_ascii=True).encode() + b'\n'
    require(len(data) <= MAX_RECORD, 'source_limit_exceeded')
    return data


def parse_record(data, scope):
    require(len(data) <= MAX_RECORD, 'source_limit_exceeded')
    try:
        value = json.loads(data)
    except (UnicodeError, json.JSONDecodeError):
        raise ObserverError('source_malformed') from None
    closed(value, ('schema', 'scope', 'event'))
    require(value['schema'] == RECORD_SCHEMA)
    validate_scope(value['scope'])
    require(value['scope'] == scope, 'source_scope_mismatch')
    return validate_event(value['event'])
