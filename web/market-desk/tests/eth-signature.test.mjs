import assert from 'node:assert/strict';
import { secp256k1 } from '@noble/curves/secp256k1.js';
import { bytesToHex } from '@noble/hashes/utils.js';
import { recoverPersonalSignAddress, personalSignHash, addressOfPublicKey } from '../eth-signature.mjs';
// Private key 1 has the well-known address 0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf.
const key = new Uint8Array(32); key[31] = 1;
assert.equal(addressOfPublicKey(secp256k1.getPublicKey(key, false)), '0x7e5f4552091a69125d5dfcb7b8c2659029395bdf');
assert.equal(bytesToHex(personalSignHash('')), '5f35dce98ba4fba25530a026ed80b2cecdaa31091ba4958b99b52ea1d068adad', 'EIP-191 hash of the empty message');
const message = 'trenches.test wants you to sign in with your Ethereum account:\n0x7e5f4552091a69125d5dfcb7b8c2659029395bdf\n\nSign in.\n\nURI: https://trenches.test/account\nVersion: 1\nChain ID: 4663\nNonce: abcdefghijklmnop\nIssued At: 2026-09-13T00:00:00.000Z\nExpiration Time: 2026-09-13T00:05:00.000Z';
// A wallet signs the digest itself (no second hash): prehash off, recovery byte appended as 27/28 like personal_sign.
const recovered = secp256k1.sign(personalSignHash(message), key, { prehash: false, format: 'recovered' });
const compactHex = bytesToHex(recovered.subarray(1)), recoveryBit = recovered[0];
const wire = '0x' + compactHex + (27 + recoveryBit).toString(16).padStart(2, '0');
assert.equal(recoverPersonalSignAddress(message, wire), '0x7e5f4552091a69125d5dfcb7b8c2659029395bdf', 'wallet-style v=27/28 signatures recover');
const wire01 = '0x' + compactHex + recoveryBit.toString(16).padStart(2, '0');
assert.equal(recoverPersonalSignAddress(message, wire01), '0x7e5f4552091a69125d5dfcb7b8c2659029395bdf', 'v=0/1 signatures recover too');
assert.notEqual(recoverPersonalSignAddress(message + ' ', wire), '0x7e5f4552091a69125d5dfcb7b8c2659029395bdf', 'a changed message recovers a different signer');
const prehashed = secp256k1.sign(personalSignHash(message), key, { format: 'recovered' });
assert.notEqual(recoverPersonalSignAddress(message, '0x' + bytesToHex(prehashed.subarray(1)) + (27 + prehashed[0]).toString(16).padStart(2, '0')), '0x7e5f4552091a69125d5dfcb7b8c2659029395bdf', 'a signature over a re-hashed digest is not a personal_sign signature');
assert.throws(() => recoverPersonalSignAddress(message, '0x1234'), /65 bytes/);
assert.throws(() => recoverPersonalSignAddress(message, wire.slice(0, -2) + '05'), /recovery id/);
console.log('eth signature: known-key address, EIP-191 hash vector, recovery for both v encodings, tamper and format rejection passed');
