"""Actual policy-bound preparation. Production operations never start execution."""
import copy
import json
import threading
import time
from pathlib import Path

import host_agent as host
from lifecycle import Session
from observer_wire import ObserverError
from owned_observer import OwnedObserver
from proxy_policy import reviewed_hosts
from proxy_proof import SQUID


class RuntimeBridge:
    """One prepared generation, not a grant or general command launcher.

    prepare/reconcile are the production surface and always report disabled.
    Only the separately named integration fixture adapter below can start the
    existing fixed workload. No caller supplies commands, arguments or child env.
    """
    def __init__(self, config_path, session_root, hosts=None, controller_owned_group=False):
        self.config_path = Path(config_path)
        self.config = host.load_config(self.config_path)
        self.scope = host.scope(self.config)
        self.session_root = Path(session_root)
        self.requested_hosts = None if hosts is None else reviewed_hosts(hosts)
        self.controller_owned_group = controller_owned_group
        self.session = self.observer = self.manifest = self.latest_sync = self.active = None
        self.bound_revision = self.bound_digest = None
        self.phase, self.reason = 'disabled', 'not_prepared'
        self.cleanup_error = False
        self.lock = threading.RLock()

    def snapshot(self):
        pins = (None if self.manifest is None else
                {key: self.manifest['digests'][key] for key in ('artifact_sha256', 'profile_sha256', 'proxy_sha256')})
        return {'schema': 'company_os.macos_runtime_preparation.v1', 'scope': dict(self.scope),
                'phase': self.phase, 'reason': self.reason, 'pins': pins,
                'config_sha256': None if self.manifest is None else self.manifest['digests']['config_sha256'],
                'policy_revision_id': self.bound_revision, 'policy_sha256': self.bound_digest,
                'observer_id': None if self.observer is None else self.observer.observer_id,
                'execution_enabled': False, 'runtimeIntegration': 'blocked', 'activationAvailable': False}

    def prepare(self):
        with self.lock:
            if self.phase == 'retired' or self.phase == 'failed':
                return self.snapshot()
            if self.manifest is not None:
                self.session.verify_prepared()
                return self.snapshot()
            host.require(self.session is None, 'preparation_attempt_already_used')
            fetched = host.fetch_policy_snapshot(self.config_path)
            policy = fetched['policy']
            host.require(policy is not None, 'desired_policy_missing')
            hosts = reviewed_hosts(policy['allowed_https_hosts'])
            host.require(self.requested_hosts is None or self.requested_hosts == hosts, 'desired_hosts_mismatch')
            journal = self.config.get('observer_journal_path')
            host.require(isinstance(journal, str), 'observer_binding_required')
            self.observer = OwnedObserver(journal, self.scope)
            try:
                self.session = Session(self.session_root, hosts=hosts, observer=self.observer,
                                       controller_owned_group=self.controller_owned_group)
                self.manifest = self.session.prepare(runtime_fixture=True)
                expected = {'artifact_path': self.session.script, 'profile_path': self.session.profile,
                            'proxy_path': SQUID}
                host.require(all(self.config[key] is not None and Path(self.config[key]).resolve() == path.resolve()
                                 for key, path in expected.items()), 'prepared_artifact_binding_mismatch')
                self.phase, self.reason = 'prepared', 'awaiting_matching_policy'
                return self.snapshot()
            except BaseException:
                if self.session is not None:
                    self.session.close()
                else:
                    self.observer.close()
                self.phase, self.reason = 'failed', 'preparation_failed'
                raise

    def _retire(self, reason):
        if self.phase in ('retired', 'failed'):
            return
        self.phase, self.reason = 'retiring', reason
        if self.active is not None:
            self.active.stop.set()
        try:
            if self.session is not None:
                if self.session.proxy is not None and self.session.watcher is not None:
                    self.session.revoke()
                else:
                    self.session.close()
            self.phase = 'retired'
        except (OSError, RuntimeError, host.AgentError, ObserverError):
            self.cleanup_error = True
            self.phase, self.reason = 'failed', 'cleanup_failed'

    def _reject(self, reason):
        if self.bound_revision is not None or self.active is not None:
            self._retire(reason)
        else:
            self.phase, self.reason = 'prepared', reason
        return self.snapshot()

    def reconcile(self):
        """Fresh authenticated sync and actual pins; never starts any process."""
        with self.lock:
            if self.phase in ('retired', 'failed'):
                return self.snapshot()
            host.require(self.manifest is not None, 'runtime_preparation_required')
            if self.active is not None:
                if self.session.proxy.poll() is not None:
                    return self._reject('proxy_lost')
                if self.session.workload.poll() is not None:
                    return self._reject('workspace_leader_lost')
                failure = self.observer.health()
                if failure is not None:
                    return self._reject('observer_source_failed')
            try:
                self.session.verify_prepared()
                synchronized = host.checked_sync(self.config_path, timeout_seconds=3)
            except (OSError, RuntimeError, host.AgentError, ObserverError) as error:
                refused = (isinstance(error, host.HttpFailure) and error.status in (401, 403)
                           or isinstance(error, host.AgentError) and str(error) in
                           ('host_authorization_refused', 'host_http_401', 'host_http_403'))
                return self._reject('host_authorization_refused' if refused else 'policy_sync_failed')
            self.latest_sync = synchronized
            policy = synchronized['policy']
            if policy is None:
                return self._reject('desired_policy_missing')
            if self.bound_revision is not None and policy['revision_id'] != self.bound_revision:
                return self._reject('policy_revision_changed')
            if (synchronized['scope'] != self.scope or policy['scope'] != self.scope
                    or synchronized['credential_id'] != self.config['credential_id']):
                return self._reject('policy_scope_mismatch')
            if reviewed_hosts(policy['allowed_https_hosts']) != self.session.hosts or policy['https_port'] != 443:
                return self._reject('desired_hosts_mismatch')
            actual = self.snapshot()['pins']
            if synchronized['pins'] != actual or policy['pins'] != actual:
                return self._reject('actual_pins_mismatch')
            if synchronized['result']['syncStatus'] != 'reported' or synchronized['result']['pending']:
                return self._reject('policy_not_reported')
            if not 0 <= time.monotonic() - synchronized['fetched_at_monotonic'] <= 15:
                return self._reject('policy_sync_stale')
            if self.bound_digest is not None and synchronized['policy_sha256'] != self.bound_digest:
                return self._reject('policy_digest_changed')
            self.bound_revision, self.bound_digest = policy['revision_id'], synchronized['policy_sha256']
            self.phase, self.reason = ('fixture_running' if self.active is not None else 'prepared_matching'), None
            return self.snapshot()

    def report_once(self):
        """Drain metadata after retirement when auth remains valid; never restarts."""
        with self.lock:
            return host.checked_sync(self.config_path, timeout_seconds=3)

    def close(self):
        if self.active is not None:
            self.active.close()
        else:
            with self.lock:
                self._retire('operator_stop')


