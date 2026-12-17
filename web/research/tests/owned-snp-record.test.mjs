import test from 'node:test';
import assert from 'node:assert/strict';
import { execFile, execFileSync } from 'node:child_process';
import { createHash, createPublicKey, generateKeyPairSync, randomBytes, verify } from 'node:crypto';
import { createServer as createHttpServer } from 'node:http';
import { createServer as createHttpsServer } from 'node:https';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createOwnedSnpGateway } from '../comparison/owned-snp-gateway.mjs';
import { createOwnedSnpCall } from '../comparison/owned-snp-transport.mjs';
import { createOwnedSnpKeyRecord, publishOwnedSnpKeyRecord, recordDigest, recordMemo, verifyAnswerWithKeyRecord, verifyPublishedOwnedSnpKeyRecord } from '../comparison/owned-snp-record.mjs';
import { MEMO_PROGRAM, base58Decode, base58Encode, buildMemoTransaction, createSolanaRpc, readMemoTransaction, solanaSigner } from '../comparison/solana-memo.mjs';

const policy = { measurement: 'ab'.repeat(48), minimum_tcb: '72057594037927936', minimum_launch_tcb: '72057594037927936' };
const credential = 'synthetic-credential-0123456789abcdef';
const accept = async (_bin, request) => ({ status: 'verified', scope: 'amd-sev-snp-cpu', measurement: request.measurement });

// A throwaway fee payer that exists only in this process.
function payer() {
  const pair = generateKeyPairSync('ed25519');
  return solanaSigner(Buffer.concat([pair.privateKey.export({ type: 'pkcs8', format: 'der' }).subarray(-32), pair.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32)]));
}

// Solana's transaction layout, read with code that shares nothing with the
// builder under test: counts are compact-u16, keys and the blockhash 32 bytes.
function parseTransaction(base64) {
  const bytes = Buffer.from(base64, 'base64'); let at = 0;
  const take = n => { assert.ok(at + n <= bytes.length, 'transaction is truncated'); const part = bytes.subarray(at, at + n); at += n; return part; };
  const count = () => { let value = 0, shift = 0; for (;;) { const byte = take(1)[0]; value |= (byte & 0x7f) << shift; if (!(byte & 0x80)) return value; shift += 7; } };
  const signatures = Array.from({ length: count() }, () => take(64));
  const messageStart = at;
  const [required, readonlySigned, readonlyUnsigned] = take(3);
  const accountKeys = Array.from({ length: count() }, () => take(32));
  const recentBlockhash = take(32);
  const instructions = Array.from({ length: count() }, () => ({ programIdIndex: take(1)[0], accounts: [...take(count())], data: take(count()) }));
  assert.equal(at, bytes.length, 'transaction has trailing bytes');
  return { signatures, header: { required, readonlySigned, readonlyUnsigned }, accountKeys, recentBlockhash, instructions, message: bytes.subarray(messageStart) };
}

// A stand-in ledger that behaves like the RPC methods used: it accepts a
// transaction only with a valid fee-payer signature and a blockhash it issued
// no more than 150 blocks ago, and reports finalized transactions in the JSON
// shape devnet returned on 2026-11-19. Its clock starts at the real time,
// because the gateway signs answers with the real clock.
function fakeChain() {
  const start = Math.floor(Date.now() / 1000);
  const state = { height: 1000, start, time: start, issued: new Map(), ledger: new Map(), sent: [] };
  state.advance = (blocks = 1) => { state.height += blocks; state.time += blocks; };
  state.rpc = async (method, [first, options] = []) => {
    if (method === 'getLatestBlockhash') { const blockhash = base58Encode(randomBytes(32)); state.issued.set(blockhash, state.height); return { context: { slot: state.height }, value: { blockhash, lastValidBlockHeight: state.height + 150 } }; }
    if (method === 'sendTransaction') {
      assert.equal(options.encoding, 'base64');
      const tx = parseTransaction(first), blockhash = base58Encode(tx.recentBlockhash);
      assert.equal(tx.signatures.length, tx.header.required);
      const key = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), tx.accountKeys[0]]), format: 'der', type: 'spki' });
      if (!verify(null, tx.message, key, tx.signatures[0])) throw Error('Solana RPC sendTransaction failed: Transaction signature verification failure');
      if (!state.issued.has(blockhash) || state.height - state.issued.get(blockhash) > 150) throw Error('Solana RPC sendTransaction failed: Blockhash not found');
      state.advance(); state.sent.push(tx);
      const signature = base58Encode(tx.signatures[0]);
      state.ledger.set(signature, { blockTime: state.time, slot: state.height, meta: { err: null, fee: 5000 }, version: 'legacy', transaction: { signatures: [signature], message: { header: { numRequiredSignatures: tx.header.required, numReadonlySignedAccounts: tx.header.readonlySigned, numReadonlyUnsignedAccounts: tx.header.readonlyUnsigned }, accountKeys: tx.accountKeys.map(base58Encode), recentBlockhash: blockhash, instructions: tx.instructions.map(i => ({ programIdIndex: i.programIdIndex, accounts: i.accounts, data: base58Encode(i.data), stackHeight: 1 })) } } });
      return signature;
    }
    if (method === 'getTransaction') { assert.equal(options.commitment, 'finalized'); return structuredClone(state.ledger.get(first) ?? null); }
    throw Error(`unexpected RPC method ${method}`);
  };
  return state;
}

