import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { projectWorkspaceReadiness, workspaceReadinessView } from '../app/lib/workspace-readiness.ts';
import { collectWorkspaceReadiness, inspectLauncherLock, inspectStartupLog } from '../../../scripts/company-os-readiness.mjs';

const checkedAt = '2026-10-09T12:00:00Z';
const evidence = { source: 'scenario_provider_result', observedAt: checkedAt };
const ids = ['service_health', 'company_login', 'selected_company', 'provider_account', 'model_access', 'worker_credentials'];
const baseline = () => ({ checkedAt, observations: Object.fromEntries(ids.map((id) => [id, { status: 'verified', message: 'Verified live observation', evidence }])) });
const healthy = async (url) => ({ ok: true, status: 200, body: url.pathname === '/api/company/health' ? { probe_ok: true, postgres_ok: true } : {} });
function assertBlocked(snapshot, id, detail) {
  const view = workspaceReadinessView(snapshot);
  assert.equal(snapshot.ready, false, 'Runtime must not admit work when a required check fails');
  assert.equal(view.canStartWork, false, 'Displayed action availability must agree with runtime');
  assert.equal(view.title, 'Needs attention');
  if (id) assert.equal(view.rows.find((row) => row.id === id).result, 'Failed');
  if (detail) assert.match(view.rows.find((row) => row.id === id).detail, detail);
}

