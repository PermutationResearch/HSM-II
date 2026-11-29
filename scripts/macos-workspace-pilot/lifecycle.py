"""Disposable feasibility supervisor, deliberately unregistered in Company OS."""
import contextlib
import copy
import os
import secrets
import signal
import socket
import subprocess
import threading
import time
from pathlib import Path

from boundary import native_interpreter, profile
from host_agent import file_digest
from proxy_proof import SQUID, free_port
from proxy_policy import NONPUBLIC_DESTINATIONS, reviewed_hosts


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


def stop_leader(process):
    """Orderly stop of a held child inside the Rust-owned controller group."""
    if process.poll() is None:
        with contextlib.suppress(ProcessLookupError):
            process.terminate()
    try:
        process.wait(timeout=3)
    except subprocess.TimeoutExpired:
        with contextlib.suppress(ProcessLookupError):
            process.kill()
        process.wait(timeout=3)


class Session:
    """One synthetic grant per generation. Proxy exit retires the entire session.

    An awaitable terminal event joins the owned workload through the watcher;
    close() also joins the watcher and verifies standalone proxy groups are gone.
    In fixed controller-group mode it reaps held leaders; Rust retires that group.
    Squid's fixed auth helper may own another session and exits on stdin EOF.
    No server approval, capacity reservation, grant or runtime API is implemented.
    """
    def __init__(self, root, port=None, hosts=('example.com',), observer=None, controller_owned_group=False):
        if type(controller_owned_group) is not bool or controller_owned_group and os.getpgrp() != os.getpid():
            raise ValueError('dedicated controller process group required')
        self.controller_owned_group = controller_owned_group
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
        self.hosts = reviewed_hosts(hosts)
        self.prepared = None
        self.script = self.stage / 'workload.py'
        self.profile = self.root / 'profile.sb'
        self.config = self.root / 'squid.conf'
        self.config.write_text(self.configuration(self.hosts))

    def stop_owned(self, process):
        (stop_leader if self.controller_owned_group else stop_group)(process)

    def terminate_proxy(self):
        if self.proxy is not None:
            with contextlib.suppress(ProcessLookupError):
                if self.controller_owned_group:
                    self.proxy.terminate()
                else:
                    os.killpg(self.proxy.pid, signal.SIGTERM)

    def configuration(self, hosts):
        hosts = reviewed_hosts(hosts)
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
acl nonpublic dst {NONPUBLIC_DESTINATIONS}
http_access deny !connect
http_access deny !tls_port
http_access deny !allowed
http_access deny nonpublic
http_access allow authenticated
http_access deny all
cache deny all
'''

    def prepare(self, workload=True, stubborn=False, runtime_fixture=False):
        """Finalize actual fixed fixture bytes without spawning any process."""
        if self.prepared is not None:
            if (self.prepared['workload'] != workload or self.prepared['stubborn'] != stubborn
                    or self.prepared['runtime_fixture'] != runtime_fixture):
                raise RuntimeError('prepared fixed fixture variant changed')
            self.verify_prepared()
            return copy.deepcopy(self.prepared)
        if self.proxy is not None:
            raise RuntimeError('retired generation cannot prepare again')
        if workload:
            instrumentation = ("import json,os,stat\nfrom pathlib import Path\n"
                "clean=set(os.environ).issubset({'PATH','HOME','TMPDIR','LC_CTYPE'})\n"
                "clean=clean and os.environ.get('PATH')=='/usr/bin:/bin'\n"
                "clean=clean and os.environ.get('HOME')==os.getcwd() and os.environ.get('TMPDIR')==os.getcwd()\n"
                "clean=clean and os.environ.get('LC_CTYPE','UTF-8') in ('UTF-8','C.UTF-8')\n"
                "stdin_eof=os.read(0,1)==b''\n"
                "stdin_null=stat.S_ISCHR(os.fstat(0).st_mode) and os.fstat(0).st_rdev==os.stat('/dev/null').st_rdev\n"
                "Path('environment.json').write_text(json.dumps({'schema':'company_os.macos_fixed_environment.v1','clean':bool(clean),'stdin_eof':stdin_eof,'stdin_is_null':stdin_null}))\n"
                if runtime_fixture else '')
            self.script.write_text(instrumentation + 'import signal,time\nstopped=False\n'
                                   'def stop(*_):\n global stopped\n stopped=True\n'
                                   f'signal.signal(signal.SIGTERM,{"signal.SIG_IGN" if stubborn else "stop"})\n'
                                   "print('ready',flush=True)\n"
                                   'while not stopped: time.sleep(0.02)\n')
            self.script.chmod(0o600)
            self.profile.write_text(profile(self.stage, native_interpreter(), self.script, self.port))
            self.profile.chmod(0o600)
        paths = {'proxy_sha256': SQUID, 'config_sha256': self.config,
                 'auth_sha256': self.root / 'auth.py', 'hosts_sha256': self.root / 'hosts',
                 'credential_sha256': self.secret, 'interpreter_sha256': native_interpreter(),
                 'launcher_sha256': Path('/usr/bin/sandbox-exec')}
        if workload:
            paths.update(artifact_sha256=self.script, profile_sha256=self.profile)
        self.prepared = {'schema': 'company_os.macos_fixed_session_preparation.v1',
                         'workload': workload, 'stubborn': stubborn, 'hosts': self.hosts,
                         'runtime_fixture': runtime_fixture,
                         'https_port': 443, 'digests': {name: file_digest(path) for name, path in paths.items()}}
        return copy.deepcopy(self.prepared)

    def verify_prepared(self):
        if self.prepared is None:
            raise RuntimeError('fixed fixture is not prepared')
        paths = {'proxy_sha256': SQUID, 'config_sha256': self.config,
                 'auth_sha256': self.root / 'auth.py', 'hosts_sha256': self.root / 'hosts',
                 'credential_sha256': self.secret, 'interpreter_sha256': native_interpreter(),
                 'launcher_sha256': Path('/usr/bin/sandbox-exec')}
        if self.prepared['workload']:
            paths.update(artifact_sha256=self.script, profile_sha256=self.profile)
        if any(file_digest(path) != self.prepared['digests'][name] for name, path in paths.items()):
            raise RuntimeError('prepared fixed fixture bytes changed')

    def start(self, workload=True, stubborn=False):
        if self.proxy is not None:
            raise RuntimeError('retired generation cannot be restarted')
        if self.prepared is None:
            self.prepare(workload, stubborn)
        elif self.prepared['workload'] != workload or self.prepared['stubborn'] != stubborn:
            raise RuntimeError('prepared fixed fixture variant changed')
        self.verify_prepared()
        subprocess.run([str(SQUID), '-k', 'parse', '-f', str(self.config)],
                       capture_output=True, timeout=5, check=True)
        proxy_digest = self.observer.measure_executable(SQUID) if self.observer is not None else None
        self.proxy = subprocess.Popen([str(SQUID), '-N', '-f', str(self.config)],
                                      stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                      close_fds=True,
                                      start_new_session=not self.controller_owned_group)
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
                workload_digest = (self.observer.measure_executable('/usr/bin/sandbox-exec')
                                   if self.observer is not None else None)
                self.workload = subprocess.Popen(
                    ['/usr/bin/sandbox-exec', '-f', str(self.profile),
                     str(native_interpreter()), '-B', str(self.script)], cwd=self.stage,
                    env={'PATH': '/usr/bin:/bin', 'HOME': str(self.stage), 'TMPDIR': str(self.stage)},
                    close_fds=True, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                    start_new_session=not self.controller_owned_group)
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
                self.stop_owned(self.workload)
            self.stop_owned(self.proxy)
        except (OSError, RuntimeError, subprocess.SubprocessError) as error:
            self.error = type(error).__name__
        finally:
            self.terminal.set()

    def revoke(self):
        self.secret.unlink(missing_ok=True)
        self.terminate_proxy()
        if not self.terminal.wait(8):
            raise RuntimeError('revocation terminal deadline exceeded')
        self.close()

    def close(self):
        if self.proxy and self.proxy.poll() is None:
            self.terminate_proxy()
        if self.watcher:
            self.watcher.join(timeout=8)
            if self.watcher.is_alive():
                raise RuntimeError('supervisor did not join')
        else:
            if self.workload:
                self.stop_owned(self.workload)
            if self.proxy:
                self.stop_owned(self.proxy)
        if self.workload and self.workload.stdout:
            self.workload.stdout.close()
        self.secret.unlink(missing_ok=True)
        if self.observer is not None:
            self.observer.close()
        if (self.error or self.proxy and self.proxy.poll() is None
                or self.proxy and not self.controller_owned_group and group_alive(self.proxy.pid)):
            raise RuntimeError('owned session cleanup failed')

    def __enter__(self):
        return self.start()

    def __exit__(self, *_):
        self.close()