async function startGuest(t) {
  const dir = mkdtempSync(join(tmpdir(), 'owned-snp-record-')); t.after(() => rmSync(dir, { recursive: true, force: true }));
  const keyPath = join(dir, 'key.pem'), certPath = join(dir, 'cert.pem');
  execFileSync('openssl', ['req', '-x509', '-newkey', 'ec', '-pkeyopt', 'ec_paramgen_curve:P-256', '-nodes', '-keyout', keyPath, '-out', certPath, '-days', '1', '-subj', '/CN=guest', '-addext', 'subjectAltName=IP:127.0.0.1'], { stdio: 'ignore' });
  const upstream = createHttpServer((req, res) => { req.resume(); req.on('end', () => res.end(JSON.stringify({ choices: [{ message: { content: 'synthetic answer' }, finish_reason: 'stop' }] }))); });
  await new Promise(resolve => upstream.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { upstream.closeAllConnections(); upstream.close(resolve); }));
  const quoted = [];
  const gateway = createOwnedSnpGateway({ certPath, keyPath, quoteBinary: '/trusted/quote', apiKey: credential, allowedModels: ['local-model'], maxOutputTokens: 128, inferenceOrigin: `http://127.0.0.1:${upstream.address().port}`, issueQuote: async (_binary, _cert, nonce) => { quoted.push(nonce); return { attestation: Buffer.from(`synthetic quote over ${nonce}`).toString('base64') }; } });
  await new Promise(resolve => gateway.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { gateway.closeAllConnections(); gateway.close(resolve); }));
  const guest = { origin: `https://127.0.0.1:${gateway.address().port}`, ca: readFileSync(certPath) };
  return { guest, quoted, dir, certPath, keyPath, call: createOwnedSnpCall({ ...guest, apiKey: credential, model: 'local-model', policy, maxOutputTokens: 128, verifierPath: '/trusted/verifier', verifyEvidence: accept }) };
}

// Publish one record on a fresh fake chain and return everything a reader needs.
async function published(t) {
  const chain = fakeChain(), { guest, quoted, call } = await startGuest(t);
  const now = () => chain.time * 1000;
  const record = await createOwnedSnpKeyRecord({ ...guest, policy, verifierPath: '/trusted/verifier', verifyEvidence: accept, rpc: chain.rpc, validitySeconds: 3600, now });
  const { signature } = await publishOwnedSnpKeyRecord({ record, payer: payer(), rpc: chain.rpc });
  const read = overrides => verifyPublishedOwnedSnpKeyRecord({ signature, record, policy, verifierPath: '/trusted/verifier', verifyEvidence: accept, rpc: chain.rpc, maxValiditySeconds: 86400, now, ...overrides });
  return { chain, record, signature, read, call, quoted, now };
}

test('base58 matches known vectors and round-trips keys', () => {
  assert.equal(base58Encode(Buffer.from('Hello World!')), '2NEpo7TZRRrLZSi2U');
  assert.equal(base58Encode(Buffer.from('0000287fb4cd', 'hex')), '11233QC4');
  assert.equal(base58Encode(Buffer.alloc(32)), '1'.repeat(32), 'the all-zero key is the System Program address');
  assert.deepEqual(base58Decode('11233QC4'), Buffer.from('0000287fb4cd', 'hex'));
  const key = randomBytes(32); assert.deepEqual(base58Decode(base58Encode(key)), key);
  assert.equal(base58Decode(MEMO_PROGRAM).length, 32);
  assert.throws(() => base58Decode('0OIl'), /Invalid base58/);
});

