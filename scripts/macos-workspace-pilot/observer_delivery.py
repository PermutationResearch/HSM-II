"""Optional journal delivery, with independent durable exact-retry state."""
import hashlib
import json
import os
import stat
import time
import uuid
from pathlib import Path

from observer_wire import (EVENTS_SCHEMA, MAX_JOURNAL, MAX_RECORD, PORTABLE, REASONS, SOURCES,
                           ObserverError, closed, identity, parse_record, require, validate_event)

SCHEMA = 'company_os.macos_workspace_host_observer_client_state.v1'
CURSOR_KEYS = ('identity', 'offset', 'seen_size', 'anchor', 'observer_times',
               'source_states', 'reported_gaps', 'fault')
TERMINAL_FAULTS = {'source_replaced', 'source_truncated', 'source_scope_mismatch',
                   'source_malformed', 'source_limit_exceeded'}


def validate_cursor(value):
    closed(value, CURSOR_KEYS)
    require(value['identity'] is None or isinstance(value['identity'], list) and len(value['identity']) == 2
            and all(type(item) is int and item >= 0 for item in value['identity']))
    require(all(type(value[key]) is int and 0 <= value[key] <= MAX_JOURNAL for key in ('offset', 'seen_size')))
    anchor = value['anchor']
    if anchor is not None:
        closed(anchor, ('start', 'length', 'sha256'))
        require(type(anchor['start']) is int and 0 <= anchor['start'] <= value['offset']
                and type(anchor['length']) is int and 1 <= anchor['length'] <= MAX_RECORD
                and anchor['start'] + anchor['length'] == value['offset']
                and isinstance(anchor['sha256'], str) and len(anchor['sha256']) == 64
                and all(char in '0123456789abcdef' for char in anchor['sha256']))
    times = value['observer_times']
    require(isinstance(times, dict) and len(times) <= 65)
    for observer_id, stamp in times.items():
        identity(observer_id)
        require(type(stamp) is int and 1 <= stamp <= PORTABLE)
    require(isinstance(value['source_states'], dict) and set(value['source_states']).issubset(SOURCES))
    for source, event in value['source_states'].items():
        validate_event(event)
        require(event['observation']['kind'] == 'observer_status' and event['observation']['source'] == source)
    require(isinstance(value['reported_gaps'], dict) and set(value['reported_gaps']).issubset(SOURCES)
            and all(reason in REASONS for reason in value['reported_gaps'].values())
            and (value['fault'] is None or value['fault'] in TERMINAL_FAULTS))


def read_prefix(path, scope, cursor):
    """Read only a stable complete-line prefix, never following a journal symlink."""
    parent = Path(path).parent.lstat()
    require(stat.S_ISDIR(parent.st_mode) and parent.st_uid == os.getuid()
            and stat.S_IMODE(parent.st_mode) == 0o700, 'source_malformed')
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    except FileNotFoundError:
        raise ObserverError('source_missing') from None
    except OSError:
        raise ObserverError('source_malformed') from None
    after = json.loads(json.dumps(cursor))
    events = []
    with os.fdopen(fd, 'rb') as stream:
        first = os.fstat(stream.fileno())
        require(stat.S_ISREG(first.st_mode) and first.st_uid == os.getuid()
                and stat.S_IMODE(first.st_mode) == 0o600, 'source_malformed')
        observed_identity = [first.st_dev, first.st_ino]
        require(cursor['identity'] is None or cursor['identity'] == observed_identity, 'source_replaced')
        require(first.st_size >= max(cursor['offset'], cursor['seen_size']), 'source_truncated')
        require(first.st_size <= MAX_JOURNAL, 'source_limit_exceeded')
        anchor = cursor['anchor']
        if anchor is not None:
            stream.seek(anchor['start'])
            require(hashlib.sha256(stream.read(anchor['length'])).hexdigest() == anchor['sha256'], 'source_replaced')
        stream.seek(cursor['offset'])
        data = stream.read(min(first.st_size - cursor['offset'], 33 * MAX_RECORD))
        stream.seek(cursor['offset'])
        require(stream.read(len(data)) == data, 'source_replaced')
        final = os.fstat(stream.fileno())
        require((final.st_dev, final.st_ino) == (first.st_dev, first.st_ino)
                and final.st_size >= first.st_size, 'source_truncated')
    offset = cursor['offset']
    identifiers = set()
    for part in data.split(b'\n'):
        complete = offset + len(part) < cursor['offset'] + len(data)
        require(len(part) + (1 if complete else 0) <= MAX_RECORD, 'source_limit_exceeded')
        if not complete or len(events) == 32:
            break
        line = part + b'\n'
        event = parse_record(line, scope)
        require(event['event_id'] not in identifiers)
        identifiers.add(event['event_id'])
        observer_id = event['observation']['observer_id']
        require(len(after['observer_times']) < 64 or observer_id in after['observer_times'], 'source_limit_exceeded')
        require(event['observed_at_ms'] > after['observer_times'].get(observer_id, 0))
        after['observer_times'][observer_id] = event['observed_at_ms']
        observation = event['observation']
        if observation['kind'] == 'observer_status':
            after['source_states'][observation['source']] = event
            after['reported_gaps'].pop(observation['source'], None)
        events.append(event)
        after['anchor'] = {'start': offset, 'length': len(line), 'sha256': hashlib.sha256(line).hexdigest()}
        offset += len(line)
    after.update(identity=observed_identity, offset=offset, seen_size=first.st_size)
    return events, after, offset == first.st_size or not data.endswith(b'\n') and offset + MAX_RECORD > first.st_size


