// Verifies Privy identity tokens (ES256 JWTs) with the app's verification key
// from the Privy dashboard, using Node's own crypto: no network, no secret.
// Claims per docs.privy.io/user-management/users/identity-tokens: iss "privy.io",
// aud = app id, sub = the user's Privy DID, exp ~1 h, and `linked_accounts`, a
// stringified array of the user's accounts (wallets, email, ...).
import { createPublicKey, verify as verifySignature } from 'node:crypto';
const ADDRESS = /^0x[0-9a-f]{40}$/i;
const decode = part => Buffer.from(String(part).replace(/-/g, '+').replace(/_/g, '/'), 'base64');

/** Accepts the dashboard's PEM (SPKI, "\n" may be escaped) or a JWK JSON object/string. Returns a KeyObject. */
export function parseVerificationKey(raw) {
  if (!raw) throw new TypeError('verification key is required');
  const text = typeof raw === 'string' ? raw.trim() : raw;
  if (typeof text === 'string' && text.startsWith('{')) return createPublicKey({ key: JSON.parse(text), format: 'jwk' });
  if (typeof text === 'object') return createPublicKey({ key: text, format: 'jwk' });
  const pem = text.replace(/\\n/g, '\n');
  if (!/^-----BEGIN PUBLIC KEY-----/.test(pem)) throw new TypeError('verification key must be an SPKI PEM or a JWK');
  const key = createPublicKey(pem);
  if (key.asymmetricKeyType !== 'ec' || key.asymmetricKeyDetails?.namedCurve !== 'prime256v1') throw new TypeError('verification key must be a P-256 EC key (ES256)');
  return key;
}

function accountsOf(payload) {
  let raw = payload.linked_accounts;
  if (typeof raw === 'string') { try { raw = JSON.parse(raw); } catch { raw = []; } }
  return Array.isArray(raw) ? raw.filter(a => a && typeof a === 'object') : [];
}

/** Returns {ok:true, user_id, wallets, email, issued_at, expires_at} or {ok:false, error, status}. */
export function verifyPrivyIdentityToken(token, { appId, key, now = () => Math.floor(Date.now() / 1000), clockSkewSeconds = 60 } = {}) {
  if (!appId || !key) throw new TypeError('appId and key are required');
  const fail = (error, status = 401) => ({ ok: false, error, status });
  if (typeof token !== 'string' || token.length > 16_384) return fail('identity token must be a string', 400);
  const parts = token.split('.');
  if (parts.length !== 3) return fail('identity token is not a JWT', 400);
  let header, payload;
  try { header = JSON.parse(decode(parts[0]).toString('utf8')); payload = JSON.parse(decode(parts[1]).toString('utf8')); } catch { return fail('identity token is not decodable', 400); }
  if (header?.alg !== 'ES256') return fail('identity token must be signed with ES256');
  let valid = false;
  try { valid = verifySignature('sha256', Buffer.from(`${parts[0]}.${parts[1]}`, 'utf8'), { key, dsaEncoding: 'ieee-p1363' }, decode(parts[2])); } catch { valid = false; }
  if (!valid) return fail('identity token signature is invalid');
  const time = now();
  if (payload.iss !== 'privy.io') return fail('identity token issuer is not privy.io');
  const audiences = Array.isArray(payload.aud) ? payload.aud : [payload.aud];
  if (!audiences.includes(appId)) return fail('identity token is for another app');
  if (typeof payload.sub !== 'string' || !payload.sub.startsWith('did:privy:')) return fail('identity token has no Privy user');
  if (!Number.isFinite(payload.exp) || payload.exp <= time - clockSkewSeconds) return fail('identity token expired');
  if (Number.isFinite(payload.iat) && payload.iat > time + clockSkewSeconds) return fail('identity token issued in the future');
  const wallets = [], emails = [];
  for (const account of accountsOf(payload)) {
    const type = account.type, address = typeof account.address === 'string' ? account.address : null;
    if (type === 'wallet' && address && ADDRESS.test(address) && ['ethereum', undefined].includes(account.chain_type ?? account.chainType)) {
      const client = account.wallet_client_type ?? account.walletClientType ?? null, connector = account.connector_type ?? account.connectorType ?? null;
      wallets.push({ address: address.toLowerCase(), embedded: client === 'privy' || connector === 'embedded', client, connector });
    }
    if (type === 'email' && address && address.includes('@')) emails.push(address);
  }
  return { ok: true, user_id: payload.sub, wallets, email: emails[0] ?? null, issued_at: payload.iat ?? null, expires_at: payload.exp };
}
