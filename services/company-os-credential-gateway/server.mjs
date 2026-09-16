import http from 'node:http';
import { open } from 'node:fs/promises';
import { constants as fsConstants } from 'node:fs';
import { Readable, Transform } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { timingSafeEqual } from 'node:crypto';
import { fileURLToPath } from 'node:url';

const PRODUCTION_UPSTREAM = 'https://openrouter.ai/api/v1';
const PUBLIC_PATHS = new Set(['/api/v1/models', '/api/v1/chat/completions', '/health']);
const REQUEST_HEADERS = new Set([
  'host', 'connection', 'content-length', 'transfer-encoding',
  'authorization', 'content-type', 'accept', 'accept-encoding', 'user-agent',
  // Fetch implementations may add these browser compatibility headers. They are
  // accepted at the edge but never forwarded upstream.
  'accept-language', 'sec-fetch-mode', 'sec-fetch-site', 'sec-fetch-dest',
  'idempotency-key', 'x-ai-prompt-cache', 'x-ai-prompt-cache-key',
]);
const RESPONSE_HEADERS = new Set(['content-type', 'cache-control', 'retry-after', 'x-request-id']);
const DEFAULTS = Object.freeze({
  host: '0.0.0.0',
  port: 3850,
  maxBodyBytes: 8 * 1024 * 1024,
  maxResponseBytes: 32 * 1024 * 1024,
  maxConcurrent: 16,
  requestTimeoutMs: 120_000,
  maxHeaderBytes: 16 * 1024,
});

const REDACTED = Buffer.from('[REDACTED]', 'utf8');
const PRODUCTION_BOUNDARY = 'openrouter-gateway-v1';

function fail(message, code = 'config_error') {
  const error = new Error(message);
  error.code = code;
  return error;
}

function safeLog(logger, event, fields = {}) {
  try {
    logger({ event, ...fields });
  } catch {
    // Logging must never change gateway behavior.
  }
}

function parsePort(value) {
  if (value === undefined || value === '') return DEFAULTS.port;
  if (!/^\d+$/.test(value)) throw fail('invalid port');
  const port = Number(value);
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw fail('invalid port');
  return port;
}

function validateLimit(value, name, { min = 1, max = 128 * 1024 * 1024 } = {}) {
  if (value === undefined) return undefined;
  if (!Number.isInteger(value) || value < min || value > max) throw fail(`invalid ${name}`);
  return value;
}

function validateUpstream(value, { production = false } = {}) {
  const candidate = value instanceof URL ? new URL(value.href) : new URL(value);
  if (candidate.username || candidate.password || candidate.search || candidate.hash) {
    throw fail('upstream credentials, query, and fragment are not allowed');
  }
  if (candidate.pathname !== '/api/v1') throw fail('upstream path must be /api/v1');
  if (candidate.port && candidate.port !== (candidate.protocol === 'https:' ? '443' : '80')) {
    // A local fixture must be explicit about its port; production has no port override.
    if (production || !['127.0.0.1', 'localhost', '[::1]', '::1'].includes(candidate.hostname)) {
      throw fail('unsupported upstream port');
    }
  }
  if (production) {
    if (candidate.href !== PRODUCTION_UPSTREAM) throw fail('production upstream is fixed');
    if (candidate.protocol !== 'https:' || candidate.hostname !== 'openrouter.ai' || candidate.port) {
      throw fail('production upstream must be https://openrouter.ai/api/v1');
    }
  } else if (candidate.protocol !== 'https:' && candidate.protocol !== 'http:') {
    throw fail('unsupported upstream protocol');
  } else if (candidate.protocol === 'http:' && !['127.0.0.1', 'localhost', '[::1]', '::1'].includes(candidate.hostname)) {
    throw fail('insecure upstream is limited to loopback fixtures');
  }
  return candidate;
}

function validateSecret(name, value) {
  if (typeof value !== 'string' || value.length < 1 || value.length > 64 * 1024) {
    throw fail(`invalid ${name}`);
  }
  if (/\r|\n/.test(value)) throw fail(`invalid ${name}`);
  return value;
}