def gap(state, cursor, source, reason):
    if cursor['reported_gaps'].get(source) == reason:
        return None
    stamp = max(time.time_ns() // 1_000_000, cursor['observer_times'].get(state['reporter_id'], 0) + 1)
    cursor['observer_times'][state['reporter_id']] = stamp
    cursor['reported_gaps'][source] = reason
    return {'event_id': str(uuid.uuid4()), 'observed_at_ms': stamp,
            'observation': {'kind': 'observer_status', 'observer_id': state['reporter_id'],
                            'source': source, 'state': 'unavailable', 'reason': reason}}


def flush(transport, state, path, write_private):
    pending = state['pending']
    if pending is None:
        return
    closed(pending, ('body', 'after'))
    body = closed(pending['body'], ('schema', 'scope', 'events'))
    require(body['schema'] == EVENTS_SCHEMA and body['scope'] == state['scope']
            and isinstance(body['events'], list) and 1 <= len(body['events']) <= 32)
    for event in body['events']:
        validate_event(event)
    require(len({event['event_id'] for event in body['events']}) == len(body['events']))
    validate_cursor(pending['after'])
    value = transport.request('/observer-events', pending['body'])
    closed(value, ('accepted', 'replayed', 'runtimeIntegration', 'activationAvailable'))
    require(value['runtimeIntegration'] == 'blocked' and value['activationAvailable'] is False,
            'observer_response_invalid')
    require(type(value['accepted']) is int and type(value['replayed']) is int
            and value['accepted'] >= 0 and value['replayed'] >= 0
            and value['accepted'] + value['replayed'] == len(pending['body']['events']),
            'observer_response_invalid')
    state.update(pending['after'])
    state['pending'] = None
    write_private(path, state)


def fresh_sources(state):
    now = time.time_ns() // 1_000_000
    return {source for source, event in state['source_states'].items()
            if state['fault'] is None and source not in state['reported_gaps']
            and event['observation']['state'] == 'observing'
            and 0 <= now - event['observed_at_ms'] <= 15000}


def deliver(config, transport, read_private, write_private):
    """Caller owns the existing host writer lock; never edits legacy state shape."""
    path = Path(config['state_dir']) / 'observer-state.json'
    scope = {key: config[key] for key in ('company_id', 'workspace_id', 'host_id')}
    state = (read_private(path) if path.exists() else {
        'schema': SCHEMA, 'scope': scope, 'credential_id': config['credential_id'],
        'journal_path': config['observer_journal_path'], 'reporter_id': str(uuid.uuid4()),
        'identity': None, 'offset': 0, 'seen_size': 0, 'anchor': None, 'observer_times': {},
        'source_states': {}, 'reported_gaps': {}, 'fault': None, 'pending': None})
    closed(state, ('schema', 'scope', 'credential_id', 'journal_path', 'reporter_id', *CURSOR_KEYS, 'pending'))
    require(state['schema'] == SCHEMA and state['scope'] == scope and state['credential_id'] == config['credential_id']
            and state['journal_path'] == config['observer_journal_path'], 'observer_state_binding_changed')
    identity(state['reporter_id'])
    validate_cursor({key: state[key] for key in CURSOR_KEYS})
    flush(transport, state, path, write_private)
    cursor = {key: json.loads(json.dumps(state[key])) for key in CURSOR_KEYS}
    events, eof, failure = [], False, cursor['fault']
    if failure is None:
        try:
            events, cursor, eof = read_prefix(config['observer_journal_path'], scope, cursor)
        except (OSError, ObserverError) as error:
            failure = str(error) if isinstance(error, ObserverError) else 'observer_failed'
            if failure in TERMINAL_FAULTS:
                cursor['fault'] = failure
    for source in SOURCES:
        if len(events) == 32:
            break
        last = cursor['source_states'].get(source)
        reason = failure
        if reason is None and eof:
            if last is None:
                reason = 'source_missing'
            elif last['observation']['state'] == 'observing' and time.time_ns() // 1_000_000 - last['observed_at_ms'] > 15000:
                reason = 'source_stale'
        if reason is not None:
            event = gap(state, cursor, source, reason)
            if event is not None:
                events.append(event)
    if not events:
        state.update(cursor)
        write_private(path, state)
        return fresh_sources(state)
    state['pending'] = {'body': {'schema': EVENTS_SCHEMA, 'scope': scope, 'events': events}, 'after': cursor}
    write_private(path, state)
    flush(transport, state, path, write_private)
    return fresh_sources(state)
