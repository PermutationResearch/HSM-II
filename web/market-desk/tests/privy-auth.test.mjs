import assert from 'node:assert/strict';
import { generateKeyPairSync, sign } from 'node:crypto';
import { parseVerificationKey, verifyPrivyIdentityToken } from '../privy-auth.mjs';
const { publicKey, privateKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
const other = generateKeyPairSync('ec', { namedCurve: 'P-256' });
const pem = publicKey.export({ type: 'spki', format: 'pem' }), jwk = publicKey.export({ format: 'jwk' });
const now = 1_800_000_000, appId = 'app123456789';
const b64u = buf => Buffer.from(buf).toString('base64url');
const jwt = (payload, { alg = 'ES256', key = privateKey } = {}) => { const h = b64u(JSON.stringify({ alg, typ: 'JWT' })), p = b64u(JSON.stringify(payload)); const s = sign('sha256', Buffer.from(`${h}.${p}`), { key, dsaEncoding: 'ieee-p1363' }); return `${h}.${p}.${b64u(s)}`; };
const accounts = [{ type: 'wallet', address: '0x' + 'AB'.repeat(20), chain_type: 'ethereum', wallet_client_type: 'privy', connector_type: 'embedded' }, { type: 'wallet', address: '0x' + 'cd'.repeat(20), chain_type: 'ethereum', wallet_client_type: 'metamask', connector_type: 'injected' }, { type: 'wallet', address: 'So1anaAddress', chain_type: 'solana' }, { type: 'email', address: 'Person@Example.com' }];
const base = { iss: 'privy.io', aud: appId, sub: 'did:privy:clx123', iat: now - 10, exp: now + 3600, linked_accounts: JSON.stringify(accounts) };
const key = parseVerificationKey(pem);
const ok = verifyPrivyIdentityToken(jwt(base), { appId, key, now: () => now });
assert.equal(ok.ok, true); assert.equal(ok.user_id, 'did:privy:clx123'); assert.equal(ok.email, 'Person@Example.com');
assert.deepEqual(ok.wallets.map(w => [w.address, w.embedded]), [['0x' + 'ab'.repeat(20), true], ['0x' + 'cd'.repeat(20), false]], 'ethereum wallets only, lowercased, embedded flagged');
assert.equal(verifyPrivyIdentityToken(jwt({ ...base, linked_accounts: accounts }), { appId, key, now: () => now }).wallets.length, 2, 'an already-parsed array is accepted too');
assert.equal(verifyPrivyIdentityToken(jwt({ ...base, aud: [appId, 'other'] }), { appId, key, now: () => now }).ok, true, 'audience arrays are honored');
// key formats
assert.equal(verifyPrivyIdentityToken(jwt(base), { appId, key: parseVerificationKey(JSON.stringify(jwk)), now: () => now }).ok, true, 'JWK string works');
assert.equal(verifyPrivyIdentityToken(jwt(base), { appId, key: parseVerificationKey(pem.replace(/\n/g, '\\n')), now: () => now }).ok, true, 'PEM with escaped newlines works');
assert.throws(() => parseVerificationKey('nope'), /SPKI PEM or a JWK/);
assert.throws(() => parseVerificationKey(generateKeyPairSync('rsa', { modulusLength: 2048 }).publicKey.export({ type: 'spki', format: 'pem' })), /P-256/);
// rejections
const cases = [[jwt(base, { key: other.privateKey }), /signature is invalid/], [jwt({ ...base, aud: 'other' }), /another app/], [jwt({ ...base, iss: 'evil' }), /issuer/], [jwt({ ...base, exp: now - 120 }), /expired/], [jwt({ ...base, iat: now + 600 }), /future/], [jwt({ ...base, sub: 'user-1' }), /no Privy user/], [jwt(base, { alg: 'HS256' }), /ES256/], ['abc', /not a JWT/], [jwt(base).slice(0, -3) + 'AAA', /signature is invalid/]];
for (const [token, re] of cases) { const r = verifyPrivyIdentityToken(token, { appId, key, now: () => now }); assert.equal(r.ok, false, String(re)); assert.match(r.error, re); }
const tampered = jwt(base).split('.'); tampered[1] = b64u(JSON.stringify({ ...base, sub: 'did:privy:attacker' }));
assert.match(verifyPrivyIdentityToken(tampered.join('.'), { appId, key, now: () => now }).error, /signature is invalid/, 'a rewritten payload fails the signature');
assert.equal(verifyPrivyIdentityToken(jwt({ ...base, exp: now - 30 }), { appId, key, now: () => now }).ok, true, 'one minute of clock skew is tolerated');
console.log('privy auth: ES256 verification with PEM and JWK keys, claims checks, wallet and email extraction, tamper and format rejection passed');
