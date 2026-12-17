// The few Solana pieces needed to publish and read one memo transaction.
// Node built-ins only: no SDK, no wallet. Nothing here creates a key.
import { createPrivateKey, createPublicKey, sign } from 'node:crypto';

export const MEMO_PROGRAM = 'MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr';
// A Solana transaction must fit in one 1232-byte packet.
const MAX_TRANSACTION_BYTES = 1232;
const ALPHABET = '123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz';
// DER prefixes of an Ed25519 private key (PKCS#8) and public key (SPKI).
const ED25519_PKCS8 = Buffer.from('302e020100300506032b657004220420', 'hex');
const ED25519_SPKI = Buffer.from('302a300506032b6570032100', 'hex');

export function base58Encode(bytes) {
  let value = 0n;
  for (const byte of bytes) value = value * 256n + BigInt(byte);
  let text = '';
  for (; value > 0n; value /= 58n) text = ALPHABET[Number(value % 58n)] + text;
  for (const byte of bytes) { if (byte !== 0) break; text = `1${text}`; }
  return text;
}

export function base58Decode(text) {
  if (typeof text !== 'string' || !text || /[^1-9A-HJ-NP-Za-km-z]/.test(text)) throw Error('Invalid base58 text');
  let value = 0n;
  for (const char of text) value = value * 58n + BigInt(ALPHABET.indexOf(char));
  const bytes = [];
  for (; value > 0n; value /= 256n) bytes.unshift(Number(value % 256n));
  for (const char of text) { if (char !== '1') break; bytes.unshift(0); }
  return Buffer.from(bytes);
}

function key32(text, name) {
  const bytes = base58Decode(text);
  if (bytes.length !== 32) throw Error(`${name} must be 32 bytes of base58`);
  return bytes;
}

// Solana's variable-length count ("compact-u16").
function compactU16(value) {
  const bytes = [];
  for (;;) {
    const low = value & 0x7f; value >>= 7;
    if (!value) { bytes.push(low); return Buffer.from(bytes); }
    bytes.push(low | 0x80);
  }
}

/**
 * A fee payer from the 64 bytes of a Solana keypair file (32-byte seed, then
 * the 32-byte public key). The caller reads the file; this never writes one.
 */
export function solanaSigner(secretKey) {
  const bytes = Buffer.from(secretKey ?? []);
  if (bytes.length !== 64) throw Error('A Solana keypair is 64 bytes');
  const privateKey = createPrivateKey({ key: Buffer.concat([ED25519_PKCS8, bytes.subarray(0, 32)]), format: 'der', type: 'pkcs8' });
  const publicKey = createPublicKey(privateKey).export({ type: 'spki', format: 'der' }).subarray(ED25519_SPKI.length);
  if (!publicKey.equals(bytes.subarray(32))) throw Error('Solana keypair halves do not match');
  return { address: base58Encode(publicKey), publicKey, sign: message => sign(null, message, privateKey) };
}

/**
 * One legacy transaction carrying one memo, paid and signed by `payer`. The
 * returned `signature` is the transaction id an explorer shows.
 */
export function buildMemoTransaction({ payer, recentBlockhash, memo }) {
  const data = Buffer.from(typeof memo === 'string' ? memo : '', 'utf8');
  if (!data.length) throw Error('A memo is required');
  if (typeof payer?.sign !== 'function' || payer.publicKey?.length !== 32) throw Error('A fee payer is required');
  const message = Buffer.concat([
    Buffer.from([1, 0, 1]), // one signer; the memo program is the one read-only unsigned account
    compactU16(2), payer.publicKey, key32(MEMO_PROGRAM, 'Memo program'),
    key32(recentBlockhash, 'Recent blockhash'),
    compactU16(1), // one instruction
    Buffer.from([1]), // program: account index 1
    compactU16(1), Buffer.from([0]), // the memo names the payer as its signer
    compactU16(data.length), data,
  ]);
  const signature = payer.sign(message);
  const transaction = Buffer.concat([compactU16(1), signature, message]);
  if (transaction.length > MAX_TRANSACTION_BYTES) throw Error('Memo is too long for one transaction');
  return { signature: base58Encode(signature), transaction: transaction.toString('base64') };
}

/** A JSON-RPC caller for one HTTPS endpoint the host chose. */
export function createSolanaRpc(endpoint, { fetchImpl = fetch } = {}) {
  const url = new URL(endpoint);
  if (url.protocol !== 'https:' || url.username || url.password) throw Error('Solana RPC needs an HTTPS endpoint without credentials in the URL');
  let id = 0;
  return async (method, params = [], signal) => {
    const response = await fetchImpl(url, { method: 'POST', redirect: 'error', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }), signal });
    if (!response.ok) throw Error(`Solana RPC returned HTTP ${response.status}`);
    const body = await response.json();
    if (body?.error) throw Error(`Solana RPC ${method} failed: ${String(body.error.message).slice(0, 200)}`);
    return body?.result;
  };
}

/**
 * Read a finalized memo transaction. Everything returned is the RPC node's
 * word; a caller who does not trust one node asks more than one.
 */
export async function readMemoTransaction(rpc, signature, signal) {
  if (base58Decode(signature).length !== 64) throw Error('A transaction id is 64 bytes of base58');
  const found = await rpc('getTransaction', [signature, { encoding: 'json', commitment: 'finalized', maxSupportedTransactionVersion: 0 }], signal);
  if (!found) throw Error('Transaction not found or not yet finalized');
  if (found.meta?.err !== null) throw Error('Transaction failed on chain');
  const message = found.transaction?.message;
  if (found.transaction?.signatures?.[0] !== signature || !Array.isArray(message?.accountKeys) || !Array.isArray(message.instructions)) throw Error('Unexpected transaction shape');
  const memos = message.instructions.filter(instruction => message.accountKeys[instruction.programIdIndex] === MEMO_PROGRAM);
  if (memos.length !== 1) throw Error('Transaction does not carry exactly one memo');
  if (!Number.isSafeInteger(found.blockTime) || !Number.isSafeInteger(found.slot)) throw Error('Transaction has no block time');
  return { memo: base58Decode(memos[0].data).toString('utf8'), recentBlockhash: message.recentBlockhash, payer: message.accountKeys[0], slot: found.slot, blockTime: found.blockTime };
}
