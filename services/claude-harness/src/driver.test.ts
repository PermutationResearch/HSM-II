import assert from 'node:assert/strict';
import test from 'node:test';

import { resolveHarnessDriver } from './driver.js';

test('a request without a driver runs Claude Code', () => {
  assert.deepEqual(resolveHarnessDriver(undefined, {}), { ok: true, driver: 'claude' });
  assert.deepEqual(resolveHarnessDriver(undefined, { HSM_HARNESS_DRIVER: '' }), {
    ok: true,
    driver: 'claude',
  });
});

test('claude and claude_cli both select Claude Code', () => {
  assert.deepEqual(resolveHarnessDriver('claude', {}), { ok: true, driver: 'claude' });
  assert.deepEqual(resolveHarnessDriver(' Claude_CLI ', {}), { ok: true, driver: 'claude' });
});

test('the retired company driver is refused with 410, from the request or the environment', () => {
  const fromRequest = resolveHarnessDriver('company', {});
  assert.equal(fromRequest.ok, false, 'driver=company must not run');
  assert.equal(!fromRequest.ok && fromRequest.status, 410);
  assert.match(!fromRequest.ok ? fromRequest.error : '', /retired[^]*execute-worker[^]*vendor_cli/);

  const fromEnv = resolveHarnessDriver(undefined, { HSM_HARNESS_DRIVER: 'company' });
  assert.equal(!fromEnv.ok && fromEnv.status, 410, 'a stale HSM_HARNESS_DRIVER=company must fail loudly');
});

test('an explicit claude driver wins over a stale environment default', () => {
  assert.deepEqual(resolveHarnessDriver('claude', { HSM_HARNESS_DRIVER: 'company' }), {
    ok: true,
    driver: 'claude',
  });
});

test('an unknown driver is a 400, not a fallback', () => {
  const unknown = resolveHarnessDriver('codex', {});
  assert.equal(!unknown.ok && unknown.status, 400);
  assert.match(!unknown.ok ? unknown.error : '', /unknown claude-harness driver "codex"/);
});
