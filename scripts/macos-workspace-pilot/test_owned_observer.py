"""Held-process lifecycle and metadata-only producer behavior via public journals."""
import contextlib
import json
import select
import subprocess
import sys
import tempfile
import time
import unittest
import uuid
from pathlib import Path

from host_agent import file_digest
from observer_wire import ObserverError, SOURCES, parse_record
from owned_observer import OwnedObserver, parse_completion


@contextlib.contextmanager
def owned_child():
    executable = Path(sys.executable).resolve()
    process = subprocess.Popen([str(executable), '-c',
        'import sys;print("ready",flush=True);sys.stdin.buffer.read()'],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        start_new_session=True)
    try:
        ready, _, _ = select.select([process.stdout], [], [], 3)
        if not ready or process.stdout.readline() != b'ready\n':
            raise RuntimeError('owned fixed fixture did not become ready')
        yield process, executable
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=3)
        process.stdin.close()
        process.stdout.close()


def scope():
    return {key: str(uuid.uuid4()) for key in ('company_id', 'workspace_id', 'host_id')}


def events(path, binding):
    return [parse_record(line, binding) for line in path.read_bytes().splitlines(keepends=True)]


class OwnedObserverTests(unittest.TestCase):
    def test_real_held_leader_produces_paired_instance_digest_exit_and_joined_stopped_status(self):
        with tempfile.TemporaryDirectory() as directory, owned_child() as (process, executable):
            root, binding = Path(directory), scope()
            root.chmod(0o700)
            path = root / 'journal'
            observer = OwnedObserver(path, binding, heartbeat_seconds=0.1)
            try:
                observer.proxy_configuration(root / 'raw')
                observer.process_spawned(process, 'workspace_leader', observer.measure_executable(executable))
                observer.start()
                process.stdin.close()
                process.wait(timeout=3)
            finally:
                observer.close()
            rows = [row['observation'] for row in events(path, binding)]
            lifetime = [row for row in rows if row['kind'] == 'owned_process_lifecycle']
            self.assertEqual([row['phase'] for row in lifetime], ['spawned', 'exited'])
            self.assertEqual({row['pid'] for row in lifetime}, {process.pid})
            self.assertEqual(len({row['process_instance_id'] for row in lifetime}), 1)
            self.assertEqual({row['spawned_executable_sha256'] for row in lifetime}, {file_digest(executable)})
            self.assertEqual(lifetime[1]['exit_code'], 0)
            self.assertFalse(observer.worker.is_alive())
            for source in SOURCES:
                self.assertEqual(next(row['state'] for row in reversed(rows)
                                      if row['kind'] == 'observer_status' and row['source'] == source), 'stopped')
            stamps = [row['observed_at_ms'] for row in events(path, binding)]
            self.assertEqual(stamps, sorted(set(stamps)))

    def test_proxy_source_loss_never_stops_or_fabricates_process_source(self):
        with tempfile.TemporaryDirectory() as directory, owned_child() as (process, executable):
            root, binding = Path(directory), scope()
            root.chmod(0o700)
            journal, raw = root / 'journal', root / 'raw'
            observer = OwnedObserver(journal, binding, heartbeat_seconds=0.1)
            try:
                observer.proxy_configuration(raw)
                observer.process_spawned(process, 'workspace_leader', observer.measure_executable(executable))
                observer.start()
                raw.unlink()
                deadline = time.monotonic() + 3
                while time.monotonic() < deadline:
                    rows = [row['observation'] for row in events(journal, binding)]
                    if any(row['kind'] == 'observer_status' and row['reason'] == 'source_missing' for row in rows):
                        break
                    time.sleep(0.02)
                else:
                    self.fail('source loss was not reported')
                process_states = [row['state'] for row in rows if row['kind'] == 'observer_status' and row['source'] == SOURCES[0]]
                self.assertTrue(process_states and set(process_states) == {'observing'})
                proxy_states = [row for row in rows if row['kind'] == 'observer_status' and row['source'] == SOURCES[1]]
                self.assertEqual(proxy_states[-1]['state'], 'unavailable')
                self.assertEqual(proxy_states[-1]['reason'], 'source_missing')
            finally:
                process.stdin.close()
                process.wait(timeout=3)
                observer.close()

    def test_safe_completion_parser_omits_unsupported_targets_and_never_copies_freeform_text(self):
        observer_id, proxy_id = str(uuid.uuid4()), str(uuid.uuid4())
        stamp = time.time_ns() // 1_000_000
        for target in ('127.0.0.1', 'credential%40example.com', 'Example.COM', 'example.com/path'):
            line = f'HSMOBS1|{proxy_id}|{stamp // 1000}.{stamp % 1000:03}|CONNECT|{target}|443|403|71|120\n'.encode()
            observation = parse_completion(line, observer_id, proxy_id)
            self.assertIsNone(observation['destination_host'])
            self.assertIsNone(observation['destination_port'])
            self.assertNotIn(target, json.dumps(observation))
            self.assertEqual(observation['outcome'], 'policy_denied')

    def test_completion_rejects_wrong_generation_unknown_format_and_overlong_records(self):
        observer_id, proxy_id = str(uuid.uuid4()), str(uuid.uuid4())
        stamp = time.time_ns() // 1_000_000
        line = f'HSMOBS1|{proxy_id}|{stamp // 1000}.{stamp % 1000:03}|CONNECT|example.com|443|200|71|120\n'.encode()
        self.assertEqual(parse_completion(line, observer_id, proxy_id)['outcome'], 'connect_completed')
        for invalid in (line.replace(proxy_id.encode(), str(uuid.uuid4()).encode()),
                        line + b'private extra field', b'x' * 4097):
            with self.assertRaises(ObserverError):
                parse_completion(invalid, observer_id, proxy_id)

    def test_existing_or_replaced_journal_is_not_silently_reused(self):
        with tempfile.TemporaryDirectory() as directory, owned_child() as (process, executable):
            root, binding = Path(directory), scope()
            root.chmod(0o700)
            path = root / 'journal'
            observer = OwnedObserver(path, binding)
            try:
                with self.assertRaises(FileExistsError):
                    OwnedObserver(path, binding)
                observer.proxy_configuration(root / 'raw')
                observer.process_spawned(process, 'workspace_leader', observer.measure_executable(executable))
                observer.start()
                path.rename(root / 'preserved-journal')
                path.write_bytes(b'')
                path.chmod(0o600)
                observer.worker.join(timeout=3)
                self.assertFalse(observer.worker.is_alive(), 'observer continued writing a replaced source')
                self.assertEqual(path.read_bytes(), b'')
                self.assertTrue(events(root / 'preserved-journal', binding))
            finally:
                process.stdin.close()
                process.wait(timeout=3)
                observer.close()


if __name__ == '__main__':
    unittest.main()
