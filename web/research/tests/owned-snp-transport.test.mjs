import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash, generateKeyPairSync, sign } from 'node:crypto';
import { createServer } from 'node:https';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createOwnedSnpCall } from '../comparison/owned-snp-transport.mjs';
import { verifyOwnedSnpAnswerReceipt } from '../comparison/owned-snp-receipt.mjs';

const policy = { measurement: 'ab'.repeat(48), minimum_tcb: '72057594037927936', minimum_launch_tcb: '72057594037927936' };
const input = { messages: [{ role: 'user', content: 'synthetic private text' }], tools: [] };

function certificate(dir, name) {
  const key = join(dir, `${name}.key`), cert = join(dir, `${name}.pem`);
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-keyout', key, '-out', cert, '-days', '1', '-subj', `/CN=${name}`, '-addext', 'subjectAltName=IP:127.0.0.1'], { stdio: 'ignore' });
  return { key: readFileSync(key), cert: readFileSync(cert) };
}

const sha256 = data => createHash('sha256').update(data).digest();
const rawKey = pair => pair.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32).toString('hex');

// The signed layout is written out here, not imported, so a change to the
// wire format in the package fails these tests.
function signAnswer(pair, requestBytes, content, signedAt = 1763500000) {
  const time = Buffer.alloc(8); time.writeBigInt64BE(BigInt(signedAt));
  const statement = Buffer.concat([Buffer.from('owned-snp-answer-v1\0'), sha256(requestBytes), sha256(content), time]);
  return { request_sha256: sha256(requestBytes).toString('hex'), answer_sha256: sha256(content).toString('hex'), signed_at: signedAt, signature: sign(null, statement, pair.privateKey).toString('base64') };
}