function tokenMatches(expected, presented) {
  if (typeof presented !== 'string') return false;
  const actual = Buffer.from(presented, 'utf8');
  const expectedBytes = Buffer.from(expected, 'utf8');
  return actual.length === expectedBytes.length && timingSafeEqual(actual, expectedBytes);
}

function parseBearer(value) {
  if (Array.isArray(value) || typeof value !== 'string') return null;
  const match = /^Bearer ([^\s]+)$/.exec(value);
  return match?.[1] ?? null;
}

function safeForwardValue(value, maxLength = 256) {
  return typeof value === 'string' && value.length > 0 && value.length <= maxLength && /^[\x21-\x7e ]+$/.test(value)
    ? value
    : null;
}

function hasUpgrade(headers) {
  const connection = String(headers.connection ?? '').toLowerCase();
  return headers.upgrade !== undefined || connection.split(',').some((part) => part.trim() === 'upgrade');
}

function requestHeaderViolation(headers) {
  for (const name of Object.keys(headers)) {
    if (!REQUEST_HEADERS.has(name.toLowerCase())) return `header:${name.toLowerCase()}`;
  }
  return null;
}

function framingHeaderViolation(req) {
  const counts = new Map();
  for (let index = 0; index < req.rawHeaders.length; index += 2) {
    const name = req.rawHeaders[index].toLowerCase();
    counts.set(name, (counts.get(name) ?? 0) + 1);
  }
  for (const name of ['content-length', 'transfer-encoding', 'authorization', 'host']) {
    if ((counts.get(name) ?? 0) > 1) return 'duplicate-header';
  }
  if (counts.has('content-length') && counts.has('transfer-encoding')) return 'ambiguous-framing';
  return null;
}

function writeJson(res, status, body) {
  if (res.headersSent) return;
  const payload = JSON.stringify(body);
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'cache-control': 'no-store',
    'content-length': Buffer.byteLength(payload),
  });
  res.end(payload);
}

function findNeedleAt(buffer, index, needles) {
  for (const needle of needles) {
    if (index + needle.length <= buffer.length && buffer.subarray(index, index + needle.length).equals(needle)) {
      return needle;
    }
  }
  return null;
}

function firstCompleteNeedle(buffer, needles) {
  for (let index = 0; index < buffer.length; index += 1) {
    const needle = findNeedleAt(buffer, index, needles);
    if (needle) return { index, needle };
  }
  return null;
}

function firstPartialNeedle(buffer, needles) {
  for (let index = 0; index < buffer.length; index += 1) {
    const suffix = buffer.subarray(index);
    for (const needle of needles) {
      if (suffix.length < needle.length && needle.subarray(0, suffix.length).equals(suffix)) return index;
    }
  }
  return null;
}

function makeRedactor(secrets) {
  const needles = [...new Set(secrets.filter(Boolean).map((secret) => Buffer.from(secret, 'utf8').toString('hex')))]
    .map((hex) => Buffer.from(hex, 'hex'))
    .sort((a, b) => b.length - a.length);
  let pending = Buffer.alloc(0);
  function process(final = false) {
    const output = [];
    while (pending.length > 0) {
      const complete = firstCompleteNeedle(pending, needles);
      const partial = final ? null : firstPartialNeedle(pending, needles);
      if (complete && (partial === null || complete.index <= partial)) {
        if (complete.index > 0) output.push(pending.subarray(0, complete.index));
        output.push(REDACTED);
        pending = pending.subarray(complete.index + complete.needle.length);
        continue;
      }
      if (partial !== null) {
        if (partial > 0) output.push(pending.subarray(0, partial));
        pending = pending.subarray(partial);
        break;
      }
      output.push(pending);
      pending = Buffer.alloc(0);
    }
    return Buffer.concat(output);
  }
  return new Transform({
    transform(chunk, _encoding, callback) {
      try {
        pending = Buffer.concat([pending, Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk)]);
        callback(null, process(false));
      } catch (error) {
        callback(error);
      }
    },
    flush(callback) {
      try {
        callback(null, process(true));
      } catch (error) {
        callback(error);
      }
    },
  });
}