test('a memo transaction has Solana\'s layout and a valid fee-payer signature', async () => {
  const signer = payer(), blockhash = base58Encode(randomBytes(32)), memo = 'synthetic mémo 漢';
  const built = buildMemoTransaction({ payer: signer, recentBlockhash: blockhash, memo });
  const tx = parseTransaction(built.transaction);
  assert.deepEqual(tx.header, { required: 1, readonlySigned: 0, readonlyUnsigned: 1 });
  assert.deepEqual(tx.accountKeys.map(base58Encode), [signer.address, MEMO_PROGRAM]);
  assert.equal(base58Encode(tx.recentBlockhash), blockhash);
  assert.deepEqual(tx.instructions, [{ programIdIndex: 1, accounts: [0], data: Buffer.from(memo, 'utf8') }]);
  assert.equal(base58Encode(tx.signatures[0]), built.signature, 'the transaction id is the fee payer\'s signature');
  const key = createPublicKey({ key: Buffer.concat([Buffer.from('302a300506032b6570032100', 'hex'), tx.accountKeys[0]]), format: 'der', type: 'spki' });
  assert.equal(verify(null, tx.message, key, tx.signatures[0]), true);
  assert.throws(() => buildMemoTransaction({ payer: signer, recentBlockhash: blockhash, memo: 'x'.repeat(1200) }), /too long/);
  assert.throws(() => buildMemoTransaction({ payer: signer, recentBlockhash: blockhash, memo: '' }), /memo is required/);
  assert.throws(() => buildMemoTransaction({ payer: signer, recentBlockhash: 'abc', memo }), /32 bytes/);
  assert.throws(() => solanaSigner(Buffer.concat([randomBytes(32), randomBytes(32)])), /halves do not match/);
  // Opt in to ask a real validator, read-only: SOLANA_RPC_ORACLE=https://api.devnet.solana.com
  if (process.env.SOLANA_RPC_ORACLE) {
    const rpc = createSolanaRpc(process.env.SOLANA_RPC_ORACLE);
    const live = buildMemoTransaction({ payer: signer, recentBlockhash: (await rpc('getLatestBlockhash', [{ commitment: 'finalized' }])).value.blockhash, memo });
    const simulate = async transaction => (await rpc('simulateTransaction', [transaction, { encoding: 'base64', sigVerify: true, commitment: 'finalized' }])).value.err;
    assert.equal(await simulate(live.transaction), 'InvalidAccountForFee', 'a real validator accepts the signature and stops only because this key holds no funds');
    const corrupted = Buffer.from(live.transaction, 'base64'); corrupted[10] ^= 0xff;
    assert.equal(await simulate(corrupted.toString('base64')), 'SignatureFailure');
  }
});

test('the RPC client and memo reader refuse what they cannot vouch for', async () => {
  assert.throws(() => createSolanaRpc('http://rpc.example.test'), /HTTPS/);
  assert.throws(() => createSolanaRpc('https://user:secret@rpc.example.test'), /HTTPS/);
  const rpc = createSolanaRpc('https://rpc.example.test', { fetchImpl: async (_url, init) => { assert.equal(init.redirect, 'error'); return { ok: true, json: async () => ({ error: { message: 'synthetic refusal' } }) }; } });
  await assert.rejects(rpc('getSlot'), /getSlot failed: synthetic refusal/);

  const chain = fakeChain(), signer = payer();
  const { value: { blockhash } } = await chain.rpc('getLatestBlockhash', [{ commitment: 'finalized' }]);
  const signature = await chain.rpc('sendTransaction', [buildMemoTransaction({ payer: signer, recentBlockhash: blockhash, memo: 'synthetic memo' }).transaction, { encoding: 'base64' }]);
  assert.deepEqual(await readMemoTransaction(chain.rpc, signature), { memo: 'synthetic memo', recentBlockhash: blockhash, payer: signer.address, slot: 1001, blockTime: chain.start + 1 });
  const stored = chain.ledger.get(signature);
  const withLedger = async (change, expected) => { const copy = structuredClone(stored); change(copy); chain.ledger.set(signature, copy); await assert.rejects(readMemoTransaction(chain.rpc, signature), expected); chain.ledger.set(signature, stored); };
  await withLedger(tx => { tx.meta.err = { InstructionError: [0, 'Custom'] }; }, /failed on chain/);
  await withLedger(tx => { tx.transaction.signatures[0] = base58Encode(randomBytes(64)); }, /Unexpected transaction shape/);
  await withLedger(tx => { tx.transaction.message.instructions.push(tx.transaction.message.instructions[0]); }, /exactly one memo/);
  await withLedger(tx => { tx.transaction.message.accountKeys[1] = '1'.repeat(32); }, /exactly one memo/);
  await withLedger(tx => { tx.blockTime = null; }, /no block time/);
  await assert.rejects(readMemoTransaction(chain.rpc, base58Encode(randomBytes(64))), /not found or not yet finalized/);
});

