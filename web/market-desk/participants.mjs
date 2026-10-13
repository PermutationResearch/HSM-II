// Participants: a wallet that proved control of its key by signing a challenge
// gets a session and a registry row. Works the same whether the wallet is an
// injected extension or an embedded wallet created from an email: both sign
// the same EIP-4361 style message. The platform never holds keys, never
// receives an email address in clear (only a hash, when a provider reports
// one), and never signs on anyone's behalf.
import { randomBytes, createHmac, timingSafeEqual } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
const ADDRESS = /^0x[0-9a-f]{40}$/i, NONCE = /^[a-z0-9]{16,64}$/, METHODS = new Set(['injected', 'email', 'privy']);
const finite = v => typeof v === 'number' && Number.isFinite(v);
const b64 = buf => Buffer.from(buf).toString('base64url');

/** EIP-4361 message text. Every field is authored by the server; the client signs it verbatim. */
export function buildSignInMessage({ domain, address, uri, chainId = 4663, nonce, issuedAt, expirationTime, statement }) {
  if (!domain || !uri || !ADDRESS.test(address || '') || !NONCE.test(nonce || '')) throw new TypeError('sign-in message needs domain, uri, address and nonce');
  return [`${domain} wants you to sign in with your Ethereum account:`, address, '', statement, '', `URI: ${uri}`, 'Version: 1', `Chain ID: ${chainId}`, `Nonce: ${nonce}`, `Issued At: ${issuedAt}`, `Expiration Time: ${expirationTime}`].join('\n');
}
// Keyed with the server secret: a bare SHA-256 of an address is reversible with an email dictionary.
export const emailHash = (email, key) => {
  if (typeof email !== 'string' || !email.includes('@')) return null;
  if (!key) throw new TypeError('emailHash needs the server secret');
  return createHmac('sha256', `email-hash:${key}`).update(email.trim().toLowerCase()).digest('hex');
};

