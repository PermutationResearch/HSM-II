"""Authenticated journal delivery behavior through real owned HTTP and files."""
import copy
import json
import time
import unittest
import uuid

import host_agent as agent
from observer_wire import MAX_JOURNAL, RECORD_SCHEMA, SOURCES
from test_host_agent import HostFixture


def event(source, stamp, observer_id, state='observing', reason=None):
    return {'event_id': str(uuid.uuid4()), 'observed_at_ms': stamp,
            'observation': {'kind': 'observer_status', 'observer_id': observer_id,
                            'source': source, 'state': state, 'reason': reason}}


def attach(fixture, events=None):
    path = fixture.root / 'observer.jsonl'
    fixture.config['observer_journal_path'] = str(path)
    fixture.save_config()
    if events is None:
        observer_id = str(uuid.uuid4())
        stamp = time.time_ns() // 1_000_000
        events = [event(source, stamp + index, observer_id) for index, source in enumerate(SOURCES)]
    records = [{'schema': RECORD_SCHEMA, 'scope': agent.scope(fixture.config), 'event': item} for item in events]
    path.write_bytes(b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n' for row in records))
    path.chmod(0o600)
    return path, records


def observations(fixture):
    return [item['observation'] for body in fixture.observer_bodies for item in body['events']]


class ObserverDeliveryTests(unittest.TestCase):
    def test_fresh_uploaded_sources_alone_suppress_corresponding_legacy_gaps(self):
        with HostFixture() as fixture:
            path, rows = attach(fixture)
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.observer_bodies[0]['events'], [row['event'] for row in rows])
            self.assertEqual({item['observation']['kind'] for item in fixture.telemetry_bodies[0]['events']},
                             {'collector_heartbeat', 'policy_cached'})
            state = json.loads((fixture.state / 'observer-state.json').read_text())
            self.assertEqual(state['offset'], path.stat().st_size)
            self.assertIsNone(state['pending'])
            self.assertEqual((fixture.state / 'observer-state.json').stat().st_mode & 0o777, 0o600)

    def test_response_loss_retains_exact_pending_batch_and_cursor_across_restart(self):
        with HostFixture() as fixture:
            path, _ = attach(fixture)
            fixture.drop_observer_once = True
            with self.assertRaisesRegex(agent.AgentError, 'host_transport_unavailable'):
                agent.run_once(fixture.config_path)
            state = json.loads((fixture.state / 'observer-state.json').read_text())
            self.assertEqual(state['offset'], 0, 'cursor committed before acknowledgement')
            self.assertEqual(state['pending']['body'], fixture.observer_bodies[0])
            self.assertEqual(fixture.ack_bodies, [], 'new policy work overtook observer retry')
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.observer_bodies[0], fixture.observer_bodies[1])
            state = json.loads((fixture.state / 'observer-state.json').read_text())
            self.assertEqual(state['offset'], path.stat().st_size)
            self.assertIsNone(state['pending'])
            self.assertNotIn(fixture.credential, json.dumps(state))
            self.assertNotIn(fixture.bearer, json.dumps(state))

    def test_lost_gap_response_replays_generated_event_ids_before_new_source_intake(self):
        with HostFixture() as fixture:
            path, _ = attach(fixture)
            path.unlink()
            fixture.drop_observer_once = True
            with self.assertRaisesRegex(agent.AgentError, 'host_transport_unavailable'):
                agent.run_once(fixture.config_path)
            agent.run_once(fixture.config_path)
            self.assertEqual(len(fixture.observer_bodies), 2)
            self.assertEqual(fixture.observer_bodies[0], fixture.observer_bodies[1],
                             'generated observer gap was not replayed exactly')

    def test_missing_source_reports_only_explicit_unavailable_and_keeps_legacy_gaps(self):
        with HostFixture() as fixture:
            path, _ = attach(fixture)
            path.unlink()
            agent.run_once(fixture.config_path)
            self.assertEqual({row['reason'] for row in observations(fixture)}, {'source_missing'})
            self.assertEqual({row['state'] for row in observations(fixture)}, {'unavailable'})
            self.assertEqual({row['observation'].get('reason') for row in fixture.telemetry_bodies[0]['events']
                              if row['observation']['kind'] == 'observation_gap'},
                             {'process_observation_unavailable', 'proxy_observation_unavailable'})

    def test_old_observing_source_is_unavailable_but_old_stopped_source_stays_stopped(self):
        for state in ('observing', 'stopped'):
            with self.subTest(state=state), HostFixture() as fixture:
                stamp = time.time_ns() // 1_000_000 - 20000
                observer_id = str(uuid.uuid4())
                attach(fixture, [event(source, stamp + index, observer_id, state) for index, source in enumerate(SOURCES)])
                agent.run_once(fixture.config_path)
                unavailable = [row for row in observations(fixture) if row['state'] == 'unavailable']
                self.assertEqual({row['reason'] for row in unavailable}, {'source_stale'} if state == 'observing' else set())
                self.assertEqual(len(fixture.telemetry_bodies[0]['events']), 4)

    def test_identity_replacement_and_truncation_fail_closed_without_silent_cursor_reset(self):
        for failure in ('source_replaced', 'source_truncated'):
            with self.subTest(failure=failure), HostFixture() as fixture:
                path, _ = attach(fixture)
                agent.run_once(fixture.config_path)
                committed = json.loads((fixture.state / 'observer-state.json').read_text())['offset']
                if failure == 'source_replaced':
                    path.rename(fixture.root / 'preserved-old-journal')
                    attach(fixture)
                else:
                    path.write_bytes(b'')
                agent.run_once(fixture.config_path)
                self.assertEqual({row['reason'] for row in observations(fixture) if row['state'] == 'unavailable'}, {failure})
                state = json.loads((fixture.state / 'observer-state.json').read_text())
                self.assertEqual(state['offset'], committed)
                self.assertEqual(state['fault'], failure)

    def test_closed_scope_future_and_bounds_refuse_source_metadata(self):
        for failure in ('extra', 'scope', 'future', 'record_limit', 'journal_limit'):
            with self.subTest(failure=failure), HostFixture() as fixture:
                path, rows = attach(fixture)
                if failure == 'extra':
                    rows[0]['event']['observation']['command'] = 'must-not-leave-source'
                elif failure == 'scope':
                    rows[0]['scope']['workspace_id'] = str(uuid.uuid4())
                elif failure == 'future':
                    rows[0]['event']['observed_at_ms'] += 16000
                if failure == 'record_limit':
                    path.write_bytes(b'x' * 4097)
                elif failure == 'journal_limit':
                    with path.open('r+b') as stream:
                        stream.truncate(MAX_JOURNAL + 1)
                else:
                    path.write_bytes(b''.join(json.dumps(row).encode() + b'\n' for row in rows))
                agent.run_once(fixture.config_path)
                rows_sent = observations(fixture)
                self.assertTrue(all(row['state'] == 'unavailable' for row in rows_sent))
                expected = ('source_scope_mismatch' if failure == 'scope' else 'source_limit_exceeded'
                            if failure.endswith('limit') else 'source_malformed')
                self.assertEqual({row['reason'] for row in rows_sent}, {expected})
                self.assertNotIn('must-not-leave-source', json.dumps(fixture.observer_bodies))

    def test_partial_line_is_not_consumed_and_later_append_retains_original_ids(self):
        with HostFixture() as fixture:
            path, rows = attach(fixture)
            original = path.read_bytes()
            third = copy.deepcopy(rows[-1])
            third['event']['event_id'] = str(uuid.uuid4())
            third['event']['observed_at_ms'] += 1
            line = json.dumps(third).encode() + b'\n'
            with path.open('ab') as stream:
                stream.write(line[:20])
            agent.run_once(fixture.config_path)
            self.assertEqual(json.loads((fixture.state / 'observer-state.json').read_text())['offset'], len(original))
            with path.open('ab') as stream:
                stream.write(line[20:])
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.observer_bodies[-1]['events'], [third['event']])

    def test_fifo_batches_are_bounded_and_do_not_skip_unconsumed_records(self):
        with HostFixture() as fixture:
            stamp, observer_id = time.time_ns() // 1_000_000, str(uuid.uuid4())
            events = [event(SOURCES[index % 2], stamp + index, observer_id) for index in range(40)]
            path, _ = attach(fixture, events)
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.observer_bodies[0]['events'], events[:32])
            self.assertLess(json.loads((fixture.state / 'observer-state.json').read_text())['offset'], path.stat().st_size)
            agent.run_once(fixture.config_path)
            self.assertEqual(fixture.observer_bodies[1]['events'], events[32:])

    def test_invalid_private_permissions_and_symlink_are_not_read_as_observer_sources(self):
        for mode in ('permissions', 'symlink'):
            with self.subTest(mode=mode), HostFixture() as fixture:
                path, _ = attach(fixture)
                if mode == 'permissions':
                    path.chmod(0o644)
                else:
                    old = fixture.root / 'preserved-journal'
                    path.rename(old)
                    path.symlink_to(old)
                agent.run_once(fixture.config_path)
                self.assertEqual({row['reason'] for row in observations(fixture)}, {'source_malformed'})

    def test_revoked_credential_cannot_flush_observer_pending_or_restart_auth(self):
        with HostFixture() as fixture:
            attach(fixture)
            fixture.drop_observer_once = True
            with self.assertRaises(agent.AgentError):
                agent.run_once(fixture.config_path)
            pending = (fixture.state / 'observer-state.json').read_bytes()
            fixture.revoked = True
            with self.assertRaisesRegex(agent.AgentError, 'host_http_401'):
                agent.run_once(fixture.config_path)
            count = len(fixture.requests)
            with self.assertRaisesRegex(agent.AgentError, 'host_authorization_refused'):
                agent.run_once(fixture.config_path)
            self.assertEqual(len(fixture.requests), count)
            self.assertEqual((fixture.state / 'observer-state.json').read_bytes(), pending)


if __name__ == '__main__':
    unittest.main()
