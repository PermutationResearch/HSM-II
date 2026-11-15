import { randomBytes, createHash, timingSafeEqual, X509Certificate } from 'node:crypto';
import { request } from 'node:https';
import { checkServerIdentity } from 'node:tls';
import { spawn } from 'node:child_process';
import { isAbsolute } from 'node:path';

const MAX_RESPONSE = 2 * 1024 * 1024;
const spkiHash = raw => createHash('sha256').update(new X509Certificate(raw).publicKey.export({ type: 'spki', format: 'der' })).digest();

// The caller supplies a trusted origin and CA. No redirect or proxy is used.
function post(origin, path, body, { ca, expectedKey, authorization, signal }) {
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
    req.end(JSON.stringify(body));
  });
}

function runVerifier(binary, payload, signal) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, [], { stdio: ['pipe', 'pipe', 'ignore'], signal, timeout: 35000 });
    let output = ''; let overflow = false;
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', chunk => { output += chunk; if (output.length > 4096) { overflow = true; child.kill(); } });
    child.on('error', reject);
    child.stdin.on('error', () => {});
    child.on('close', code => {
      if (code !== 0 || overflow) return reject(Error('AMD attestation verification failed'));
      try { resolve(JSON.parse(output)); } catch { reject(Error('AMD verifier returned invalid output')); }
    });
    child.stdin.end(JSON.stringify(payload));
  });
}

/** Host configuration and verifier are trusted code, never request data. */
export function createOwnedSnpCall({ origin, ca, apiKey, model, policy, maxOutputTokens, verifierPath, verifyEvidence = runVerifier }) {
  const url = new URL(origin);
  if (url.protocol !== 'https:' || url.username || url.password || url.pathname !== '/' || url.search || url.hash) throw Error('Owned inference needs a trusted HTTPS origin');
  if (typeof verifierPath !== 'string' || !isAbsolute(verifierPath) || typeof apiKey !== 'string' || !apiKey.trim() || /[\r\n]/.test(apiKey) || !/^[\w.-]{1,100}$/.test(model || '') || !/^[a-f\d]{96}$/i.test(policy?.measurement || '') || typeof policy?.minimum_tcb !== 'string' || !/^[1-9]\d{0,19}$/.test(policy.minimum_tcb) || typeof policy?.minimum_launch_tcb !== 'string' || !/^[1-9]\d{0,19}$/.test(policy.minimum_launch_tcb)) throw Error('Owned inference needs a verifier, credential, model, measurement and explicit TCB policy');
  if (!Number.isSafeInteger(maxOutputTokens) || maxOutputTokens < 1) throw Error('Owned inference needs a positive output token bound');
  return async (input, { signal } = {}) => {
    if (!Array.isArray(input?.messages) || !input.messages.length || input.tools?.length || input.messages.some(m => !['system', 'user', 'assistant'].includes(m?.role) || typeof m.content !== 'string')) throw Error('Owned inference accepts text messages without tools');
    signal = signal ? AbortSignal.any([signal, AbortSignal.timeout(60000)]) : AbortSignal.timeout(60000);
    const nonce = randomBytes(32).toString('hex');
    const attested = await post(url, '/v1/attestation', { nonce }, { ca, signal });
    if (typeof attested.body?.attestation !== 'string' || attested.body.attestation.length > 1400000) throw Error('Missing AMD attestation');
    const result = await verifyEvidence(verifierPath, { attestation: attested.body.attestation, nonce, tls_key_sha256: attested.key.toString('hex'), measurement: policy.measurement, minimum_tcb: policy.minimum_tcb, minimum_launch_tcb: policy.minimum_launch_tcb }, signal);
    if (result?.status !== 'verified' || result.scope !== 'amd-sev-snp-cpu' || result.measurement !== policy.measurement) throw Error('AMD attestation verification failed');
    const messages = input.messages.map(({ role, content }) => ({ role, content }));
    const answer = await post(url, '/v1/chat/completions', { model, messages, max_tokens: maxOutputTokens, stream: false }, { ca, expectedKey: attested.key, authorization: `Bearer ${apiKey}`, signal });
    const choice = answer.body?.choices?.[0];
    const content = choice?.message?.content;
    if (typeof content !== 'string' || !content.trim() || choice.message.tool_calls?.length || (choice.finish_reason && choice.finish_reason !== 'stop')) throw Error('Owned inference returned no complete text answer');
    return { role: 'assistant', content, tool_calls: [], usage: answer.body.usage ?? null, attestation: { status: 'verified', scope: 'cpu', transport: 'encrypted-to-attested-cpu', verifiedAt: new Date().toISOString(), note: 'AMD CPU launch measurement and TLS key were checked. GPU, model weights and the answer are not verified.' } };
  };
}
