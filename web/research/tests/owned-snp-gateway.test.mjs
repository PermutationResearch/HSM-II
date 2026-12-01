import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createServer as createHttpServer } from 'node:http';
import { createHash, createPublicKey, verify } from 'node:crypto';
import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createOwnedSnpGateway } from '../comparison/owned-snp-gateway.mjs';
import { createOwnedSnpCall } from '../comparison/owned-snp-transport.mjs';

const policy = { measurement: 'ab'.repeat(48), minimum_tcb: '72057594037927936', minimum_launch_tcb: '72057594037927936' };
const credential = 'synthetic-credential-0123456789abcdef';
const input = { messages: [{ role: 'user', content: 'synthetic private prompt', tool_calls: ['ignored'] }], tools: [] };

test('guest gateway confines inference to allowed models and requires its credential', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'owned-snp-gateway-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const keyPath = join(dir, 'key.pem'), certPath = join(dir, 'cert.pem');
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-keyout', keyPath, '-out', certPath, '-days', '1', '-subj', '/CN=guest', '-addext', 'subjectAltName=IP:127.0.0.1'], { stdio: 'ignore' });
  let received = [], failQuote = false;
  const upstream = createHttpServer((req, res) => { let data = ''; req.on('data', chunk => { data += chunk; }); req.on('end', () => { received.push(JSON.parse(data)); res.end(JSON.stringify({ choices: [{ message: { content: 'synthetic answer' } }] })); }); });
  await new Promise(resolve => upstream.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { upstream.closeAllConnections(); upstream.close(resolve); }));
  const quotedKeys = [];
  const issueQuote = async (_binary, certificate, nonce, answerKey) => { assert.equal(certificate, certPath); assert.match(nonce, /^[a-f0-9]{64}$/); assert.match(answerKey, /^[a-f0-9]{64}$/); quotedKeys.push(answerKey); if (failQuote) throw Error('synthetic unavailable'); return { attestation: Buffer.from('synthetic quote').toString('base64') }; };
  const gateway = createOwnedSnpGateway({ certPath, keyPath, quoteBinary: '/trusted/quote', apiKey: credential, allowedModels: ['local-model'], maxOutputTokens: 128, inferenceOrigin: `http://127.0.0.1:${upstream.address().port}`, issueQuote });
  await new Promise(resolve => gateway.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { gateway.closeAllConnections(); gateway.close(resolve); }));
  const options = { origin: `https://127.0.0.1:${gateway.address().port}`, ca: readFileSync(certPath), model: 'local-model', policy, maxOutputTokens: 128, verifierPath: '/trusted/verifier', verifyEvidence: async () => ({ status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement }) };
  const result = await createOwnedSnpCall({ ...options, apiKey: credential })(input);
  assert.equal(result.content, 'synthetic answer'); assert.deepEqual(received, [{ model: 'local-model', messages: [{ role: 'user', content: 'synthetic private prompt' }], max_tokens: 128, stream: false }]);
  // The gateway signed with the key it had quoted. Checked here with the
  // layout written out, independently of the package's own verifier.
  const { receipt } = result; assert.equal(receipt.answer_key, quotedKeys[0]);
  const sentRequest = JSON.stringify({ model: 'local-model', messages: [{ role: 'user', content: 'synthetic private prompt' }], max_tokens: 128, stream: false, nonce: receipt.nonce });
  const sha256 = data => createHash('sha256').update(data).digest();
  assert.equal(receipt.request_sha256, sha256(sentRequest).toString('hex')); assert.equal(receipt.answer_sha256, sha256('synthetic answer').toString('hex'));
  const time = Buffer.alloc(8); time.writeBigInt64BE(BigInt(receipt.signed_at));
  const statement = Buffer.concat([Buffer.from('owned-snp-answer-v1\0'), sha256(sentRequest), sha256('synthetic answer'), time]);
  const publicKey = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), Buffer.from(receipt.answer_key, 'hex')]), format: 'der', type: 'spki' });
  assert.equal(verify(null, statement, publicKey, Buffer.from(receipt.signature, 'base64')), true, 'the gateway signature must verify under the quoted key');
  assert.ok(Math.abs(receipt.signed_at - Date.now() / 1000) < 60, 'the signed time is the guest clock in seconds');
  await assert.rejects(createOwnedSnpCall({ ...options, apiKey: 'wrong-credential' })(input), /HTTP 401/); assert.equal(received.length, 1);
  await assert.rejects(createOwnedSnpCall({ ...options, apiKey: credential, model: 'other-model' })(input), /HTTP 400/); assert.equal(received.length, 1);
  await assert.rejects(createOwnedSnpCall({ ...options, apiKey: credential, maxOutputTokens: 129 })(input), /HTTP 400/); assert.equal(received.length, 1);
  failQuote = true; await assert.rejects(createOwnedSnpCall({ ...options, apiKey: credential })(input), /HTTP 503/); assert.equal(received.length, 1);
  if (process.env.OWN_SNP_QUOTE) {
    const actual = createOwnedSnpGateway({ certPath, keyPath, quoteBinary: process.env.OWN_SNP_QUOTE, apiKey: credential, allowedModels: ['local-model'], maxOutputTokens: 128, inferenceOrigin: `http://127.0.0.1:${upstream.address().port}` });
    await new Promise(resolve => actual.listen(0, '127.0.0.1', resolve));
    t.after(() => new Promise(resolve => { actual.closeAllConnections(); actual.close(resolve); }));
    await assert.rejects(createOwnedSnpCall({ ...options, origin: `https://127.0.0.1:${actual.address().port}`, apiKey: credential })(input), /HTTP 503/);
    assert.equal(received.length, 1, 'a host without SNP hardware must not receive an inference request');
  }
  // Exercise the actual stdin/stdout Hearth bridge; the verifier is a test
  // fixture, so this checks composition and does not establish hardware trust.
  failQuote = false;
  const verifier = join(dir, 'verifier');
  const verifierReply = measurement => `#!/bin/sh\ncat >/dev/null\nprintf '%s' '${JSON.stringify({ status: 'verified', scope: 'amd-sev-snp-cpu', measurement })}'\n`;
  writeFileSync(verifier, verifierReply(policy.measurement), { mode: 0o700 });
  const bridge = fileURLToPath(new URL('../comparison/owned-snp-hearth.mjs', import.meta.url));
  const runBridge = () => new Promise(resolve => {
    const child = spawn(process.execPath, [bridge], { stdio: ['pipe', 'pipe', 'pipe'] }); let stdout = '';
    child.stdout.on('data', chunk => { stdout += chunk; });
    child.once('exit', code => resolve({ code, stdout }));
    child.stdin.end(JSON.stringify({ config: { ...options, ca: readFileSync(certPath, 'utf8'), apiKey: credential, verifierPath: verifier }, system: 'synthetic system', prompt: 'synthetic éclair 漢'  }));
  });
  const bridged = await runBridge(); assert.equal(bridged.code, 0);
  // Hearth accepts a reply only with exactly these three attestation values.
  const reply = JSON.parse(bridged.stdout); assert.equal(reply.attestation.status, 'verified'); assert.equal(reply.attestation.scope, 'cpu'); assert.equal(reply.attestation.transport, 'encrypted-to-attested-cpu');
  assert.equal(reply.receipt.version, 'owned-snp.answer-receipt.v1'); assert.equal(reply.receipt.answer_key, quotedKeys[0]);
  assert.equal(received.length, 2); assert.equal(received[1].max_tokens, 128); assert.equal(received[1].messages[1].content, 'synthetic éclair 漢');
  writeFileSync(verifier, verifierReply('cd'.repeat(48)), { mode: 0o700 });
  const rejected = await runBridge(); assert.equal(rejected.code, 1); assert.equal(rejected.stdout, '');
  assert.equal(received.length, 2, 'a policy mismatch must not reach inference');
});