// A stand-in guest. `state` lets a test change what it does between calls.
async function startGuest(t) {
  const dir = mkdtempSync(join(tmpdir(), 'owned-snp-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const a = certificate(dir, 'a'), b = certificate(dir, 'b');
  const guestKey = generateKeyPairSync('ed25519');
  const state = { sent: 0, rotate: false, rejectEvidence: false, incomplete: false, challenge: undefined, requests: [], guestKey, sign: (request, content) => signAnswer(guestKey, request, content) };
  const server = createServer(a, (req, res) => {
    let data = ''; req.on('data', chunk => { data += chunk; }); req.on('end', () => {
      if (req.url === '/v1/attestation') { assert.equal(req.headers.authorization, undefined); state.challenge = JSON.parse(data).nonce; if (state.rotate) server.setSecureContext(b); res.end(JSON.stringify({ attestation: 'c3ludGhldGlj', answer_key: rawKey(guestKey) })); return; }
      state.sent++; state.requests.push(data); assert.equal(req.headers.authorization, 'Bearer synthetic-key'); assert.equal(JSON.parse(data).model, 'local-model'); assert.equal(JSON.parse(data).max_tokens, 128);
      const owned_snp_answer = state.sign(data, 'synthetic answer');
      res.end(JSON.stringify({ choices: [{ message: { content: 'synthetic answer' }, finish_reason: state.incomplete ? 'length' : 'stop' }], ...(owned_snp_answer ? { owned_snp_answer } : {}) }));
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { server.closeAllConnections(); server.close(resolve); }));
  const verifyEvidence = async (_bin, req) => {
    assert.equal(req.nonce, state.challenge); assert.match(req.tls_key_sha256, /^[a-f0-9]{64}$/); assert.equal(req.answer_key, rawKey(guestKey)); assert.equal(req.minimum_tcb, policy.minimum_tcb);
    return state.rejectEvidence ? { status: 'unverified' } : { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement };
  };
  const options = { origin: `https://127.0.0.1:${server.address().port}`, ca: [a.cert, b.cert], apiKey: 'synthetic-key', model: 'local-model', policy, maxOutputTokens: 128, verifierPath: '/trusted/verifier' };
  return { state, options, verifyEvidence, call: createOwnedSnpCall({ ...options, verifyEvidence }) };
}

test('owned transport verifies before sending and pins the TLS key', async t => {
  const { state, options, call } = await startGuest(t);
  const result = await call(input); assert.equal(result.content, 'synthetic answer'); assert.equal(result.attestation.scope, 'cpu'); assert.equal(state.sent, 1);
  if (process.env.OWN_SNP_VERIFIER) {
    const actual = createOwnedSnpCall({ ...options, verifierPath: process.env.OWN_SNP_VERIFIER });
    await assert.rejects(actual(input), /verification failed/); assert.equal(state.sent, 1, 'the real verifier must reject synthetic evidence before dispatch');
  }
  state.incomplete = true; await assert.rejects(call(input), /no complete text answer/); assert.equal(state.sent, 2); state.incomplete = false;
  state.rejectEvidence = true; await assert.rejects(call(input), /verification failed/); assert.equal(state.sent, 2);
  state.rejectEvidence = false; state.rotate = true; await assert.rejects(call(input), /Attested TLS key changed/); assert.equal(state.sent, 2, 'a changed TLS key must not receive the prompt');
});

test('owned transport refuses an answer the attested key did not sign', async t => {
  const { state, call } = await startGuest(t);
  const stranger = generateKeyPairSync('ed25519');
  const cases = [
    ['an unsigned answer', () => null, /does not cover this request and answer/],
    ['a signature from a key the quote does not bind', (request, content) => signAnswer(stranger, request, content), /does not match the attested key/],
    ['a signature over a different answer', request => signAnswer(state.guestKey, request, 'a different answer'), /does not cover this request and answer/],
    ['a signature over a different request', (_request, content) => signAnswer(state.guestKey, 'another request', content), /does not cover this request and answer/],
    ['a signature whose time was altered', (request, content) => ({ ...signAnswer(state.guestKey, request, content), signed_at: 1763500001 }), /does not match the attested key/],
  ];
  for (const [name, signer, expected] of cases) {
    state.sign = signer;
    await assert.rejects(call(input), expected, `${name} must be refused`);
  }
});

test('each call signs its own challenge, so one signed answer cannot serve another call', async t => {
  const { state, call } = await startGuest(t);
  const first = await call(input), second = await call(input);
  assert.notEqual(first.receipt.nonce, second.receipt.nonce);
  assert.notEqual(first.receipt.request_sha256, second.receipt.request_sha256, 'identical prompts must still produce distinct signed requests');
  assert.equal(JSON.parse(state.requests[0]).nonce, first.receipt.nonce);
  // Replay the first call's signed answer on a later call.
  const replayed = signAnswer(state.guestKey, state.requests[0], 'synthetic answer');
  state.sign = () => replayed;
  await assert.rejects(call(input), /does not cover this request and answer/);
});

test('a receipt can be re-checked later without the transport', async t => {
  const { state, call } = await startGuest(t);
  const { content, receipt } = await call(input);
  const request = state.requests[0];
  const seen = [];
  const verifyEvidence = async (_bin, req) => { seen.push(req); return { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: req.measurement }; };
  const check = overrides => verifyOwnedSnpAnswerReceipt({ receipt, answer: content, request, policy, verifierPath: '/trusted/verifier', verifyEvidence, ...overrides });

  const verdict = await check({});
  assert.deepEqual(verdict, { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement, answer_key: receipt.answer_key, signed_at: receipt.signed_at });
  assert.deepEqual(seen[0], { attestation: receipt.attestation, nonce: receipt.nonce, tls_key_sha256: receipt.tls_key_sha256, answer_key: receipt.answer_key, measurement: policy.measurement, minimum_tcb: policy.minimum_tcb, minimum_launch_tcb: policy.minimum_launch_tcb }, 'the hardware evidence must be re-checked with the receipt\'s own keys');
  assert.equal((await check({ request: undefined })).status, 'verified', 'the request is optional');

  await assert.rejects(check({ answer: 'synthetic answer.' }), /Answer text does not match/);
  await assert.rejects(check({ request: `${request} ` }), /Request does not match/);
  const stranger = generateKeyPairSync('ed25519');
  await assert.rejects(check({ receipt: { ...receipt, answer_key: rawKey(stranger) } }), /does not match the attested key/);
  await assert.rejects(check({ receipt: { ...receipt, signed_at: receipt.signed_at + 1 } }), /does not match the attested key/);
  await assert.rejects(check({ receipt: { ...receipt, version: 'owned-snp.answer-receipt.v0' } }), /Unsupported answer receipt/);
  // The checker's own policy decides, never the measurement written in the receipt.
  const checked = seen.length;
  await assert.rejects(check({ verifyEvidence: async () => ({ status: 'verified', scope: 'amd-sev-snp-cpu', measurement: 'cd'.repeat(48) }) }), /verification failed/);
  await assert.rejects(check({ verifyEvidence: async () => ({ status: 'unverified' }) }), /verification failed/);
  await assert.rejects(check({ policy: { ...policy, minimum_tcb: 42 } }), /TCB policy/);
  assert.equal(seen.length, checked);
});

test('owned transport requires an explicit secure host and policy', () => {
  const opts = { origin: 'https://example.test', apiKey: 'synthetic-key', model: 'm', maxOutputTokens: 128, verifierPath: '/trusted/verifier', policy };
  assert.throws(() => createOwnedSnpCall({ ...opts, maxOutputTokens: 0 }), /output token bound/);
  assert.throws(() => createOwnedSnpCall({ ...opts, origin: 'http://example.test' }), /HTTPS/);
  assert.throws(() => createOwnedSnpCall({ ...opts, policy: { ...policy, minimum_tcb: 42 } }), /TCB policy/);
  assert.throws(() => createOwnedSnpCall({ ...opts, policy: { ...policy, measurement: '' } }), /TCB policy/);
});
