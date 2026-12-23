import { randomBytes } from 'node:crypto';

const requiredSteps = ['fetchDigest', 'verifyCode', 'verifyEnclave', 'compareMeasurements', 'verifyCertificate'];

// This summarizes the SDK's result; it is not a standalone quote verifier.
function verifiedRouter(document) {
  if (document?.securityVerified !== true || document.configRepo !== 'tinfoilsh/confidential-model-router'
    || document.verifier?.name !== '@tinfoilsh/verifier' || document.verifier?.version !== '1.4.0'
    || requiredSteps.some(step => document.steps?.[step]?.status !== 'success')
    || typeof document.hpkePublicKey !== 'string' || !document.hpkePublicKey
    || typeof document.releaseDigest !== 'string' || !document.releaseDigest
    || typeof document.verifiedAt !== 'string' || !Number.isFinite(Date.parse(document.verifiedAt))) {
    throw Error('Confidential router verification did not pass');
  }
  return {
    status: 'verified', scope: 'router', transport: 'encrypted-to-attested-router',
    configRepo: document.configRepo, releaseDigest: document.releaseDigest,
    codeFingerprint: document.codeFingerprint, enclaveFingerprint: document.enclaveFingerprint,
    verifiedAt: document.verifiedAt, verifier: { ...document.verifier },
    note: 'This receipt verifies the router and encrypted transport, not a per-request model attestation. Local chat storage and local inspection are outside the enclave.',
  };
}

async function officialClient() {
  let sdk;
  try { sdk = await import('tinfoil'); }
  catch { throw Error('Install the optional tinfoil@1.4.0 package to use confidential inference'); }
  return new sdk.SecureClient({ transport: 'ehbp', userCacheSecret: randomBytes(32).toString('hex') });
}

/** Verify a public router without sending a prompt or API credential. */
export async function verifyTinfoilRouter() {
  const client = await officialClient();
  await client.ready();
  return verifiedRouter(client.getVerificationDocument());
}

/**
 * Bind calls to the same verified SDK client. `clientFactory` is a trusted host
 * dependency seam, never an option derived from a request or model response.
 */
export function createTinfoilCall({ apiKey, model, clientFactory = officialClient }) {
  if (typeof apiKey !== 'string' || !apiKey.trim()) throw Error('A confidential provider API key is required');
  if (typeof model !== 'string' || !/^[a-z0-9][a-z0-9._-]{0,99}$/i.test(model)) throw Error('A valid confidential model is required');
  if (typeof clientFactory !== 'function') throw Error('A trusted confidential client factory is required');
  return async (input, { signal } = {}) => {
    if (!Array.isArray(input?.messages) || !input.messages.length || input.tools?.length
      || input.messages.some(m => !['system', 'user', 'assistant'].includes(m?.role) || typeof m.content !== 'string')) {
      throw Error('Confidential calls accept text messages without tools');
    }
    signal?.throwIfAborted();
    const client = await clientFactory();
    await client.ready();
    verifiedRouter(client.getVerificationDocument());
    signal?.throwIfAborted();
    const response = await client.fetch('/v1/chat/completions', {
      method: 'POST', signal,
      headers: { 'content-type': 'application/json', authorization: `Bearer ${apiKey}` },
      body: JSON.stringify({ model, messages: input.messages, stream: false }),
    });
    if (!response.ok) throw Error(`Confidential provider returned HTTP ${response.status}`);
    const body = await response.json();
    const receipt = verifiedRouter(client.getVerificationDocument());
    const message = body?.choices?.[0]?.message;
    if (typeof message?.content !== 'string' || !message.content.trim() || message.tool_calls?.length) {
      throw Error('Confidential provider returned no text answer');
    }
    return { role: 'assistant', content: message.content, tool_calls: [], attestation: receipt, usage: body.usage ?? null };
  };
}
