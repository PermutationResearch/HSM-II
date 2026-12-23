import { randomBytes, createHash, timingSafeEqual, X509Certificate } from 'node:crypto';
import { request } from 'node:https';
import { checkServerIdentity } from 'node:tls';
import { isAbsolute } from 'node:path';
import { RECEIPT_VERSION, assertAnswerSignature, assertPolicy, sha256Hex, verifySnpEvidence } from './owned-snp-receipt.mjs';

const MAX_RESPONSE = 2 * 1024 * 1024;
const spkiHash = raw => createHash('sha256').update(new X509Certificate(raw).publicKey.export({ type: 'spki', format: 'der' })).digest();

// The caller supplies a trusted origin and CA. No redirect or proxy is used.
// `payload` is the exact request body, so the caller can hash what was sent.
function post(origin, path, payload, { ca, expectedKey, authorization, signal }) {
  return new Promise((resolve, reject) => {
    const req = request(new URL(path, origin), {
      method: 'POST', ca, minVersion: 'TLSv1.3', agent: false, signal,
      headers: { 'content-type': 'application/json', ...(authorization ? { authorization } : {}) },
      checkServerIdentity(host, cert) {
        const err = checkServerIdentity(host, cert);
        if (err) return err;
        if (expectedKey && (!cert.raw || !timingSafeEqual(expectedKey, spkiHash(cert.raw)))) return Error('Attested TLS key changed');
      },
    }, res => {
      let key;
      try { key = spkiHash(res.socket.getPeerCertificate().raw); } catch { req.destroy(Error('TLS peer certificate unavailable')); return; }
      const chunks = []; let size = 0;
      res.on('data', chunk => { size += chunk.length; if (size > MAX_RESPONSE) req.destroy(Error('Response too large')); else chunks.push(chunk); });
      res.on('error', reject);
      res.on('end', () => {
        if (res.statusCode !== 200) return reject(Error(`Owned inference returned HTTP ${res.statusCode}`));
        try { resolve({ key, body: JSON.parse(Buffer.concat(chunks).toString('utf8')) }); }
        catch { reject(Error('Owned inference returned invalid JSON')); }
      });
    });
    req.on('error', reject);
    req.end(payload);
  });
}

function assertOrigin(origin) {
  const url = new URL(origin);
  if (url.protocol !== 'https:' || url.username || url.password || url.pathname !== '/' || url.search || url.hash) throw Error('Owned inference needs a trusted HTTPS origin');
  return url;
}

/**
 * Ask the guest for a quote over `nonce`. The TLS key hash is what this
 * connection saw; the attestation and answer key are the server's claims and
 * prove nothing until `verifySnpEvidence` accepts them.
 */
export async function fetchOwnedSnpEvidence({ origin, ca, nonce, signal }) {
  const attested = await post(assertOrigin(origin), '/v1/attestation', JSON.stringify({ nonce }), { ca, signal });
  return { key: attested.key, evidence: { attestation: attested.body?.attestation, nonce, tls_key_sha256: attested.key.toString('hex'), answer_key: attested.body?.answer_key } };
}

/** Host configuration and verifier are trusted code, never request data. */
export function createOwnedSnpCall({ origin, ca, apiKey, model, policy, maxOutputTokens, verifierPath, verifyEvidence }) {
  const url = assertOrigin(origin);
  if (typeof verifierPath !== 'string' || !isAbsolute(verifierPath) || typeof apiKey !== 'string' || !apiKey.trim() || /[\r\n]/.test(apiKey) || !/^[\w.-]{1,100}$/.test(model || '')) throw Error('Owned inference needs a verifier, credential and model');
  assertPolicy(policy);
  if (!Number.isSafeInteger(maxOutputTokens) || maxOutputTokens < 1) throw Error('Owned inference needs a positive output token bound');
  return async (input, { signal } = {}) => {
    if (!Array.isArray(input?.messages) || !input.messages.length || input.tools?.length || input.messages.some(m => !['system', 'user', 'assistant'].includes(m?.role) || typeof m.content !== 'string')) throw Error('Owned inference accepts text messages without tools');
    signal = signal ? AbortSignal.any([signal, AbortSignal.timeout(60000)]) : AbortSignal.timeout(60000);
    const nonce = randomBytes(32).toString('hex');
    const { key, evidence } = await fetchOwnedSnpEvidence({ origin, ca, nonce, signal });
    await verifySnpEvidence({ evidence, policy, verifierPath, verifyEvidence, signal });
    const messages = input.messages.map(({ role, content }) => ({ role, content }));
    // The challenge rides in the request, so a signed answer belongs to this call alone.
    const payload = JSON.stringify({ model, messages, max_tokens: maxOutputTokens, stream: false, nonce });
    const answer = await post(url, '/v1/chat/completions', payload, { ca, expectedKey: key, authorization: `Bearer ${apiKey}`, signal });
    const choice = answer.body?.choices?.[0];
    const content = choice?.message?.content;
    if (typeof content !== 'string' || !content.trim() || choice.message.tool_calls?.length || (choice.finish_reason && choice.finish_reason !== 'stop')) throw Error('Owned inference returned no complete text answer');
    const signed = answer.body.owned_snp_answer;
    if (signed?.request_sha256 !== sha256Hex(payload) || signed.answer_sha256 !== sha256Hex(content)) throw Error('Answer signature does not cover this request and answer');
    const receipt = { version: RECEIPT_VERSION, scope: 'amd-sev-snp-cpu', measurement: policy.measurement, ...evidence, request_sha256: signed.request_sha256, answer_sha256: signed.answer_sha256, signed_at: signed.signed_at, signature: signed.signature };
    assertAnswerSignature(receipt);
    return { role: 'assistant', content, tool_calls: [], usage: answer.body.usage ?? null, receipt, attestation: { status: 'verified', scope: 'cpu', transport: 'encrypted-to-attested-cpu', verifiedAt: new Date().toISOString(), note: 'AMD CPU launch measurement and TLS key were checked, and the answer was signed by a key bound to that measurement. GPU and model weights are not verified.' } };
  };
}
