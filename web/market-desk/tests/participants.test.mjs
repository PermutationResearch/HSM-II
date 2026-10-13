import assert from 'node:assert/strict';
import { createParticipants, buildSignInMessage, emailHash } from '../participants.mjs';
const wallet = '0x' + 'ab'.repeat(20), other = '0x' + 'cd'.repeat(20), sig = '0x' + '11'.repeat(65);
let clock = 1_000_000, recovered = wallet;
const opts = { secret: 's'.repeat(40), domain: 'trenches.test', uri: 'https://trenches.test/account', now: () => clock, verifySignature: async (message, signature) => { assert.match(message, /trenches\.test wants you to sign in/); assert.equal(signature, sig); return recovered; } };
const p = createParticipants(opts);
assert.throws(() => createParticipants({ ...opts, secret: 'short' }), /32 bytes/);
assert.throws(() => createParticipants({ ...opts, verifySignature: null }), /verifySignature/);
// challenge: server-authored message, nonce bound to the address, expiry
assert.equal(p.challenge('nope').ok, false);
const c = p.challenge(wallet.toUpperCase().replace('0X', '0x'));
assert.equal(c.ok, true); assert.match(c.nonce, /^[a-z0-9]{16,}$/); assert.equal(c.expires_at, clock + 300);
assert.match(c.message, new RegExp(`^trenches\\.test wants you to sign in with your Ethereum account:\\n${wallet}\\n`));
assert.match(c.message, /Chain ID: 4663\nNonce: [a-z0-9]+\nIssued At: 1970-01-12T13:46:40.000Z\nExpiration Time: 1970-01-12T13:51:40.000Z$/);
assert.match(c.message, /never moves funds/, 'the statement tells the signer what the signature cannot do');
assert.equal(buildSignInMessage({ domain: 'd', uri: 'u', address: wallet, nonce: 'abcdefghijklmnop', issuedAt: 'x', expirationTime: 'y', statement: 's' }).split('\n')[7], 'Chain ID: 4663');
// verify: wrong wallet, wrong nonce, bad signature format, mismatched recovery, then success
assert.equal((await p.verify({ address: other, signature: sig, nonce: c.nonce })).status, 400, 'a challenge is bound to its address');
assert.equal((await p.verify({ address: wallet, signature: sig, nonce: 'zzzzzzzzzzzzzzzzzz' })).status, 400);
assert.equal((await p.verify({ address: wallet, signature: '0x12', nonce: c.nonce })).status, 400);
assert.equal((await p.verify({ address: wallet, signature: sig, nonce: c.nonce, method: 'magic' })).status, 400);
recovered = other; assert.equal((await p.verify({ address: wallet, signature: sig, nonce: c.nonce })).status, 401, 'recovered address must equal the claimed wallet');
recovered = wallet;
const ok = await p.verify({ address: wallet, signature: sig, nonce: c.nonce, method: 'injected' });
assert.equal(ok.ok, true); assert.equal(ok.participant.wallet, wallet); assert.equal(ok.participant.logins, 1); assert.equal(ok.participant.has_email, false);
assert.equal((await p.verify({ address: wallet, signature: sig, nonce: c.nonce })).status, 400, 'a consumed challenge cannot be replayed');
// sessions: resolve, tamper, expiry
assert.equal(p.resolve(ok.session).wallet, wallet);
assert.equal(p.resolve(ok.session.slice(0, -2) + 'zz'), null, 'a tampered MAC is rejected');
assert.equal(p.resolve(ok.session.replace(wallet, other)), null, 'a swapped wallet is rejected');
assert.equal(p.resolve('garbage'), null);
clock += 7 * 24 * 3600 + 1; assert.equal(p.resolve(ok.session), null, 'sessions expire'); clock -= 7 * 24 * 3600 + 1;
// email wallets: method recorded, email only ever stored hashed
const c2 = p.challenge(wallet);
const again = await p.verify({ address: wallet, signature: sig, nonce: c2.nonce, method: 'email', provider: 'example-provider', email: ' Person@Example.com ' });
assert.equal(again.participant.logins, 2); assert.equal(again.participant.method, 'email'); assert.equal(again.participant.provider, 'example-provider'); assert.equal(again.participant.has_email, true);
assert.equal(emailHash(' Person@Example.com ', 'k'.repeat(32)), emailHash('person@example.com', 'k'.repeat(32))); assert.equal(emailHash('nope', 'k'), null);
assert.notEqual(emailHash('person@example.com', 'k'.repeat(32)), emailHash('person@example.com', 'j'.repeat(32)), 'the email hash is keyed, so a dictionary without the secret cannot reverse it');
assert.throws(() => emailHash('person@example.com'), /secret/);
assert.deepEqual(p.stats(), { participants: 1, email_wallets: 1, open_challenges: 0, session_ttl_seconds: 7 * 24 * 3600 });
assert.equal(p.recent()[0].wallet, wallet); assert.equal('email_hash' in p.recent()[0], false, 'hashes never leave the module');
// a challenge can name the host the user actually sees; verification rebuilds that exact message
let seen = null; const q = createParticipants({ ...opts, verifySignature: async (message) => { seen = message; return wallet; } });
const c4 = q.challenge(wallet, { domain: 'other.test:8123', uri: 'http://other.test:8123/account' });
assert.match(c4.message, /^other\.test:8123 wants you/); assert.equal((await q.verify({ address: wallet, signature: sig, nonce: c4.nonce })).ok, true); assert.match(seen, /URI: http:\/\/other\.test:8123\/account/); q.close();
// admit(): a provider-verified wallet gets a session and a row without a challenge
const admitted = p.admit({ address: other.toUpperCase().replace('0X', '0x'), method: 'privy', provider: 'privy', email: 'x@y.z', providerUserId: 'did:privy:1' });
assert.equal(admitted.ok, true); assert.equal(admitted.participant.wallet, other); assert.equal(admitted.participant.method, 'privy'); assert.equal(admitted.participant.has_email, true); assert.equal(p.resolve(admitted.session).wallet, other);
assert.equal(p.admit({ address: 'nope' }).status, 400); assert.equal(p.admit({ address: other, method: 'magic' }).status, 400);
assert.equal(p.stats().participants, 2); assert.equal(p.stats().email_wallets, 2, 'privy sign-ins count as email wallets');
// expired challenge and bounded challenge table
const c3 = p.challenge(wallet); clock += 301;
assert.match((await p.verify({ address: wallet, signature: sig, nonce: c3.nonce })).error, /expired/);
const small = createParticipants({ ...opts, maxChallenges: 2 }); small.challenge(wallet); small.challenge(wallet);
const newest = small.challenge(wallet); assert.equal(newest.ok, true, 'a full challenge table evicts the oldest instead of locking everyone out');
assert.equal(small.stats().open_challenges, 2); small.close();
// logout revokes: every session issued before revoke() stops resolving, a new sign-in works again
const r1 = p.admit({ address: wallet, method: 'privy' }), r2 = p.admit({ address: wallet, method: 'privy' });
assert.equal(p.resolve(r1.session).wallet, wallet);
assert.equal(p.revoke(r1.session), true);
assert.equal(p.resolve(r1.session), null, 'a logged-out session no longer resolves');
assert.equal(p.resolve(r2.session), null, 'logout revokes every session of that wallet');
assert.equal(p.revoke('garbage'), false);
assert.equal(p.resolve(p.admit({ address: wallet, method: 'privy' }).session).wallet, wallet, 'signing in again issues a working session');
p.close();
console.log('participants: server-authored challenge, bound and single-use verification, HMAC sessions with expiry, keyed email hashes, revocable sessions and bounded challenges passed');