async function readBoundedBody(req, maxBytes, signal) {
  const chunks = [];
  let total = 0;
  let settled = false;
  return new Promise((resolve, reject) => {
    const onData = (chunk) => {
      if (settled) return;
      total += chunk.length;
      if (total > maxBytes) {
        finish(fail('request body too large', 'body_too_large'));
        req.resume();
        return;
      }
      chunks.push(chunk);
    };
    const onEnd = () => finish(null, Buffer.concat(chunks, total));
    const cleanup = () => {
      req.off('aborted', onAborted);
      req.off('error', onError);
      req.off('data', onData);
      req.off('end', onEnd);
      signal?.removeEventListener('abort', onSignal);
    };
    const finish = (error, result) => {
      if (settled) return;
      settled = true;
      cleanup();
      if (error) reject(error); else resolve(result);
    };
    const onAborted = () => finish(fail('request aborted', 'client_aborted'));
    const onError = () => finish(fail('request stream failed', 'request_error'));
    const onSignal = () => finish(fail('request timed out', 'timeout'));
    req.on('aborted', onAborted);
    req.on('error', onError);
    signal?.addEventListener('abort', onSignal, { once: true });
    req.on('data', onData);
    req.on('end', onEnd);
  });
}

function responseHeaders(upstreamResponse, redactValue) {
  const headers = {};
  for (const name of RESPONSE_HEADERS) {
    const value = upstreamResponse.headers.get(name);
    if (value !== null) headers[name] = redactValue(value);
  }
  return headers;
}

function redactString(value, secrets) {
  let result = value;
  for (const secret of secrets) {
    if (secret) result = result.split(secret).join('[REDACTED]');
  }
  return result;
}

export async function readCredentialFile(filePath, { name, minLength = 32, maxBytes = 4096 } = {}) {
  if (typeof filePath !== 'string' || !filePath || filePath.includes('\0')) throw fail(`invalid ${name ?? 'credential'} file`);
  let handle;
  try {
    handle = await open(filePath, fsConstants.O_RDONLY | (fsConstants.O_NOFOLLOW ?? 0));
  } catch {
    throw fail(`${name ?? 'credential'} file unavailable`);
  }
  try {
    const metadata = await handle.stat();
    const uid = process.getuid?.();
    const maxFileBytes = maxBytes + 1;
    if (!metadata.isFile() || (uid !== undefined && metadata.uid !== uid) || metadata.size < minLength || metadata.size > maxFileBytes || (metadata.mode & 0o077) !== 0) {
      throw fail(`${name ?? 'credential'} file is not a valid private regular file`);
    }
    const buffer = Buffer.allocUnsafe(maxFileBytes);
    const { bytesRead } = await handle.read(buffer, 0, buffer.length, 0);
    const finalMetadata = await handle.stat();
    if (bytesRead !== finalMetadata.size || finalMetadata.size > maxFileBytes) {
      throw fail(`${name ?? 'credential'} file changed while being read`);
    }
    let content = buffer.subarray(0, bytesRead);
    if (content.at(-1) === 0x0a) content = content.subarray(0, -1);
    if (content.length < minLength || content.length > maxBytes || content.some((byte) => byte < 0x21 || byte > 0x7e)) {
      throw fail(`${name ?? 'credential'} file has invalid contents`);
    }
    return validateSecret(name ?? 'credential', content.toString('ascii'));
  } catch (error) {
    if (error?.code === 'config_error') throw error;
    throw fail(`${name ?? 'credential'} file unavailable`);
  } finally {
    await handle.close().catch(() => {});
  }
}

