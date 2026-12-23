// Evidence checks and signed-answer receipts for the owned AMD SNP route.
// Shared by the client transport and by anyone re-checking a receipt later.
import { createHash, createPublicKey, verify } from 'node:crypto';
import { spawn } from 'node:child_process';
import { isAbsolute } from 'node:path';

export const RECEIPT_VERSION = 'owned-snp.answer-receipt.v1';
const SCOPE = 'amd-sev-snp-cpu';
const ANSWER_DOMAIN = Buffer.from('owned-snp-answer-v1\0');
// DER prefix of an Ed25519 SubjectPublicKeyInfo; the raw 32-byte key follows.
const ED25519_SPKI = Buffer.from('302a300506032b6570032100', 'hex');
const HEX32 = /^[a-f0-9]{64}$/;

export const sha256Hex = data => createHash('sha256').update(data).digest('hex');

export function assertPolicy(policy) {
  if (!/^[a-f\d]{96}$/i.test(policy?.measurement || '') || typeof policy?.minimum_tcb !== 'string' || !/^[1-9]\d{0,19}$/.test(policy.minimum_tcb) || typeof policy?.minimum_launch_tcb !== 'string' || !/^[1-9]\d{0,19}$/.test(policy.minimum_launch_tcb)) throw Error('Owned inference needs a measurement and explicit TCB policy');
}

export function runSnpVerifier(binary, payload, signal) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, [], { stdio: ['pipe', 'pipe', 'ignore'], signal, timeout: 35000 });
    let output = ''; let overflow = false;
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', chunk => { output += chunk; if (output.length > 4096) { overflow = true; child.kill(); } });
    child.on('error', reject);
    child.stdin.on('error', () => {});
    child.on('close', code => {
      if (code !== 0 || overflow) return reject(Error('AMD attestation verification failed'));
      try { resolve(JSON.parse(output)); } catch { reject(Error('AMD verifier returned invalid output')); }
    });
    child.stdin.end(JSON.stringify(payload));
  });
}

/**
 * Ask the trusted verifier whether the hardware quote binds this challenge,
 * TLS key and answer key under the caller's own policy. Nothing in `evidence`
 * is trusted until this resolves.
 */
export async function verifySnpEvidence({ evidence, policy, verifierPath, verifyEvidence = runSnpVerifier, signal }) {
  assertPolicy(policy);
  if (typeof verifierPath !== 'string' || !isAbsolute(verifierPath)) throw Error('Owned inference needs an absolute verifier path');
  const { attestation, nonce, tls_key_sha256, answer_key } = evidence ?? {};
  if (typeof attestation !== 'string' || !attestation || attestation.length > 1400000) throw Error('Missing AMD attestation');
  if (![nonce, tls_key_sha256, answer_key].every(value => typeof value === 'string' && HEX32.test(value))) throw Error('Missing attested challenge or keys');
  const result = await verifyEvidence(verifierPath, { attestation, nonce, tls_key_sha256, answer_key, measurement: policy.measurement, minimum_tcb: policy.minimum_tcb, minimum_launch_tcb: policy.minimum_launch_tcb }, signal);
  if (result?.status !== 'verified' || result.scope !== SCOPE || result.measurement !== policy.measurement) throw Error('AMD attestation verification failed');
}

/** The exact bytes the guest signs: domain, request hash, answer hash, time. */
export function answerStatement({ request_sha256, answer_sha256, signed_at }) {
  if (![request_sha256, answer_sha256].every(value => typeof value === 'string' && HEX32.test(value)) || !Number.isSafeInteger(signed_at) || signed_at < 0) throw Error('Invalid answer signature fields');
  const time = Buffer.alloc(8); time.writeBigInt64BE(BigInt(signed_at));
  return Buffer.concat([ANSWER_DOMAIN, Buffer.from(request_sha256, 'hex'), Buffer.from(answer_sha256, 'hex'), time]);
}

/**
 * Check that `answer_key` signed this request and answer. The key must already
 * be bound to verified hardware evidence; this function does not establish that.
 */
export function assertAnswerSignature({ answer_key, request_sha256, answer_sha256, signed_at, signature }) {
  if (typeof answer_key !== 'string' || !HEX32.test(answer_key) || typeof signature !== 'string' || !/^[A-Za-z0-9+/]{86}==$/.test(signature)) throw Error('Answer signature is missing or malformed');
  const key = createPublicKey({ key: Buffer.concat([ED25519_SPKI, Buffer.from(answer_key, 'hex')]), format: 'der', type: 'spki' });
  if (!verify(null, answerStatement({ request_sha256, answer_sha256, signed_at }), key, Buffer.from(signature, 'base64'))) throw Error('Answer signature does not match the attested key');
}

/** Check that a receipt is for this answer text (and request, when given) and carries a valid signature. */
export function assertAnswerMatchesReceipt({ receipt, answer, request }) {
  if (typeof answer !== 'string' || sha256Hex(answer) !== receipt?.answer_sha256) throw Error('Answer text does not match the receipt');
  if (request !== undefined && (typeof request !== 'string' || sha256Hex(request) !== receipt.request_sha256)) throw Error('Request does not match the receipt');
  assertAnswerSignature(receipt);
}

/**
 * Re-check a receipt from scratch: the hardware evidence against the caller's
 * policy, then the signature over the answer text. Pass the exact request body
 * to also confirm which request the answer belongs to.
 */
export async function verifyOwnedSnpAnswerReceipt({ receipt, answer, request, policy, verifierPath, verifyEvidence, signal }) {
  if (receipt?.version !== RECEIPT_VERSION || receipt.scope !== SCOPE) throw Error('Unsupported answer receipt');
  // The cheap checks run first; the hardware verifier is a subprocess and a network fetch.
  assertAnswerMatchesReceipt({ receipt, answer, request });
  await verifySnpEvidence({ evidence: receipt, policy, verifierPath, verifyEvidence, signal });
  return { status: 'verified', scope: SCOPE, measurement: policy.measurement, answer_key: receipt.answer_key, signed_at: receipt.signed_at };
}