test('a published key record can be re-checked from its transaction id and record file', async t => {
  const { chain, record, signature, read, quoted } = await published(t);
  const tx = chain.sent[0];
  assert.equal(quoted[0], tx.recentBlockhash.toString('hex'), 'the quote\'s challenge is the transaction\'s own recent blockhash');
  assert.equal(record.nonce, quoted[0]);
  // The explorer line is written out here so a format change fails this test.
  const digest = createHash('sha256').update(JSON.stringify({ version: 'owned-snp.key-record.v1', scope: 'amd-sev-snp-cpu', measurement: policy.measurement, answer_key: record.answer_key, attestation: record.attestation, nonce: record.nonce, tls_key_sha256: record.tls_key_sha256, valid_until: record.valid_until })).digest('hex');
  assert.equal(recordDigest(record), digest);
  assert.equal(tx.instructions[0].data.toString('utf8'), `owned-snp.key-record.v1 code=${policy.measurement} key=${base58Encode(Buffer.from(record.answer_key, 'hex'))} until=${record.valid_until} record=${digest}`);
  assert.equal(record.valid_until, chain.start + 3600);

  const seen = [];
  const verdict = await read({ verifyEvidence: async (_bin, request) => { seen.push(request); return accept(_bin, request); } });
  assert.deepEqual(verdict, { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement, answer_key: record.answer_key, signature, slot: 1001, block_time: chain.start + 1, valid_until: record.valid_until });
  assert.deepEqual(seen, [{ attestation: record.attestation, nonce: record.nonce, tls_key_sha256: record.tls_key_sha256, answer_key: record.answer_key, ...policy }], 'the reader re-checks the raw hardware evidence under its own policy');
});

test('a reader refuses a record that does not match the chain, its policy or its clock', async t => {
  const { chain, record, signature, read, now } = await published(t);
  // A record file altered after publication no longer matches the memo.
  await assert.rejects(read({ record: { ...record, valid_until: record.valid_until + 1 } }), /memo does not match/);
  await assert.rejects(read({ record: { ...record, answer_key: '9c'.repeat(32) } }), /memo does not match/);
  await assert.rejects(read({ record: { ...record, attestation: Buffer.from('other evidence').toString('base64') } }), /memo does not match/);
  await assert.rejects(read({ record: { ...record, version: 'owned-snp.key-record.v0' } }), /Unsupported key record/);
  // The reader's policy decides, and the hardware evidence is checked again.
  await assert.rejects(read({ policy: { ...policy, measurement: 'cd'.repeat(48) } }), /different measurement/);
  await assert.rejects(read({ verifyEvidence: async () => ({ status: 'unverified' }) }), /verification failed/);
  // The expiry is the publisher's claim; the reader caps it and applies its own clock.
  await assert.rejects(read({ maxValiditySeconds: 3598 }), /longer than this reader accepts/);
  assert.equal((await read({ maxValiditySeconds: 3599 })).status, 'verified');
  await assert.rejects(read({ now: () => record.valid_until * 1000 }), /expired/);
  await assert.rejects(read({ maxValiditySeconds: 0 }), /longest validity/);
  // A transaction that failed, or is not there, is not a record.
  const stored = chain.ledger.get(signature);
  chain.ledger.set(signature, { ...stored, meta: { err: { InstructionError: [0, 'Custom'] } } });
  await assert.rejects(read({}), /failed on chain/);
  chain.ledger.delete(signature);
  await assert.rejects(read({}), /not found or not yet finalized/);
  assert.equal(now(), chain.time * 1000);
});

