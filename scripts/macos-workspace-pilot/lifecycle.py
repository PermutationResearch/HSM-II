"""Disposable feasibility supervisor, deliberately unregistered in Company OS."""
import contextlib
import os
import secrets
import signal
import socket
import subprocess
import threading
import time
from pathlib import Path

from boundary import native_interpreter, profile
from proxy_proof import SQUID, free_port


def group_alive(pid):
    try:
        os.killpg(pid, 0)
        return True
    except ProcessLookupError:
        return False


def stop_group(process):
    """Only a process launched start_new_session=True by this lab is accepted."""
    with contextlib.suppress(ProcessLookupError):
        os.killpg(process.pid, signal.SIGTERM)
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=3)
    deadline = time.monotonic() + 3
    while group_alive(process.pid) and time.monotonic() < deadline:
        time.sleep(0.02)
    if group_alive(process.pid):
        raise RuntimeError('owned process group remains alive')


class Session:
    """One synthetic grant per generation. Proxy exit retires the entire session.

    An awaitable terminal event joins the owned workload through the watcher;
    close() also joins the watcher and verifies the whole proxy group is gone.
    No server approval, capacity reservation, grant or runtime API is implemented.
    """
    def __init__(self, root, port=None, hosts=('example.com',), observer=None):
        self.root = Path(root).resolve()
        self.root.mkdir(mode=0o700)
        self.stage = self.root / 'stage'
        self.stage.mkdir(mode=0o700)
        self.port = port or free_port()
        self.credential = 'pilot:' + secrets.token_hex(32)
        self.generation = secrets.token_hex(16)
        self.secret = self.root / 'secret'
        self.secret.write_text(self.credential)
        self.secret.chmod(0o600)
        self.proxy = self.workload = self.watcher = None
        self.terminal = threading.Event()
        self.error = None
        self.observer = observer
        self.config = self.root / 'squid.conf'
        self.config.write_text(self.configuration(hosts))

    def configuration(self, hosts):
        if not hosts or any(not host or any(c not in 'abcdefghijklmnopqrstuvwxyz0123456789.-' for c in host) for host in hosts):
            raise ValueError('reviewed exact hosts required')
        (self.root / 'hosts').write_text('')
        (self.root / 'auth.py').write_text(
            'import sys,urllib.parse\nfrom pathlib import Path\n'
            f'expected=Path({str(self.secret)!r}).read_text()\n'
            'for line in sys.stdin:\n'
            " parts=[urllib.parse.unquote(p) for p in line.strip().split()]\n"
            " print('OK' if ':'.join(parts)==expected else 'ERR',flush=True)\n")
        access_log = (self.observer.proxy_configuration(self.root / 'observer-squid.log').rstrip('\n')
                      if self.observer is not None else 'access_log none')
        return f'''http_port 127.0.0.1:{self.port}
http_port [::1]:{self.port}
visible_hostname hsm-mac-lifecycle
pid_filename {self.root}/squid.pid
cache_log {self.root}/squid.log
{access_log}
cache_store_log none
hosts_file {self.root}/hosts
pinger_enable off
shutdown_lifetime 0 seconds
auth_param basic program {native_interpreter()} {self.root}/auth.py
auth_param basic children 1
acl authenticated proxy_auth REQUIRED
acl connect method CONNECT
acl tls_port port 443
acl allowed dstdomain -n {' '.join(hosts)}
acl nonpublic dst 0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.168.0.0/16 ::/128 ::1/128 fc00::/7 fe80::/10 ff00::/8
http_access deny !connect
http_access deny !tls_port
http_access deny !allowed
http_access deny nonpublic
http_access allow authenticated
http_access deny all
cache deny all
'''

    def start(self, workload=True, stubborn=False):
        if self.proxy is not None:
            raise RuntimeError('retired generation cannot be restarted')
        subprocess.run([str(SQUID), '-k', 'parse', '-f', str(self.config)],
                       capture_output=True, timeout=5, check=True)
        proxy_digest = self.observer.measure_executable(SQUID) if self.observer is not None else None
        self.proxy = subprocess.Popen([str(SQUID), '-N', '-f', str(self.config)],
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                      start_new_session=True)
        try:
            if self.observer is not None:
                self.observer.process_spawned(self.proxy, 'proxy_leader', proxy_digest)
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                try:
                    with socket.create_connection(('127.0.0.1', self.port), timeout=0.2):
                        break
                except OSError:
                    if self.proxy.poll() is not None:
                        raise RuntimeError('owned proxy exited before readiness')
                    time.sleep(0.02)
            else:
                raise RuntimeError('owned proxy never ready')
            if workload:
                script = self.stage / 'workload.py'
                script.write_text('import signal,time\nstopped=False\n'
                                  'def stop(*_):\n global stopped\n stopped=True\n'
                                  f'signal.signal(signal.SIGTERM,{"signal.SIG_IGN" if stubborn else "stop"})\n'
                                  "print('ready',flush=True)\n"
                                  'while not stopped: time.sleep(0.02)\n')
                workload_digest = (self.observer.measure_executable('/usr/bin/sandbox-exec')
                                   if self.observer is not None else None)
                self.workload = subprocess.Popen(
                    ['/usr/bin/sandbox-exec', '-p', profile(self.stage, native_interpreter(), script, self.port),
                     str(native_interpreter()), '-B', str(script)], cwd=self.stage,
                    env={'PATH': '/usr/bin:/bin', 'HOME': str(self.stage), 'TMPDIR': str(self.stage)},
                    close_fds=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                    start_new_session=True)
                if self.observer is not None:
                    self.observer.process_spawned(self.workload, 'workspace_leader', workload_digest)
                # Fixed trusted child emits once, then waits; select bounds startup.
                import select
                ready, _, _ = select.select([self.workload.stdout], [], [], 3)
                if not ready or self.workload.stdout.readline() != b'ready\n':
                    raise RuntimeError('sandboxed workload did not become ready')
            if self.observer is not None:
                self.observer.start()
            self.watcher = threading.Thread(target=self.watch, name='mac-pilot-owned-supervisor')
            self.watcher.start()
            return self
        except BaseException:
            self.close()
            raise

    def watch(self):
        try:
            self.proxy.wait()
            self.secret.unlink(missing_ok=True)
            if self.workload:
                stop_group(self.workload)
            stop_group(self.proxy)
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            self.error = type(error).__name__
        finally:
            self.terminal.set()

    def revoke(self):
        self.secret.unlink(missing_ok=True)
        if self.proxy:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.proxy.pid, signal.SIGTERM)
        if not self.terminal.wait(8):
            raise RuntimeError('revocation terminal deadline exceeded')
        self.close()

    def close(self):
        if self.proxy and self.proxy.poll() is None:
            with contextlib.suppress(ProcessLookupError):
                os.killpg(self.proxy.pid, signal.SIGTERM)
        if self.watcher:
            self.watcher.join(timeout=8)
            if self.watcher.is_alive():
                raise RuntimeError('supervisor did not join')
        else:
            if self.workload:
                stop_group(self.workload)
            if self.proxy:
                stop_group(self.proxy)
        if self.workload and self.workload.stdout:
            self.workload.stdout.close()
        self.secret.unlink(missing_ok=True)
        if self.observer is not None:
            self.observer.close()
        if self.error or (self.proxy and group_alive(self.proxy.pid)):
            raise RuntimeError('owned session cleanup failed')

    def __enter__(self):
        return self.start()

    def __exit__(self, *_):
        self.close()
