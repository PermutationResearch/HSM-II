import assert from 'node:assert/strict';
import { test } from 'node:test';
import { boundedResponse } from './http.mjs';
import { startWorker } from './index.mjs';

test('request deadline covers a response whose body never completes', async () => {
  const fetchImpl = async (_url, init) => ({ text: () => new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => reject(init.signal.reason), { once: true });
  }) });
  await assert.rejects(boundedResponse(fetchImpl, 'http://fixture', {}, 10), /deadline exceeded/);
});

test('worker stop aborts and joins an in-flight request', async () => {
  let entered;
  const started = new Promise((resolve) => { entered = resolve; });
  let exited = false;
  const fetchImpl = async (_url, init) => new Promise((_resolve, reject) => {
    init.signal.addEventListener('abort', () => { exited = true; reject(init.signal.reason); }, { once: true });
    entered();
  });
  const stop = startWorker({ consoleUrl: 'http://fixture', bearerToken: 'fixture', principalToken: 'fixture', workerId: 'fixture', requestTimeoutMs: 30000, pollMs: 30000, bindings: [{ companyId: 'fixture', platform: 'slack' }] }, fetchImpl);
  await started;
  await stop();
  assert.equal(exited, true, 'stop must await cancellation of owned requests');
});