export function loadProductionConfig(env = process.env) {
  for (const unsupported of ['HSM_CREDENTIAL_GATEWAY_UPSTREAM', 'HSM_CREDENTIAL_GATEWAY_KEY', 'HSM_CREDENTIAL_GATEWAY_TOKEN']) {
    if (env[unsupported] !== undefined) throw fail(`unsupported configuration: ${unsupported}`);
  }
  if (!env.HSM_CREDENTIAL_GATEWAY_KEY_FILE || !env.HSM_CREDENTIAL_GATEWAY_TOKEN_FILE) {
    throw fail('credential file configuration is required');
  }
  if (env.HSM_CREDENTIAL_BOUNDARY !== undefined && env.HSM_CREDENTIAL_BOUNDARY !== PRODUCTION_BOUNDARY) {
    throw fail('unsupported credential boundary');
  }
  return {
    keyFile: env.HSM_CREDENTIAL_GATEWAY_KEY_FILE,
    tokenFile: env.HSM_CREDENTIAL_GATEWAY_TOKEN_FILE,
    port: parsePort(env.HSM_CREDENTIAL_GATEWAY_PORT),
    host: '0.0.0.0',
    boundary: PRODUCTION_BOUNDARY,
    upstream: validateUpstream(PRODUCTION_UPSTREAM, { production: true }),
  };
}