class ActiveFixture:
    """Awaitable, fixed integration-only supervisor; no admission authority."""
    def __init__(self, bridge, poll_seconds):
        self.bridge = bridge
        self.stop = threading.Event()
        self.terminal = threading.Event()
        self.poll_seconds = poll_seconds
        self.worker = None

    @property
    def reason(self):
        return self.bridge.reason

    def _watch(self):
        try:
            while not self.stop.wait(self.poll_seconds):
                if self.bridge.reconcile()['phase'] in ('retired', 'failed'):
                    break
        except BaseException:
            with self.bridge.lock:
                self.bridge._retire('coordinator_failed')
        finally:
            self.terminal.set()

    def wait(self, timeout=15):
        host.require(self.terminal.wait(timeout), 'fixed_fixture_stop_timeout')
        self.worker.join(timeout=1)
        host.require(not self.worker.is_alive() and not self.bridge.cleanup_error, 'fixed_fixture_cleanup_failed')
        return self.bridge.snapshot()

    def close(self):
        self.stop.set()
        with self.bridge.lock:
            self.bridge._retire('operator_stop')
        if self.worker is not None and self.worker is not threading.current_thread():
            self.worker.join(timeout=5)
            host.require(not self.worker.is_alive(), 'fixed_fixture_worker_not_joined')
        host.require(not self.bridge.cleanup_error, 'fixed_fixture_cleanup_failed')
        self.terminal.set()


def start_fixed_fixture(bridge, poll_seconds=0.2):
    """Only trusted integration callers use this separate fixed recipe adapter."""
    host.require(type(poll_seconds) in (int, float) and 0.1 <= poll_seconds <= 5, 'invalid_fixture_poll')
    with bridge.lock:
        host.require(bridge.active is None and bridge.phase not in ('retired', 'failed'), 'fixed_generation_retired')
        host.require(bridge.reconcile()['phase'] == 'prepared_matching', 'matching_policy_required')
        bridge.session.verify_prepared()
        active = ActiveFixture(bridge, poll_seconds)
        bridge.active = active
        try:
            bridge.session.start()
            bridge.phase, bridge.reason = 'fixture_running', None
            active.worker = threading.Thread(target=active._watch, name='mac-pilot-fixed-runtime-coordinator')
            active.worker.start()
            return active
        except BaseException:
            bridge._retire('fixture_start_failed')
            raise


def make_fixed_bridge(base_config_path, root, hosts=None, controller_owned_group=False):
    """Private integration config copy; never rewrites the trusted base binding."""
    root = host.private_directory(root)
    config = copy.deepcopy(host.load_config(base_config_path))
    state = root / 'host-state'
    state.mkdir(mode=0o700)
    session = root / 'session'
    config.update(artifact_path=str(session / 'stage/workload.py'), profile_path=str(session / 'profile.sb'),
                  proxy_path=str(SQUID.resolve()), state_dir=str(state),
                  observer_journal_path=str(root / 'observer.jsonl'))
    path = root / 'host-config.json'
    host.require(not path.exists(), 'fixed_fixture_binding_exists')
    host.atomic_json(path, config)
    return RuntimeBridge(path, session, hosts, controller_owned_group=controller_owned_group)


def child_environment_clean(bridge):
    path = bridge.session.stage / 'environment.json'
    try:
        value = json.loads(path.read_bytes())
    except (OSError, UnicodeError, json.JSONDecodeError):
        return False
    return value == {'schema': 'company_os.macos_fixed_environment.v1', 'clean': True,
                     'stdin_eof': True, 'stdin_is_null': True}