test('wrong-account login blocks work even when login and services succeeded', () => {
  const snapshot = projectWorkspaceReadiness({ ...baseline(), provider: { expectedAccount: 'paid@example.com', actualAccount: 'free@example.com', modelOutcome: 'reply', evidence } });
  assert.equal(snapshot.runtimeReady, true);
  assertBlocked(snapshot, 'provider_account', /different account/);
});
test('exhausted quota is separate from verified provider identity', () => {
  const snapshot = projectWorkspaceReadiness({ ...baseline(), provider: { expectedAccount: 'paid@example.com', actualAccount: 'paid@example.com', modelOutcome: 'quota_exhausted', evidence } });
  assert.equal(snapshot.checks.find((check) => check.id === 'provider_account').status, 'verified');
  assertBlocked(snapshot, 'model_access', /exhausted/);
});
test('unsupported subscription model is an actionable model failure', () => {
  assertBlocked(projectWorkspaceReadiness({ ...baseline(), provider: { expectedAccount: 'paid@example.com', actualAccount: 'paid@example.com', modelOutcome: 'unsupported', evidence } }), 'model_access', /unsupported/);
});
test('login process success without a model reply does not verify model access', () => {
  const input = baseline();
  input.observations.model_access = { status: 'verified', message: 'Login exited successfully' };
  const snapshot = projectWorkspaceReadiness(input);
  assert.equal(snapshot.checks.find((check) => check.id === 'model_access').status, 'unknown');
  assert.equal(workspaceReadinessView(snapshot).canStartWork, false);
});
test('stale observation expires rather than presenting ready', () => {
  const input = baseline();
  input.observations.worker_credentials.evidence = { source: 'worker_probe', observedAt: '2026-10-09T11:00:00Z' };
  assert.equal(projectWorkspaceReadiness(input).ready, false);
});
test('disconnected API reports failure even if the console remains visible', async () => {
  const snapshot = await collectWorkspaceReadiness({ env: { HSM_COMPANY_OS_AUTH_HOME: '/does-not-exist' }, checkedAt, fetchProbe: async (url) => url.pathname === '/api/company/health' ? { ok: false, status: 0 } : healthy(url) });
  assertBlocked(snapshot, 'service_health', /API\/database unavailable/);
  assert.equal(snapshot.runtimeReady, false);
});
test('renderer restart transitions service health after an awaited probe, without claiming login/chat', async () => {
  const env = { HSM_COMPANY_OS_AUTH_HOME: '/does-not-exist' };
  const down = await collectWorkspaceReadiness({ env, checkedAt, fetchProbe: async (url) => url.pathname === '/api/agent-chat-runtime' ? { ok: false, status: 0 } : healthy(url) });
  assertBlocked(down, 'service_health', /console unavailable/);
  const up = await collectWorkspaceReadiness({ env, checkedAt, fetchProbe: healthy });
  assert.equal(up.runtimeReady, true);
  assert.equal(workspaceReadinessView(up).services, 'Services available');
  assert.equal(up.ready, false, 'Restart recovery cannot manufacture provider/worker evidence');
});
test('stale launcher lock reveals owner and blocks runtime without removing it', async () => {
  const dir = await mkdtemp(resolve(tmpdir(), 'company-readiness-lock-'));
  try {
    const path = resolve(dir, 'launcher.lock');
    await mkdir(path);
    // POSIX PID exceeds supported process id range, deterministic ESRCH.
    await writeFile(resolve(path, 'owner.pid'), '99999999\n');
    const lock = await inspectLauncherLock(path);
    assert.equal(lock.ownerAlive, false);
    assert.equal(lock.ownerPid, 99999999);
    assert.equal(lock.permittedAction, 'inspect');
    const snapshot = projectWorkspaceReadiness({ ...baseline(), recovery: [lock] });
    assertBlocked(snapshot);
    assert.equal(snapshot.runtimeReady, false);
    assert.match(workspaceReadinessView(snapshot).recovery[0].message, /Stale/);
    assert.equal((await inspectLauncherLock(path)).ownerPid, 99999999, 'Readiness must leave lock ownership intact');
  } finally { await rm(dir, { recursive: true }); }
});
test('missing migration source is tied to a startup trace without leaking log contents', async () => {
  const dir = await mkdtemp(resolve(tmpdir(), 'company-readiness-migration-'));
  try {
    const path = resolve(dir, 'start.log');
    await writeFile(path, 'private-bearer-token migration missing 20261001101000__operator_notice_targets.sql\n');
    const diagnostic = await inspectStartupLog(path, dir);
    assert.equal(diagnostic.status, 'failed');
    assert.equal(diagnostic.traceRef, path);
    assertBlocked(projectWorkspaceReadiness({ ...baseline(), recovery: [diagnostic] }));
    assert.doesNotMatch(JSON.stringify(diagnostic), /private-bearer/);
    await mkdir(resolve(dir, 'migrations'));
    await writeFile(resolve(dir, 'migrations', '20261001101000__operator_notice_targets.sql'), '-- source');
    assert.equal((await inspectStartupLog(path, dir)).status, 'unknown', 'Restored source is not proof startup succeeded');
  } finally { await rm(dir, { recursive: true }); }
});
test('healthy unauthenticated local services keep account, model and worker checks unknown', async () => {
  const snapshot = await collectWorkspaceReadiness({ env: { HSM_COMPANY_OS_AUTH_HOME: '/does-not-exist' }, checkedAt, fetchProbe: healthy });
  assert.equal(snapshot.runtimeReady, true);
  assert.equal(snapshot.ready, false);
  assert.deepEqual(snapshot.checks.slice(1).map((check) => check.status), Array(5).fill('unknown'));
});
test('scoped company read rejection is visible without echoing the credential', async () => {
  const token = 'secret-that-must-not-be-output';
  const snapshot = await collectWorkspaceReadiness({ checkedAt, env: { HSM_COMPANY_OS_AUTH_HOME: '/does-not-exist', HSM_COMPANY_API_TOKEN: token, HSM_COMPANY_ID: '00000000-0000-0000-0000-000000000001' }, fetchProbe: async (url) => url.pathname.includes('/setup-readiness') ? { ok: false, status: 401 } : healthy(url) });
  assertBlocked(snapshot, 'company_login', /rejected/);
  assert.doesNotMatch(JSON.stringify(snapshot), /secret-that/);
});