export function createCredentialGateway(options = {}) {
  const production = options.production === true;
  const upstream = validateUpstream(options.upstream ?? PRODUCTION_UPSTREAM, { production });
  const key = validateSecret('upstream key', options.key);
  const token = validateSecret('gateway token', options.token);
  const config = {
    ...DEFAULTS,
    ...options,
    host: options.host ?? DEFAULTS.host,
    port: options.port ?? DEFAULTS.port,
    maxBodyBytes: options.maxBodyBytes ?? DEFAULTS.maxBodyBytes,
    maxResponseBytes: options.maxResponseBytes ?? DEFAULTS.maxResponseBytes,
    maxConcurrent: options.maxConcurrent ?? DEFAULTS.maxConcurrent,
    requestTimeoutMs: options.requestTimeoutMs ?? DEFAULTS.requestTimeoutMs,
  };
  validateLimit(config.maxBodyBytes, 'max body bytes');
  validateLimit(config.maxResponseBytes, 'max response bytes');
  validateLimit(config.maxConcurrent, 'max concurrency', { max: 1024 });
  validateLimit(config.requestTimeoutMs, 'request timeout', { max: 10 * 60 * 1000 });
  if (!Number.isInteger(config.port) || config.port < 0 || config.port > 65535) throw fail('invalid port');
  if (typeof config.host !== 'string' || !config.host) throw fail('invalid host');

  const logger = typeof options.logger === 'function' ? options.logger : () => {};
  const secrets = [key, token];
  const keyHeader = `Bearer ${key}`;
  let active = 0;
  const inFlight = new Set();

  function upstreamUrl(pathname) {
    return new URL(`${upstream.pathname}${pathname.slice('/api/v1'.length)}`, upstream.origin);
  }

  async function proxy(req, res) {
    const rawPath = req.url;
    if (!PUBLIC_PATHS.has(rawPath)) return writeJson(res, 404, { error: 'route_not_found' });
    if (hasUpgrade(req.headers)) return writeJson(res, 400, { error: 'upgrade_not_allowed' });
    const headerViolation = requestHeaderViolation(req.headers);
    if (headerViolation) {
      safeLog(logger, 'request_rejected', { reason: 'unsupported_header', status: 400 });
      return writeJson(res, 400, { error: 'unsupported_header' });
    }
    const framingViolation = framingHeaderViolation(req);
    if (framingViolation) return writeJson(res, 400, { error: framingViolation });
    if (rawPath === '/health') {
      if (req.method !== 'GET') return writeJson(res, 405, { error: 'method_not_allowed' });
      return writeJson(res, 200, { ready: true });
    }
    if ((rawPath === '/api/v1/models' && req.method !== 'GET') ||
        (rawPath === '/api/v1/chat/completions' && req.method !== 'POST')) {
      return writeJson(res, 404, { error: 'route_not_found' });
    }
    if (req.method !== 'GET' && req.method !== 'POST') return writeJson(res, 405, { error: 'method_not_allowed' });
    const presentedToken = parseBearer(req.headers.authorization);
    if (!tokenMatches(token, presentedToken)) {
      safeLog(logger, 'request_rejected', { reason: 'invalid_token', status: 401 });
      return writeJson(res, 401, { error: 'unauthorized' });
    }
    if (active >= config.maxConcurrent) {
      safeLog(logger, 'request_rejected', { reason: 'concurrency_limit', status: 503 });
      return writeJson(res, 503, { error: 'busy' });
    }
    if (req.method === 'POST' && rawPath === '/api/v1/chat/completions') {
      const contentType = String(req.headers['content-type'] ?? '').toLowerCase();
      if (!contentType.startsWith('application/json')) return writeJson(res, 415, { error: 'json_required' });
    }
    if (req.method === 'GET' && (req.headers['transfer-encoding'] !== undefined ||
        (req.headers['content-length'] !== undefined && req.headers['content-length'] !== '0'))) {
      return writeJson(res, 400, { error: 'body_not_allowed' });
    }

    active += 1;
    const controller = new AbortController();
    let timedOut = false;
    const timeout = setTimeout(() => { timedOut = true; controller.abort(); }, config.requestTimeoutMs);
    timeout.unref?.();
    const onClientClose = () => controller.abort();
    req.on('aborted', onClientClose);
    res.on('close', onClientClose);
    try {
      let body;
      if (req.method === 'POST') body = await readBoundedBody(req, config.maxBodyBytes, controller.signal);
      const headers = {
        authorization: keyHeader,
        accept: 'application/json',
        'accept-encoding': 'identity',
      };
      for (const name of ['idempotency-key', 'x-ai-prompt-cache', 'x-ai-prompt-cache-key']) {
        const value = safeForwardValue(req.headers[name]);
        if (req.headers[name] !== undefined && value === null) return writeJson(res, 400, { error: 'invalid_header' });
        if (value !== null) headers[name] = value;
      }
      if (req.method === 'POST') {
        headers['content-type'] = 'application/json';
        headers['content-length'] = String(body.length);
      }
      const upstreamResponse = await fetch(upstreamUrl(rawPath), {
        method: req.method,
        headers,
        body: req.method === 'POST' ? body : undefined,
        redirect: 'error',
        signal: controller.signal,
      });
      if (upstreamResponse.status >= 300 && upstreamResponse.status < 400) {
        safeLog(logger, 'upstream_rejected', { reason: 'redirect', status: 502 });
        await upstreamResponse.body?.cancel().catch(() => {});
        return writeJson(res, 502, { error: 'upstream_unavailable' });
      }
      const encoding = upstreamResponse.headers.get('content-encoding');
      if (encoding && encoding.toLowerCase() !== 'identity') {
        safeLog(logger, 'upstream_rejected', { reason: 'compressed_response', status: 502 });
        await upstreamResponse.body?.cancel().catch(() => {});
        return writeJson(res, 502, { error: 'upstream_unavailable' });
      }
      if (upstreamResponse.status >= 400) {
        safeLog(logger, 'upstream_rejected', { reason: 'upstream_status', status: 502 });
        await upstreamResponse.body?.cancel().catch(() => {});
        return writeJson(res, 502, { error: 'upstream_unavailable' });
      }
      const redact = (value) => redactString(value, secrets);
      const responseStatus = Number.isInteger(upstreamResponse.status) ? upstreamResponse.status : 502;
      const headersOut = responseHeaders(upstreamResponse, redact);
      delete headersOut['content-length'];
      if (!upstreamResponse.body) {
        res.writeHead(responseStatus, headersOut);
        return res.end();
      }
      res.writeHead(responseStatus, headersOut);
      const source = Readable.fromWeb(upstreamResponse.body);
      let responseBytes = 0;
      const limit = new Transform({
        transform(chunk, _encoding, callback) {
          responseBytes += chunk.length;
          if (responseBytes > config.maxResponseBytes) return callback(fail('upstream response too large', 'response_too_large'));
          callback(null, chunk);
        },
      });
      await pipeline(source, limit, makeRedactor(secrets), res, { signal: controller.signal });
    } catch (error) {
      if (!res.headersSent) {
        const status = error?.code === 'body_too_large' ? 413 : (timedOut || error?.code === 'timeout') ? 504 : 502;
        const reason = status === 413 ? 'body_too_large' : status === 504 ? 'timeout' : 'upstream_unavailable';
        safeLog(logger, 'request_failed', { reason, status });
        writeJson(res, status, { error: reason });
      } else {
        safeLog(logger, 'stream_failed', { reason: error?.code === 'response_too_large' ? 'response_too_large' : 'stream_error', status: 502 });
        res.destroy();
      }
    } finally {
      clearTimeout(timeout);
      req.off('aborted', onClientClose);
      res.off('close', onClientClose);
      active -= 1;
    }
  }

  const server = http.createServer({ maxHeaderSize: config.maxHeaderBytes, joinDuplicateHeaders: false }, (req, res) => {
    const work = proxy(req, res);
    inFlight.add(work);
    work.catch(() => {
      if (!res.headersSent) writeJson(res, 500, { error: 'internal_error' });
      else res.destroy();
    }).finally(() => inFlight.delete(work));
  });
  server.on('connect', (req, socket) => {
    safeLog(logger, 'request_rejected', { reason: 'connect_not_allowed', status: 400 });
    socket.destroy();
  });
  server.on('upgrade', (req, socket) => {
    safeLog(logger, 'request_rejected', { reason: 'upgrade_not_allowed', status: 400 });
    socket.destroy();
  });
  server.headersTimeout = Math.min(config.requestTimeoutMs, 30_000);
  server.requestTimeout = config.requestTimeoutMs;

  return {
    server,
    config: { ...config, upstream: upstream.href, key: undefined, token: undefined },
    listen(port = config.port, host = config.host) {
      return new Promise((resolve, reject) => {
        const onError = (error) => { server.off('listening', onListening); reject(error); };
        const onListening = () => { server.off('error', onError); resolve(server.address()); };
        server.once('error', onError);
        server.once('listening', onListening);
        server.listen(port, host);
      });
    },
    close() {
      const waitForRequests = () => Promise.allSettled([...inFlight]).then(() => undefined);
      if (!server.listening) return waitForRequests();
      return new Promise((resolve, reject) => {
        server.closeAllConnections?.();
        server.close((error) => {
          if (error) return reject(error);
          waitForRequests().then(resolve, reject);
        });
      });
    },
  };
}

export async function createProductionGateway(env = process.env, options = {}) {
  const config = loadProductionConfig(env);
  const [key, token] = await Promise.all([
    readCredentialFile(config.keyFile, { name: 'upstream key' }),
    readCredentialFile(config.tokenFile, { name: 'gateway token' }),
  ]);
  if (!/^hsmgw_[0-9a-f]{48}$/.test(token)) throw fail('gateway token has invalid production format');
  return createCredentialGateway({
    ...options,
    key,
    token,
    upstream: config.upstream,
    production: true,
    host: config.host,
    port: config.port,
  });
}

export async function startProduction(env = process.env) {
  const gateway = await createProductionGateway(env);
  await gateway.listen();
  safeLog(console.log, 'credential_gateway_ready', { status: 200 });
  return gateway;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  startProduction().then((gateway) => {
    let shuttingDown = false;
    const shutdown = async () => {
      if (shuttingDown) return;
      shuttingDown = true;
      await gateway.close();
      process.exit(0);
    };
    process.once('SIGTERM', shutdown);
    process.once('SIGINT', shutdown);
  }).catch((error) => {
    safeLog(console.error, 'credential_gateway_start_failed', { reason: error?.code ?? 'config_error', status: 1 });
    process.exitCode = 1;
  });
}
