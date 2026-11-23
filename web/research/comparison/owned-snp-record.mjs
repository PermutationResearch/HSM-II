// A public record that a guest answer key is bound to an approved AMD SNP launch
// measurement: one Solana memo transaction plus a record file holding the raw
// hardware evidence. The chain does not check the quote (Solana has no native
// check for AMD's P-384 signatures); it fixes when the record appeared and
// stops it being changed. Anyone re-checks the quote itself with the verifier.
import { RECEIPT_VERSION, assertAnswerMatchesReceipt, assertPolicy, sha256Hex, verifySnpEvidence } from './owned-snp-receipt.mjs';
import { fetchOwnedSnpEvidence } from './owned-snp-transport.mjs';
import { base58Decode, base58Encode, buildMemoTransaction, readMemoTransaction } from './solana-memo.mjs';

export const RECORD_VERSION = 'owned-snp.key-record.v1';
const SCOPE = 'amd-sev-snp-cpu';
const HEX32 = /^[a-f0-9]{64}$/;
const positive = value => Number.isSafeInteger(value) && value > 0;

function assertRecord(record) {
  if (record?.version !== RECORD_VERSION || record.scope !== SCOPE) throw Error('Unsupported key record');
  if (!/^[a-f0-9]{96}$/.test(record.measurement || '') || ![record.nonce, record.tls_key_sha256, record.answer_key].every(value => typeof value === 'string' && HEX32.test(value)) || typeof record.attestation !== 'string' || !record.attestation || !positive(record.valid_until)) throw Error('Malformed key record');
}

/** SHA-256 of the record's fields in a fixed order; the memo commits to it. */
export function recordDigest(record) {
  assertRecord(record);
  const { version, scope, measurement, answer_key, attestation, nonce, tls_key_sha256, valid_until } = record;
  return sha256Hex(JSON.stringify({ version, scope, measurement, answer_key, attestation, nonce, tls_key_sha256, valid_until }));
}

/**
 * The line an explorer shows: code hash, key (base58, as Solana prints keys),
 * expiry, and the digest tying the line to the full record file.
 */
export function recordMemo(record) {
  return `${RECORD_VERSION} code=${record.measurement} key=${base58Encode(Buffer.from(record.answer_key, 'hex'))} until=${record.valid_until} record=${recordDigest(record)}`;
}

/**
 * Make a record ready to publish. The quote's challenge is a finalized Solana
 * blockhash, and that same blockhash must be the publishing transaction's
 * recent blockhash, which the chain accepts for about 150 blocks. So the chain,
 * not the publisher, bounds how old the evidence can be.
 */
export async function createOwnedSnpKeyRecord({ origin, ca, policy, verifierPath, verifyEvidence, rpc, validitySeconds, now = Date.now, signal }) {
  assertPolicy(policy);
  if (!positive(validitySeconds)) throw Error('A key record needs a positive validity in seconds');
  const latest = await rpc('getLatestBlockhash', [{ commitment: 'finalized' }], signal);
  const blockhash = base58Decode(latest?.value?.blockhash);
  if (blockhash.length !== 32) throw Error('Solana returned no usable blockhash');
  const { evidence } = await fetchOwnedSnpEvidence({ origin, ca, nonce: blockhash.toString('hex'), signal });
  // Not needed for a reader's trust, but nothing unverified should be published.
  await verifySnpEvidence({ evidence, policy, verifierPath, verifyEvidence, signal });
  return { version: RECORD_VERSION, scope: SCOPE, measurement: policy.measurement.toLowerCase(), ...evidence, valid_until: Math.floor(now() / 1000) + validitySeconds };
}

/**
 * Publish a record. `payer` only pays the fee; who publishes is not part of
 * what a reader trusts. Returns the transaction id to hand out with the record.
 */
export async function publishOwnedSnpKeyRecord({ record, payer, rpc, signal }) {
  const { signature, transaction } = buildMemoTransaction({ payer, recentBlockhash: base58Encode(Buffer.from(record.nonce, 'hex')), memo: recordMemo(record) });
  const sent = await rpc('sendTransaction', [transaction, { encoding: 'base64', preflightCommitment: 'finalized' }], signal);
  if (sent !== signature) throw Error('Solana accepted a different transaction than the one sent');
  return { signature };
}

/**
 * Re-check a published record from its transaction id and record file, under
 * the reader's own measurement, TCB floors and longest acceptable validity.
 */
export async function verifyPublishedOwnedSnpKeyRecord({ signature, record, policy, verifierPath, verifyEvidence, rpc, maxValiditySeconds, now = Date.now, signal }) {
  assertPolicy(policy);
  assertRecord(record);
  if (!positive(maxValiditySeconds)) throw Error('A reader sets the longest validity it accepts, in seconds');
  if (record.measurement !== policy.measurement.toLowerCase()) throw Error('Key record is for a different measurement');
  const onChain = await readMemoTransaction(rpc, signature, signal);
  if (onChain.memo !== recordMemo(record)) throw Error('On-chain memo does not match this record');
  if (onChain.recentBlockhash !== base58Encode(Buffer.from(record.nonce, 'hex'))) throw Error('Record evidence is not bound to the transaction blockhash');
  // The expiry is the publisher's claim, so the reader caps it from the block time.
  if (record.valid_until <= onChain.blockTime || record.valid_until - onChain.blockTime > maxValiditySeconds) throw Error('Key record validity is longer than this reader accepts');
  if (Math.floor(now() / 1000) >= record.valid_until) throw Error('Key record has expired');
  await verifySnpEvidence({ evidence: record, policy, verifierPath, verifyEvidence, signal });
  return { status: 'verified', scope: SCOPE, measurement: record.measurement, answer_key: record.answer_key, signature, slot: onChain.slot, block_time: onChain.blockTime, valid_until: record.valid_until };
}

/**
 * Trace one signed answer back to a record that `verifyPublishedOwnedSnpKeyRecord`
 * accepted. The answer needs no hardware evidence of its own: the record has it.
 */
export function verifyAnswerWithKeyRecord({ published, receipt, answer, request }) {
  if (published?.status !== 'verified' || published.scope !== SCOPE) throw Error('A verified key record is required');
  if (receipt?.version !== RECEIPT_VERSION || receipt.scope !== SCOPE) throw Error('Unsupported answer receipt');
  if (receipt.answer_key !== published.answer_key) throw Error('Answer was not signed by the recorded key');
  assertAnswerMatchesReceipt({ receipt, answer, request });
  // `signed_at` is the guest's own clock.
  if (receipt.signed_at >= published.valid_until) throw Error('Answer was signed after the key record expired');
  return { status: 'verified', scope: SCOPE, measurement: published.measurement, answer_key: published.answer_key, record: published.signature, signed_at: receipt.signed_at };
}