test('gateway refuses a remote inference backend and missing authorization scope', () => {
  const base = { certPath: '/local/cert', keyPath: '/local/key', quoteBinary: '/local/quote', apiKey: credential, allowedModels: ['model'], maxOutputTokens: 128, inferenceOrigin: 'http://127.0.0.1:1234' };
  assert.throws(() => createOwnedSnpGateway({ ...base, inferenceOrigin: 'http://example.test' }), /loopback/);
  assert.throws(() => createOwnedSnpGateway({ ...base, maxOutputTokens: 0 }), /output token bound/);
  assert.throws(() => createOwnedSnpGateway({ ...base, allowedModels: [] }), /allowed models/);
  assert.throws(() => createOwnedSnpGateway({ ...base, apiKey: 'short' }), /credential/);
});

test('gateway CLI starts with private credential files and rejects exposed credentials', async t => {
  const dir = mkdtempSync(join(tmpdir(), 'owned-snp-cli-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const key = join(dir, 'key.pem'), cert = join(dir, 'cert.pem'), secret = join(dir, 'credential');
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-keyout', key, '-out', cert, '-days', '1', '-subj', '/CN=guest'], { stdio: 'ignore' });
  writeFileSync(secret, credential, { mode: 0o600 }); chmodSync(key, 0o600);
  const cli = fileURLToPath(new URL('../comparison/owned-snp-gateway-cli.mjs', import.meta.url));
  const env = { PATH: process.env.PATH, OWN_SNP_TLS_KEY_FILE: key, OWN_SNP_TLS_CERT_FILE: cert, OWN_SNP_CREDENTIAL_FILE: secret, OWN_SNP_PORT: '0', OWN_SNP_QUOTE_BINARY: '/trusted/quote', OWN_SNP_ALLOWED_MODELS: 'local-model', OWN_SNP_MAX_OUTPUT_TOKENS: '128', OWN_SNP_INFERENCE_ORIGIN: 'http://127.0.0.1:1234' };
  const child = spawn(process.execPath, [cli], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  t.after(() => { if (child.exitCode === null) child.kill('SIGTERM'); });
  const exited = new Promise(resolve => child.once('exit', (code, signal) => resolve({ code, signal })));
  const listening = new Promise((resolve, reject) => { child.stdout.once('data', chunk => resolve(String(chunk))); child.once('error', reject); child.once('exit', () => reject(Error('gateway exited before listening'))); });
  let timer; try { assert.match(await Promise.race([listening, new Promise((_, reject) => { timer = setTimeout(() => reject(Error('gateway startup timed out')), 5000); })]), /Guest gateway listening on port \d+/); } finally { clearTimeout(timer); }
  child.kill('SIGTERM'); assert.equal((await exited).code, 0);
  chmodSync(secret, 0o644);
  const refused = spawnSync(process.execPath, [cli], { env, encoding: 'utf8', timeout: 2000 });
  assert.equal(refused.status, 1); assert.match(refused.stderr, /must not be accessible/);
  chmodSync(secret, 0o600);
  const relative = spawnSync(process.execPath, [cli], { cwd: dir, env: { ...env, OWN_SNP_CREDENTIAL_FILE: 'credential' }, encoding: 'utf8', timeout: 2000 });
  assert.equal(relative.status, 1); assert.match(relative.stderr, /absolute paths/);
});