test('the chain bounds how old the evidence in a record can be', async t => {
  const chain = fakeChain(), { guest } = await startGuest(t);
  const make = () => createOwnedSnpKeyRecord({ ...guest, policy, verifierPath: '/trusted/verifier', verifyEvidence: accept, rpc: chain.rpc, validitySeconds: 3600, now: () => chain.time * 1000 });
  // Evidence held back for more than 150 blocks can no longer be published.
  const stale = await make(); chain.advance(151);
  await assert.rejects(publishOwnedSnpKeyRecord({ record: stale, payer: payer(), rpc: chain.rpc }), /Blockhash not found/);
  // Publishing old evidence under a newer blockhash is refused by the reader.
  const old = await make(); chain.advance(151);
  const { value: { blockhash } } = await chain.rpc('getLatestBlockhash', [{ commitment: 'finalized' }]);
  const signature = await chain.rpc('sendTransaction', [buildMemoTransaction({ payer: payer(), recentBlockhash: blockhash, memo: recordMemo(old) }).transaction, { encoding: 'base64' }]);
  await assert.rejects(verifyPublishedOwnedSnpKeyRecord({ signature, record: old, policy, verifierPath: '/trusted/verifier', verifyEvidence: accept, rpc: chain.rpc, maxValiditySeconds: 86400, now: () => chain.time * 1000 }), /not bound to the transaction blockhash/);
  // Nothing is published when the publisher's own check of the evidence fails.
  const sentBefore = chain.sent.length;
  await assert.rejects(createOwnedSnpKeyRecord({ ...guest, policy, verifierPath: '/trusted/verifier', verifyEvidence: async () => ({ status: 'unverified' }), rpc: chain.rpc, validitySeconds: 3600 }), /verification failed/);
  await assert.rejects(createOwnedSnpKeyRecord({ ...guest, policy, verifierPath: '/trusted/verifier', verifyEvidence: accept, rpc: chain.rpc, validitySeconds: 0 }), /positive validity/);
  assert.equal(chain.sent.length, sentBefore);
});

test('a signed answer traces back to the published record of its key', async t => {
  const { record, signature, read, call } = await published(t);
  const verdict = await read({});
  const { content, receipt } = await call({ messages: [{ role: 'user', content: 'synthetic prompt' }] });
  assert.equal(receipt.answer_key, record.answer_key, 'the gateway signs answers with the key it had recorded');
  assert.notEqual(receipt.nonce, record.nonce, 'the answer carries its own quote, which the record makes unnecessary');
  const trace = overrides => verifyAnswerWithKeyRecord({ published: verdict, receipt, answer: content, ...overrides });
  assert.deepEqual(trace({}), { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement, answer_key: record.answer_key, record: signature, signed_at: receipt.signed_at });

  await assert.rejects(async () => trace({ answer: `${content}.` }), /Answer text does not match/);
  await assert.rejects(async () => trace({ request: 'another request' }), /Request does not match/);
  await assert.rejects(async () => trace({ receipt: { ...receipt, signed_at: receipt.signed_at + 1 } }), /does not match the attested key/);
  await assert.rejects(async () => trace({ published: { ...verdict, answer_key: '9c'.repeat(32) } }), /not signed by the recorded key/);
  await assert.rejects(async () => trace({ published: { ...verdict, valid_until: receipt.signed_at } }), /after the key record expired/);
  await assert.rejects(async () => trace({ published: { ...verdict, status: 'unverified' } }), /verified key record is required/);
  await assert.rejects(async () => trace({ published: record }), /verified key record is required/, 'a record file alone, not re-checked, is not enough');
});

