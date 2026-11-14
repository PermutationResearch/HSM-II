import test from 'node:test';
import assert from 'node:assert/strict';
import { createTinfoilCall } from '../comparison/tinfoil.mjs';

const valid = () => ({
  securityVerified: true, configRepo: 'tinfoilsh/confidential-model-router',
  verifier: { name: '@tinfoilsh/verifier', version: '1.4.0' },
  hpkePublicKey: 'public-key', releaseDigest: 'sha256:example', verifiedAt: '2026-11-14T00:00:00Z',
  steps: Object.fromEntries(['fetchDigest', 'verifyCode', 'verifyEnclave', 'compareMeasurements', 'verifyCertificate'].map(k => [k, { status: 'success' }])),
});
const input = { messages: [{ role: 'user', content: 'synthetic prompt' }], tools: [] };

test('uses the verified client for the request and returns a router-scoped receipt', async () => {
  const events = []; let document = valid();
  const client = {
    async ready() { events.push('verify'); },
    getVerificationDocument() { events.push('receipt'); return document; },
    async fetch(url, request) {
      events.push('send'); assert.equal(url, '/v1/chat/completions');
      assert.equal(JSON.parse(request.body).model, 'llama3-3-70b');
      assert.equal(request.headers.authorization, 'Bearer synthetic-key');
      document = { ...document, releaseDigest: 'sha256:rotated' };
      return { ok: true, async json() { return { choices: [{ message: { content: 'synthetic answer' } }], usage: { total_tokens: 4 } }; } };
    },
  };
  const call = createTinfoilCall({ apiKey: 'synthetic-key', model: 'llama3-3-70b', clientFactory: async () => client });
  const reply = await call(input);
  assert.deepEqual(events, ['verify', 'receipt', 'send', 'receipt']);
  assert.equal(reply.content, 'synthetic answer');
  assert.equal(reply.attestation.scope, 'router');
  assert.equal(reply.attestation.releaseDigest, 'sha256:rotated');
  assert.doesNotMatch(JSON.stringify(reply.attestation), /synthetic-key|public-key/);
});

test('never sends a prompt when verification is missing, fails, or has the wrong binding', async () => {
  for (const change of [
    d => { d.securityVerified = false; },
    d => { d.steps.verifyEnclave.status = 'failed'; },
    d => { delete d.steps.verifyCertificate; },
    d => { d.configRepo = 'another/repository'; },
    d => { d.hpkePublicKey = ''; },
    d => { d.verifier.version = 'other'; },
  ]) {
    const document = valid(); change(document); let sent = false;
    const client = { async ready() {}, getVerificationDocument: () => document, async fetch() { sent = true; } };
    const call = createTinfoilCall({ apiKey: 'key', model: 'model', clientFactory: async () => client });
    await assert.rejects(call(input), /verification did not pass/);
    assert.equal(sent, false);
  }
});

test('rejects unverified rotation, invalid input and provider failures', async () => {
  let document = valid();
  const client = { async ready() {}, getVerificationDocument: () => document, async fetch() {
    document = { ...valid(), securityVerified: false };
    return { ok: true, async json() { return { choices: [{ message: { content: 'answer' } }] }; } };
  } };
  const call = createTinfoilCall({ apiKey: 'key', model: 'model', clientFactory: async () => client });
  await assert.rejects(call(input), /verification did not pass/);
  await assert.rejects(call({ messages: [{ role: 'user', content: 'x' }], tools: [{}] }), /without tools/);
  assert.throws(() => createTinfoilCall({ apiKey: '', model: 'model' }), /API key/);
  assert.throws(() => createTinfoilCall({ apiKey: 'key', model: '../wrong' }), /valid confidential model/);
});
