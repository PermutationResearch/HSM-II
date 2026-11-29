"""Metadata observers attached only to the disposable supervisor's held leaders."""
import fcntl
import hashlib
import os
import stat
import subprocess
import threading
import time
import uuid
from pathlib import Path

from host_agent import AgentError, file_digest, private_directory
from observer_wire import (MAX_JOURNAL, MAX_RECORD, SOURCES, ObserverError, exact_host,
                           integer, record, require, validate_scope)


class Journal:
    def __init__(self, path, scope):
        self.path = Path(path)
        private_directory(self.path.parent)
        validate_scope(scope)
        self.scope = dict(scope)
        self.fd = os.open(self.path, os.O_WRONLY | os.O_APPEND | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        info = os.fstat(self.fd)
        self.identity = (info.st_dev, info.st_ino)
        self.last_ms = 0
        self.lock = threading.Lock()

    def append(self, observation, terminal=False):
        with self.lock:
            info, current = os.fstat(self.fd), self.path.lstat()
            require(self.identity == (info.st_dev, info.st_ino) == (current.st_dev, current.st_ino)
                    and stat.S_ISREG(current.st_mode), 'source_replaced')
            require(current.st_uid == os.getuid() and stat.S_IMODE(current.st_mode) == 0o600, 'source_malformed')
            stamp = max(time.time_ns() // 1_000_000, self.last_ms + 1)
            event = {'event_id': str(uuid.uuid4()), 'observed_at_ms': stamp, 'observation': observation}
            data = record(self.scope, event)
            limit = MAX_JOURNAL if terminal else MAX_JOURNAL - 2 * MAX_RECORD
            require(info.st_size + len(data) <= limit, 'source_limit_exceeded')
            require(os.write(self.fd, data) == len(data), 'observer_failed')
            os.fsync(self.fd)
            self.last_ms = stamp
            return event

    def close(self):
        if self.fd is not None:
            os.close(self.fd)
            self.fd = None


def parse_completion(line, observer_id, proxy_instance_id):
    """Accept only our literal format; unsupported destinations never leave this seam."""
    require(len(line) <= MAX_RECORD, 'source_limit_exceeded')
    try:
        parts = line.rstrip(b'\n').decode('ascii').split('|')
        require(len(parts) == 9 and parts[0] == 'HSMOBS1' and parts[3] == 'CONNECT')
        require(parts[1] == proxy_instance_id, 'source_scope_mismatch')
        seconds, millis = parts[2].split('.')
        require(seconds.isdecimal() and len(millis) == 3 and millis.isdecimal())
        stamp = int(seconds) * 1000 + int(millis)
        require(0 < stamp <= time.time_ns() // 1_000_000 + 15000)
        require(all(part.isdecimal() for part in parts[5:]))
        port, status, request_bytes, reply_bytes = map(int, parts[5:])
        integer(request_bytes)
        integer(reply_bytes)
        require(1 <= port <= 65535 and (status == 200 or 400 <= status <= 599))
    except ObserverError:
        raise
    except (UnicodeError, ValueError):
        raise ObserverError('source_malformed') from None
    host = parts[4] if exact_host(parts[4]) else None
    outcome = {200: 'connect_completed', 403: 'policy_denied', 407: 'authentication_denied'}.get(status, 'proxy_failed')
    return {'kind': 'proxy_decision', 'observer_id': observer_id, 'proxy_instance_id': proxy_instance_id,
            'source_event_sha256': 'sha256:' + hashlib.sha256(line).hexdigest(),
            'destination_host': host, 'destination_port': port if host is not None else None,
            'outcome': outcome, 'http_status': status, 'request_bytes': request_bytes, 'reply_bytes': reply_bytes}


class OwnedObserver:
    """No launcher: Session supplies actual held Popen objects after its fixed spawn.

    Observes leader lifetime and completed CONNECT records only. It cannot attest
    descendant exec, file activity, general network traffic or enforcement.
    """
    def __init__(self, journal_path, scope, heartbeat_seconds=2.0):
        require(type(heartbeat_seconds) in (int, float) and 0.1 <= heartbeat_seconds <= 5,
                'observer_failed')
        self.observer_id = str(uuid.uuid4())
        self.proxy_instance_id = str(uuid.uuid4())
        self.journal = Journal(journal_path, scope)
        self.heartbeat_seconds = heartbeat_seconds
        self.processes = []
        self.raw_path = self.raw_identity = None
        self.raw_offset = 0
        self.proxy_fault = None
        self.worker = None
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.closed = False
        self.error = None

    @staticmethod
    def measure_executable(path):
        try:
            return file_digest(path)
        except (OSError, AgentError):
            raise ObserverError('observer_failed') from None

    def proxy_configuration(self, path):
        require(self.raw_path is None, 'observer_failed')
        self.raw_path = Path(path)
        private_directory(self.raw_path.parent)
        require(not any(char in str(self.raw_path) for char in ('\n', '\r', ' ', '\t')), 'observer_failed')
        fd = os.open(self.raw_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        try:
            info = os.fstat(fd)
            self.raw_identity = (info.st_dev, info.st_ino)
        finally:
            os.close(fd)
        return (f'logformat hsm_observer HSMOBS1|{self.proxy_instance_id}|%ts.%03tu|%>rm|%#>rd|%>rP|%>Hs|%>st|%<st\n'
                'acl hsm_observer_connect method CONNECT\n'
                f'access_log stdio:{self.raw_path} logformat=hsm_observer buffer-size=0KB on-error=die hsm_observer_connect\n')

    def process_spawned(self, process, role, executable_sha256):
        require(isinstance(process, subprocess.Popen) and role in ('workspace_leader', 'proxy_leader'), 'observer_failed')
        with self.lock:
            require(not self.closed and not any(row['process'] is process for row in self.processes), 'observer_failed')
            item = {'process': process, 'process_instance_id': str(uuid.uuid4()), 'role': role,
                    'spawned_executable_sha256': executable_sha256, 'exited': False}
            self.processes.append(item)
            self._lifecycle(item, 'spawned', None)

    def _lifecycle(self, item, phase, code):
        self.journal.append({'kind': 'owned_process_lifecycle', 'observer_id': self.observer_id,
            'process_instance_id': item['process_instance_id'], 'role': item['role'], 'phase': phase,
            'pid': item['process'].pid, 'spawned_executable_sha256': item['spawned_executable_sha256'], 'exit_code': code})

    def _status(self, source, state, reason=None, terminal=False):
        self.journal.append({'kind': 'observer_status', 'observer_id': self.observer_id,
                             'source': source, 'state': state, 'reason': reason}, terminal=terminal)

    def _read_proxy(self):
        require(self.raw_path is not None, 'source_missing')
        try:
            fd = os.open(self.raw_path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        except FileNotFoundError:
            raise ObserverError('source_missing') from None
        with os.fdopen(fd, 'rb') as stream:
            info = os.fstat(stream.fileno())
            require(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid()
                    and stat.S_IMODE(info.st_mode) == 0o600, 'source_malformed')
            require((info.st_dev, info.st_ino) == self.raw_identity, 'source_replaced')
            require(info.st_size >= self.raw_offset, 'source_truncated')
            require(info.st_size <= MAX_JOURNAL, 'source_limit_exceeded')
            stream.seek(self.raw_offset)
            data = stream.read(min(info.st_size - self.raw_offset, 128 * 1024))
            stream.seek(self.raw_offset)
            require(stream.read(len(data)) == data, 'source_replaced')
        consumed = 0
        for line in data.splitlines(keepends=True):
            require(len(line) <= MAX_RECORD, 'source_limit_exceeded')
            if not line.endswith(b'\n'):
                break
            self.journal.append(parse_completion(line, self.observer_id, self.proxy_instance_id))
            consumed += len(line)
        self.raw_offset += consumed

    def _sample(self, heartbeat):
        with self.lock:
            for item in self.processes:
                code = item['process'].poll()
                if code is not None and not item['exited']:
                    self._lifecycle(item, 'exited', code)
                    item['exited'] = True
            if self.proxy_fault is None:
                try:
                    self._read_proxy()
                except (OSError, ObserverError) as error:
                    self.proxy_fault = str(error) if isinstance(error, ObserverError) else 'observer_failed'
                    self._status(SOURCES[1], 'unavailable', self.proxy_fault)
            if heartbeat:
                live = any(not row['exited'] for row in self.processes)
                self._status(SOURCES[0], 'observing' if live else 'stopped')
                if self.proxy_fault is None:
                    proxy_live = any(row['role'] == 'proxy_leader' and not row['exited'] for row in self.processes)
                    self._status(SOURCES[1], 'observing' if proxy_live else 'stopped')

    def start(self):
        require(self.worker is None and not self.closed and self.processes, 'observer_failed')
        self._sample(True)
        self.worker = threading.Thread(target=self._watch, name='mac-pilot-owned-observer')
        self.worker.start()

    def _watch(self):
        deadline = time.monotonic() + self.heartbeat_seconds
        try:
            while not self.stop.wait(0.1):
                heartbeat = time.monotonic() >= deadline
                self._sample(heartbeat)
                if heartbeat:
                    deadline = time.monotonic() + self.heartbeat_seconds
        except (OSError, ObserverError) as error:
            self.error = str(error) if isinstance(error, ObserverError) else 'observer_failed'
            for source in SOURCES:
                try:
                    self._status(source, 'unavailable', self.error, terminal=True)
                except (OSError, ObserverError):
                    break

    def health(self):
        """Local source health only; never readiness or execution authorization."""
        if self.closed or self.worker is None or not self.worker.is_alive():
            return 'observer_failed'
        if self.error or self.proxy_fault:
            return self.error or self.proxy_fault
        try:
            for path, expected in ((self.journal.path, self.journal.identity),
                                   (self.raw_path, self.raw_identity)):
                if path is None:
                    return 'source_missing'
                info = path.lstat()
                if (info.st_dev, info.st_ino) != expected:
                    return 'source_replaced'
                if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid()
                        or stat.S_IMODE(info.st_mode) != 0o600):
                    return 'source_malformed'
                if info.st_size > MAX_JOURNAL:
                    return 'source_limit_exceeded'
            if self.raw_path.stat().st_size < self.raw_offset:
                return 'source_truncated'
        except FileNotFoundError:
            return 'source_missing'
        except OSError:
            return 'observer_failed'
        return None

    def close(self):
        if self.closed:
            return
        self.stop.set()
        if self.worker:
            self.worker.join(timeout=5)
            require(not self.worker.is_alive(), 'observer_failed')
        try:
            if self.error is None:
                self._sample(False)
                for source in SOURCES:
                    if source != SOURCES[1] or self.proxy_fault is None:
                        self._status(source, 'stopped', terminal=True)
        except (OSError, ObserverError) as error:
            self.error = str(error) if isinstance(error, ObserverError) else 'observer_failed'
        finally:
            self.closed = True
            self.journal.close()