test('the operator command publishes a record and re-checks it by transaction id', async t => {
  const chain = fakeChain(), { guest, dir, certPath, keyPath } = await startGuest(t);
  // The fake ledger behind a real HTTPS JSON-RPC endpoint, as the command expects.
  const rpcServer = createHttpsServer({ cert: readFileSync(certPath), key: readFileSync(keyPath) }, (req, res) => {
    let data = ''; req.on('data', chunk => { data += chunk; }); req.on('end', async () => {
      const { id, method, params } = JSON.parse(data);
      try { res.end(JSON.stringify({ jsonrpc: '2.0', id, result: await chain.rpc(method, params) })); } catch (error) { res.end(JSON.stringify({ jsonrpc: '2.0', id, error: { message: error.message } })); }
    });
  });
  await new Promise(resolve => rpcServer.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise(resolve => { rpcServer.closeAllConnections(); rpcServer.close(resolve); }));
  // The verifier is a fixture, so this checks the command's wiring, not hardware.
  const verifier = join(dir, 'verifier');
  writeFileSync(verifier, `#!/bin/sh\ncat >/dev/null\nprintf '%s' '${JSON.stringify({ status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement })}'\n`, { mode: 0o700 });
  const pair = generateKeyPairSync('ed25519'), keypair = join(dir, 'payer.json'), recordFile = join(dir, 'record.json');
  writeFileSync(keypair, JSON.stringify([...pair.privateKey.export({ type: 'pkcs8', format: 'der' }).subarray(-32), ...pair.publicKey.export({ type: 'spki', format: 'der' }).subarray(-32)]), { mode: 0o600 });
  const cli = fileURLToPath(new URL('../comparison/owned-snp-record-cli.mjs', import.meta.url));
  const env = { PATH: process.env.PATH, NODE_EXTRA_CA_CERTS: certPath, OWN_SNP_ORIGIN: guest.origin, OWN_SNP_CA_FILE: certPath, OWN_SNP_MEASUREMENT: policy.measurement, OWN_SNP_MINIMUM_TCB: policy.minimum_tcb, OWN_SNP_MINIMUM_LAUNCH_TCB: policy.minimum_launch_tcb, OWN_SNP_VERIFIER_BINARY: verifier, OWN_SNP_RECORD_FILE: recordFile, OWN_SNP_RECORD_VALIDITY_SECONDS: '3600', OWN_SNP_RECORD_MAX_VALIDITY_SECONDS: '86400', SOLANA_RPC_URL: `https://127.0.0.1:${rpcServer.address().port}`, SOLANA_KEYPAIR_FILE: keypair };
  const run = (args, overrides = {}) => new Promise(resolve => execFile(process.execPath, [cli, ...args], { env: { ...env, ...overrides }, timeout: 20000 }, (error, stdout, stderr) => resolve({ code: error ? error.code ?? 1 : 0, stdout, stderr })));

  // Refusals come before anything is fetched, written or sent.
  assert.match((await run([])).stderr, /Usage/);
  assert.match((await run(['verify'])).stderr, /Usage/);
  assert.match((await run(['publish'], { SOLANA_KEYPAIR_FILE: 'payer.json' })).stderr, /absolute path/);
  writeFileSync(join(dir, 'exposed.json'), readFileSync(keypair), { mode: 0o644 });
  assert.match((await run(['publish'], { SOLANA_KEYPAIR_FILE: join(dir, 'exposed.json') })).stderr, /must not be accessible/);
  assert.equal(chain.sent.length, 0);

  const sent = await run(['publish']);
  assert.equal(sent.code, 0, sent.stderr);
  assert.equal(chain.sent.length, 1);
  const signature = /^Transaction: (\S+)$/m.exec(sent.stdout)?.[1];
  assert.equal(signature, base58Encode(chain.sent[0].signatures[0]));
  const record = JSON.parse(readFileSync(recordFile, 'utf8'));
  assert.equal(chain.sent[0].instructions[0].data.toString('utf8'), recordMemo(record), 'the file written is the record the memo commits to');
  const again = await run(['publish']);
  assert.equal(again.code, 1); assert.equal(chain.sent.length, 1, 'an existing record file is never overwritten or re-sent');

  const checked = await run(['verify', signature]);
  assert.equal(checked.code, 0, checked.stderr);
  assert.deepEqual(JSON.parse(checked.stdout), { status: 'verified', scope: 'amd-sev-snp-cpu', measurement: policy.measurement, answer_key: record.answer_key, signature, slot: 1001, block_time: chain.start + 1, valid_until: record.valid_until });
  const refused = await run(['verify', signature], { OWN_SNP_MEASUREMENT: 'cd'.repeat(48) });
  assert.equal(refused.code, 1); assert.match(refused.stderr, /different measurement/); assert.equal(refused.stdout, '');
});
