import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createServer } from 'node:https';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createOwnedSnpCall } from '../comparison/owned-snp-transport.mjs';

const policy = { measurement: 'ab'.repeat(48), minimum_tcb: '72057594037927936', minimum_launch_tcb: '72057594037927936' };
const input = { messages: [{ role: 'user', content: 'synthetic private text' }], tools: [] };

function certificate(dir, name) {
  const key = join(dir, `${name}.key`), cert = join(dir, `${name}.pem`);
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-keyout', key, '-out', cert, '-days', '1', '-subj', `/CN=${name}`, '-addext', 'subjectAltName=IP:127.0.0.1'], { stdio: 'ignore' });
  return { key: readFileSync(key), cert: readFileSync(cert) };
}

test('owned transport verifies before sending and pins the TLS key', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'owned-snp-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const a = certificate(dir, 'a'), b = certificate(dir, 'b'); let sent = 0, rotate = false, rejectEvidence = false, incomplete = false, challenge;
  const server = createServer(a, (req, res) => {
    let data = ''; req.on('data', chunk => { data += chunk; }); req.on('end', () => {
      if (req.url === '/v1/attestation') { assert.equal(req.headers.authorization, undefined); challenge = JSON.parse(data).nonce; if (rotate) server.setSecureContext(b); res.end(JSON.stringify({ attestation: 'c3ludGhldGlj' })); return; }
      sent++; assert.equal(req.headers.authorization, 'Bearer synthetic-key'); assert.equal(JSON.parse(data).model, 'local-model'); assert.equal(JSON.parse(data).max_tokens, 128); res.end(JSON.stringify({ choices: [{ message: { content: 'synthetic answer' }, finish_reason: incomplete ? 'length' : 'stop' }] }));
    });
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { server.closeAllConnections(); server.close(resolve); }));
  const verifyEvidence = async (_bin, req) => {
    assert.equal(req.nonce, challenge); assert.match(req.tls_key_sha256, /^[a-f0-9]{64}$/); assert.equal(req.minimum_tcb, policy.minimum_tcb);
    return rejectEvidence ? { status: 'unverified' } : { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement };
  };
  const call = createOwnedSnpCall({ origin: `https://127.0.0.1:${server.address().port}`, ca: [a.cert, b.cert], apiKey: 'synthetic-key', model: 'local-model', policy, maxOutputTokens: 128, verifierPath: '/trusted/verifier', verifyEvidence });
  const result = await call(input); assert.equal(result.content, 'synthetic answer'); assert.equal(result.attestation.scope, 'cpu'); assert.equal(sent, 1);
  if (process.env.OWN_SNP_VERIFIER) {
    const actual = createOwnedSnpCall({ origin: `https://127.0.0.1:${server.address().port}`, ca: [a.cert, b.cert], apiKey: 'synthetic-key', model: 'local-model', policy, maxOutputTokens: 128, verifierPath: process.env.OWN_SNP_VERIFIER });
    await assert.rejects(actual(input), /verification failed/); assert.equal(sent, 1, 'the real verifier must reject synthetic evidence before dispatch');
  }
  incomplete = true; await assert.rejects(call(input), /no complete text answer/); assert.equal(sent, 2); incomplete = false;
  rejectEvidence = true; await assert.rejects(call(input), /verification failed/); assert.equal(sent, 2);
  rejectEvidence = false; rotate = true; await assert.rejects(call(input), /Attested TLS key changed/); assert.equal(sent, 2, 'a changed TLS key must not receive the prompt');
});

test('owned transport requires an explicit secure host and policy', () => {
  const opts = { origin: 'https://example.test', apiKey: 'synthetic-key', model: 'm', maxOutputTokens: 128, verifierPath: '/trusted/verifier', policy };
  assert.throws(() => createOwnedSnpCall({ ...opts, maxOutputTokens: 0 }), /output token bound/);
  assert.throws(() => createOwnedSnpCall({ ...opts, origin: 'http://example.test' }), /HTTPS/);
  assert.throws(() => createOwnedSnpCall({ ...opts, policy: { ...policy, minimum_tcb: 42 } }), /TCB policy/);
  assert.throws(() => createOwnedSnpCall({ ...opts, policy: { ...policy, measurement: '' } }), /TCB policy/);
});
