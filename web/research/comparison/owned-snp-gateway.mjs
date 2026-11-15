import { createServer } from 'node:https';
import { request as httpRequest } from 'node:http';
import { readFileSync } from 'node:fs';
import { spawn } from 'node:child_process';
import { timingSafeEqual } from 'node:crypto';
import { isAbsolute } from 'node:path';

const MAX_BODY = 2 * 1024 * 1024;

function readJSON(stream, limit) {
  return new Promise((resolve, reject) => {
    let size = 0; const chunks = [];
    stream.on('data', chunk => { size += chunk.length; if (size > limit) stream.destroy(Error('Request too large')); else chunks.push(chunk); });
    stream.on('error', reject);
    stream.on('end', () => { try { resolve(JSON.parse(Buffer.concat(chunks).toString('utf8'))); } catch { reject(Error('Invalid JSON')); } });
  });
}

function quote(binary, certPath, nonce, signal) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, ['--cert', certPath], { stdio: ['pipe', 'pipe', 'ignore'], signal, timeout: 35000 });
    child.on('error', reject); child.stdin.on('error', () => {});
    const response = readJSON(child.stdout, 1400000);
    child.on('close', async code => {
      if (code !== 0) return reject(Error('Guest quote unavailable'));
      try { resolve(await response); } catch (error) { reject(error); }
    });
    // Attach a rejection handler immediately while waiting for the process.
    response.catch(() => {});
    child.stdin.end(JSON.stringify({ nonce }));
  });
}

function inference(origin, body, signal) {
  return new Promise((resolve, reject) => {
    const req = httpRequest(new URL('/v1/chat/completions', origin), { method: 'POST', headers: { 'content-type': 'application/json' }, signal }, async res => {
      if (res.statusCode !== 200) { res.resume(); return reject(Error('Local inference unavailable')); }
      try { resolve(await readJSON(res, MAX_BODY)); } catch (error) { reject(error); }
    });
    req.on('error', reject); req.end(JSON.stringify(body));
  });
}

/** Host-provided paths, credential and seams must never come from HTTP input. */
export function createOwnedSnpGateway({ certPath, keyPath, quoteBinary, apiKey, allowedModels, inferenceOrigin, maxOutputTokens, issueQuote = quote }) {
  const upstream = new URL(inferenceOrigin);
  if (upstream.protocol !== 'http:' || upstream.hostname !== '127.0.0.1' || upstream.username || upstream.password || upstream.pathname !== '/' || upstream.search || upstream.hash) throw Error('Inference must use an explicit loopback HTTP origin');
  if (![certPath, keyPath, quoteBinary].every(p => typeof p === 'string' && isAbsolute(p)) || typeof apiKey !== 'string' || Buffer.byteLength(apiKey) < 32 || /[\r\n]/.test(apiKey) || !Array.isArray(allowedModels) || !allowedModels.length || allowedModels.some(model => typeof model !== 'string' || !/^[\w.-]{1,100}$/.test(model)) || typeof issueQuote !== 'function') throw Error('Gateway needs local TLS and quote paths, a credential, and allowed models');
  if (!Number.isSafeInteger(maxOutputTokens) || maxOutputTokens < 1) throw Error('Gateway needs a positive output token bound');
  const expected = Buffer.from(`Bearer ${apiKey}`);
  const models = new Set(allowedModels);
  return createServer({ cert: readFileSync(certPath), key: readFileSync(keyPath), minVersion: 'TLSv1.3' }, async (req, res) => {
    const send = (status, value) => { if (!res.destroyed) res.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' }).end(JSON.stringify(value)); };
    const controller = new AbortController(); res.on('close', () => { if (!res.writableEnded) controller.abort(); });
    try {
      if (req.method !== 'POST' || !['/v1/attestation', '/v1/chat/completions'].includes(req.url)) { req.resume(); return send(404, { error: 'Not found' }); }
      if (req.url === '/v1/attestation') {
        const body = await readJSON(req, 4096);
        if (!body || Object.keys(body).length !== 1 || typeof body.nonce !== 'string' || !/^[a-f0-9]{64}$/i.test(body.nonce)) return send(400, { error: 'Invalid challenge' });
        const report = await issueQuote(quoteBinary, certPath, body.nonce, controller.signal);
        if (typeof report?.attestation !== 'string' || report.attestation.length > 1400000 || !/^[a-z0-9+/]+={0,2}$/i.test(report.attestation)) throw Error('Invalid guest quote');
        return send(200, { attestation: report.attestation });
      }
      const supplied = Buffer.from(req.headers.authorization || '');
      if (supplied.length !== expected.length || !timingSafeEqual(supplied, expected)) { req.resume(); return send(401, { error: 'Unauthorized' }); }
      const body = await readJSON(req, MAX_BODY);
      if (!body || typeof body.model !== 'string' || !models.has(body.model) || !Number.isSafeInteger(body.max_tokens) || body.max_tokens < 1 || body.max_tokens > maxOutputTokens || body.stream !== false || !Array.isArray(body.messages) || !body.messages.length || body.messages.some(m => !['system', 'user', 'assistant'].includes(m?.role) || typeof m.content !== 'string')) return send(400, { error: 'Invalid inference request' });
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(60000)]);
      const messages = body.messages.map(({ role, content }) => ({ role, content }));
      return send(200, await inference(upstream, { model: body.model, messages, max_tokens: body.max_tokens, stream: false }, signal));
    } catch { return send(503, { error: 'Guest service unavailable' }); }
  });
}
