// EIP-191 personal_sign recovery. Uses the audited noble libraries (pure JS,
// no native build): keccak-256 for the prefix hash and the address, secp256k1
// public-key recovery for the signer. Nothing here signs.
import { secp256k1 } from '@noble/curves/secp256k1.js';
import { keccak_256 } from '@noble/hashes/sha3.js';
import { bytesToHex, hexToBytes } from '@noble/hashes/utils.js';

/** keccak256("\x19Ethereum Signed Message:\n" + byteLength + message) as bytes. */
export function personalSignHash(message) {
  const body = Buffer.from(String(message), 'utf8');
  return keccak_256(Buffer.concat([Buffer.from(`\x19Ethereum Signed Message:\n${body.length}`, 'utf8'), body]));
}
export function addressOfPublicKey(uncompressed) {
  const bytes = uncompressed instanceof Uint8Array ? uncompressed : hexToBytes(String(uncompressed).replace(/^0x/, ''));
  if (bytes.length !== 65 || bytes[0] !== 4) throw new TypeError('expected a 65-byte uncompressed public key');
  return '0x' + bytesToHex(keccak_256(bytes.subarray(1)).subarray(12));
}
/** Recovers the checksum-free lowercase address that produced `signature` over `message`, or throws. */
export function recoverPersonalSignAddress(message, signature) {
  const hex = String(signature || '').replace(/^0x/, '');
  if (!/^[0-9a-f]{130}$/i.test(hex)) throw new TypeError('signature must be 65 bytes');
  const bytes = hexToBytes(hex);
  let v = bytes[64]; if (v >= 27) v -= 27;
  if (v !== 0 && v !== 1) throw new TypeError('unsupported recovery id');
  // The Signature class works on the digest itself: personal_sign signs keccak(prefix + message), nothing more.
  const sig = secp256k1.Signature.fromBytes(bytes.subarray(0, 64), 'compact').addRecoveryBit(v);
  const publicKey = sig.recoverPublicKey(personalSignHash(message)).toBytes(false);
  return addressOfPublicKey(publicKey);
}