export function createParticipants({ path = ':memory:', secret, verifySignature, domain, uri, chainId = 4663,
  statement = 'Sign in to Robinhood Trenches. This signature proves you control this wallet; it never moves funds and never grants the site any access to them.',
  challengeTtlSeconds = 300, sessionTtlSeconds = 7 * 24 * 3600, maxChallenges = 10_000, now = () => Math.floor(Date.now() / 1000) } = {}) {
  if (!secret || Buffer.byteLength(String(secret)) < 32) throw new TypeError('participants need a secret of at least 32 bytes');
  if (typeof verifySignature !== 'function') throw new TypeError('verifySignature(message, signature) -> recovered address is required');
  if (!domain || !uri) throw new TypeError('domain and uri are required');
  const db = new DatabaseSync(path);
  db.exec(`CREATE TABLE IF NOT EXISTS participants (wallet TEXT PRIMARY KEY, first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL, logins INTEGER NOT NULL DEFAULT 0, method TEXT NOT NULL, provider TEXT, email_hash TEXT);
    CREATE INDEX IF NOT EXISTS participants_last_seen ON participants(last_seen);`);
  // Sessions are HMAC tokens carrying the wallet's session epoch; bumping the epoch (logout) revokes every token issued before.
  if (!db.prepare('PRAGMA table_info(participants)').all().some(c => c.name === 'session_epoch')) db.exec('ALTER TABLE participants ADD COLUMN session_epoch INTEGER NOT NULL DEFAULT 0');
  const upsert = db.prepare(`INSERT INTO participants (wallet, first_seen, last_seen, logins, method, provider, email_hash) VALUES (?, ?, ?, 1, ?, ?, ?)
    ON CONFLICT(wallet) DO UPDATE SET last_seen = excluded.last_seen, logins = logins + 1, method = excluded.method, provider = COALESCE(excluded.provider, provider), email_hash = COALESCE(excluded.email_hash, email_hash)`);
  const select = db.prepare('SELECT wallet, first_seen, last_seen, logins, method, provider, email_hash, session_epoch FROM participants WHERE wallet = ?');
  const bumpEpoch = db.prepare('UPDATE participants SET session_epoch = session_epoch + 1 WHERE wallet = ?');
  const recentRows = db.prepare('SELECT wallet, first_seen, last_seen, logins, method, provider FROM participants ORDER BY last_seen DESC LIMIT ?');
  const countRows = db.prepare('SELECT COUNT(*) AS n, SUM(CASE WHEN method = ? THEN 1 ELSE 0 END) AS by_method FROM participants');
  const challenges = new Map(); // nonce -> { address, issued, expires }
  const iso = seconds => new Date(seconds * 1000).toISOString();
  const row = r => r ? { wallet: r.wallet, first_seen: r.first_seen, last_seen: r.last_seen, logins: r.logins, method: r.method, provider: r.provider ?? null, has_email: Boolean(r.email_hash) } : null;
  function sweep(time) { for (const [nonce, c] of challenges) if (c.expires <= time) challenges.delete(nonce); }
  function challenge(address, { domain: challengeDomain = domain, uri: challengeUri = uri } = {}) {
    const time = now();
    if (!ADDRESS.test(address || '')) return { ok: false, error: 'address must be a 20-byte hex address' };
    sweep(time);
    // Full table: evict the oldest open challenge rather than refusing everyone (a flood then degrades, never locks out).
    while (challenges.size >= maxChallenges) challenges.delete(challenges.keys().next().value);
    const nonce = b64(randomBytes(18)).replace(/[^a-z0-9]/gi, '').toLowerCase().slice(0, 20).padEnd(16, '0');
    const wallet = address.toLowerCase(), issued = time, expires = time + challengeTtlSeconds;
    challenges.set(nonce, { address: wallet, issued, expires, domain: String(challengeDomain).slice(0, 253), uri: String(challengeUri).slice(0, 2048) });
    return { ok: true, nonce, expires_at: expires, message: buildSignInMessage({ domain: challengeDomain, uri: challengeUri, chainId, address: wallet, nonce, issuedAt: iso(issued), expirationTime: iso(expires), statement }) };
  }
  function sign(wallet, issued, epoch) { return createHmac('sha256', String(secret)).update(`${wallet}.${issued}.${epoch}`).digest('base64url'); }
  function issueSession(wallet) { const issued = now(), epoch = select.get(wallet)?.session_epoch ?? 0; return `${wallet}.${issued}.${epoch}.${sign(wallet, issued, epoch)}`; }
  function resolve(token) {
    if (typeof token !== 'string') return null;
    const [wallet, issuedText, epochText, mac, extra] = token.split('.');
    const issued = Number(issuedText), epoch = Number(epochText);
    if (extra !== undefined || !ADDRESS.test(wallet || '') || !Number.isInteger(issued) || !Number.isInteger(epoch) || !mac) return null;
    const expected = Buffer.from(sign(wallet, issued, epoch)), given = Buffer.from(String(mac));
    if (expected.length !== given.length || !timingSafeEqual(expected, given)) return null;
    if (now() - issued > sessionTtlSeconds || issued > now() + 60) return null;
    const stored = select.get(wallet);
    if (!stored || stored.session_epoch !== epoch) return null;
    return row(stored);
  }
  /** Logout: every session issued to this wallet so far stops resolving. */
  function revoke(token) {
    const current = resolve(token);
    if (!current) return false;
    bumpEpoch.run(current.wallet);
    return true;
  }
  async function verify({ address, signature, nonce, method = 'injected', provider = null, email = null } = {}) {
    const time = now();
    if (!ADDRESS.test(address || '')) return { ok: false, status: 400, error: 'address must be a 20-byte hex address' };
    if (!NONCE.test(nonce || '')) return { ok: false, status: 400, error: 'unknown challenge' };
    if (!METHODS.has(method)) return { ok: false, status: 400, error: 'unknown sign-in method' };
    if (typeof signature !== 'string' || !/^0x[0-9a-f]{130}$/i.test(signature)) return { ok: false, status: 400, error: 'signature must be 65 bytes of hex' };
    const wallet = address.toLowerCase(), open = challenges.get(nonce);
    if (!open || open.address !== wallet) return { ok: false, status: 400, error: 'unknown challenge' };
    if (open.expires <= time) { sweep(time); return { ok: false, status: 400, error: 'challenge expired' }; }
    const message = buildSignInMessage({ domain: open.domain, uri: open.uri, chainId, address: wallet, nonce, issuedAt: iso(open.issued), expirationTime: iso(open.expires), statement });
    let recovered = null;
    try { recovered = String(await verifySignature(message, signature) || '').toLowerCase(); } catch { recovered = null; }
    if (recovered !== wallet) return { ok: false, status: 401, error: 'signature does not match the wallet' };
    challenges.delete(nonce); // one signature, one session: a replayed challenge fails
    upsert.run(wallet, time, time, method, typeof provider === 'string' ? provider.slice(0, 64) : null, emailHash(email, secret));
    return { ok: true, session: issueSession(wallet), participant: row(select.get(wallet)) };
  }
  /** A wallet proven by a trusted identity provider (Privy identity token) gets a session without a challenge. */
  function admit({ address, method = 'privy', provider = 'privy', email = null, providerUserId = null } = {}) {
    if (!ADDRESS.test(address || '')) return { ok: false, status: 400, error: 'address must be a 20-byte hex address' };
    if (!METHODS.has(method)) return { ok: false, status: 400, error: 'unknown sign-in method' };
    const wallet = address.toLowerCase(), time = now();
    upsert.run(wallet, time, time, method, typeof provider === 'string' ? provider.slice(0, 64) : null, emailHash(email, secret));
    return { ok: true, session: issueSession(wallet), participant: row(select.get(wallet)), provider_user_id: typeof providerUserId === 'string' ? providerUserId.slice(0, 128) : null };
  }
  return {
    challenge, verify, resolve, revoke, admit,
    get: wallet => ADDRESS.test(wallet || '') ? row(select.get(wallet.toLowerCase())) : null,
    recent: (limit = 20) => recentRows.all(Math.max(1, Math.min(200, limit))).map(row),
    stats: () => { const r = countRows.get('email'), pv = countRows.get('privy'); return { participants: r.n, email_wallets: (r.by_method || 0) + (pv.by_method || 0), open_challenges: challenges.size, session_ttl_seconds: sessionTtlSeconds }; },
    sessionTtlSeconds, close: () => db.close(),
  };
}
