import assert from 'node:assert/strict';
import http from 'node:http';
import net from 'node:net';
import { mkdtemp, writeFile, chmod, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import {
  createCredentialGateway,
  createProductionGateway,
  loadProductionConfig,
  readCredentialFile,
} from './server.mjs';

const KEY = 'sk-test-upstream-key-012345678901234567890123';
const TOKEN = 'local-gateway-token-012345678901234567890123';
const PRODUCTION_TOKEN = 'hsmgw_0123456789abcdef0123456789abcdef0123456789abcdef';

function listen(server) {
  return new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => resolve(server.address()));
  });
}

function close(server) {
  return new Promise((resolve) => {
    server.closeAllConnections?.();
    server.close(() => resolve());
  });
}

async function fixtureServer(handler) {
  const requests = [];
  const server = http.createServer(async (req, res) => {
    requests.push(req);
    await handler(req, res);
  });
  const address = await listen(server);
  return { server, requests, upstream: `http://127.0.0.1:${address.port}/api/v1` };
}

async function gatewayFor(upstream, options = {}) {
  const gateway = createCredentialGateway({
    upstream,
    key: KEY,
    token: TOKEN,
    port: 0,
    requestTimeoutMs: 2_000,
    ...options,
  });
  const address = await gateway.listen();
  return { gateway, url: `http://127.0.0.1:${address.port}` };
}

async function closePair(gateway, fixture) {
  await Promise.all([gateway.close(), close(fixture.server)]);
}

test('health is safe and the edge replaces local bearer token with upstream key', async (t) => {
  let seenAuth;
  let seenBody;
  const fixture = await fixtureServer(async (req, res) => {
    seenAuth = req.headers.authorization;
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    seenBody = Buffer.concat(chunks).toString();
    res.setHeader('content-type', 'text/event-stream');
    res.setHeader('x-request-id', `request-${KEY}-${TOKEN}`);
    // Split both secrets across upstream chunks to exercise streaming redaction.
    res.write(`echo ${KEY.slice(0, 12)}`);
    res.write(`${KEY.slice(12)} and ${TOKEN.slice(0, 9)}`);
    res.end(`${TOKEN.slice(9)}`);
  });
  const { gateway, url } = await gatewayFor(fixture.upstream);
  t.after(() => closePair(gateway, fixture));

  const health = await fetch(`${url}/health`);
  assert.equal(health.status, 200);
  assert.deepEqual(await health.json(), { ready: true });

  const response = await fetch(`${url}/api/v1/chat/completions`, {
    method: 'POST',
    headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json' },
    body: JSON.stringify({ model: 'fixture', prompt: 'hello' }),
  });
  const text = await response.text();
  assert.equal(response.status, 200);
  assert.equal(seenAuth, `Bearer ${KEY}`);
  assert.match(seenBody, /fixture/);
  assert.ok(!text.includes(KEY));
  assert.ok(!text.includes(TOKEN));
  assert.equal(response.headers.get('x-request-id'), 'request-[REDACTED]-[REDACTED]');
});

test('stream redaction holds every byte boundary', async (t) => {
  const fixture = await fixtureServer(async (_req, res) => {
    const payload = Buffer.from(`prefix:${KEY}:middle:${TOKEN}:suffix`);
    for (const byte of payload) {
      res.write(Buffer.from([byte]));
      await new Promise((resolve) => setImmediate(resolve));
    }
    res.end();
  });
  const { gateway, url } = await gatewayFor(fixture.upstream);
  t.after(() => closePair(gateway, fixture));
  const response = await fetch(`${url}/api/v1/models`, { headers: { authorization: `Bearer ${TOKEN}` } });
  const text = await response.text();
  assert.equal(response.status, 200);
  assert.ok(!text.includes(KEY));
  assert.ok(!text.includes(TOKEN));
  assert.match(text, /prefix:\[REDACTED\]:middle:\[REDACTED\]:suffix/);
});

test('overlapping secret patterns are replaced without leaking a partial prefix', async (t) => {
  const overlapKey = 'abcab';
  const overlapToken = 'bcabc';
  const fixture = await fixtureServer(async (_req, res) => {
    for (const byte of Buffer.from(`x${overlapKey}y${overlapToken}z`)) res.write(Buffer.from([byte]));
    res.end();
  });
  const gateway = createCredentialGateway({
    upstream: fixture.upstream,
    key: overlapKey,
    token: overlapToken,
    port: 0,
  });
  const address = await gateway.listen();
  t.after(() => closePair(gateway, fixture));
  const response = await fetch(`http://127.0.0.1:${address.port}/api/v1/models`, {
    headers: { authorization: `Bearer ${overlapToken}` },
  });
  const text = await response.text();
  assert.equal(response.status, 200);
  assert.ok(!text.includes(overlapKey));
  assert.ok(!text.includes(overlapToken));
});

test('upstream errors and compressed responses are bounded generic failures', async (t) => {
  const fixture = await fixtureServer(async (req, res) => {
    if (req.url.endsWith('models')) {
      res.statusCode = 401;
      res.setHeader('content-type', 'application/json');
      res.end(JSON.stringify({ error: KEY, token: TOKEN }));
      return;
    }
    res.setHeader('content-encoding', 'gzip');
    res.end(KEY);
  });
  const { gateway, url } = await gatewayFor(fixture.upstream);
  t.after(() => closePair(gateway, fixture));
  const errorResponse = await fetch(`${url}/api/v1/models`, { headers: { authorization: `Bearer ${TOKEN}` } });
  const errorText = await errorResponse.text();
  assert.equal(errorResponse.status, 502);
  assert.equal(errorText, '{"error":"upstream_unavailable"}');
  assert.ok(!errorText.includes(KEY));
  assert.ok(!errorText.includes(TOKEN));

  const compressedResponse = await fetch(`${url}/api/v1/chat/completions`, {
    method: 'POST',
    headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json' },
    body: '{}',
  });
  assert.equal(compressedResponse.status, 502);
});

test('forwards only bounded native idempotency and prompt-cache headers', async (t) => {
  let seen;
  const fixture = await fixtureServer(async (req, res) => {
    seen = {
      idempotency: req.headers['idempotency-key'],
      cache: req.headers['x-ai-prompt-cache'],
      cacheKey: req.headers['x-ai-prompt-cache-key'],
      host: req.headers.host,
    };
    res.end('ok');
  });
  const { gateway, url } = await gatewayFor(fixture.upstream);
  t.after(() => closePair(gateway, fixture));
  const response = await fetch(`${url}/api/v1/chat/completions`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${TOKEN}`,
      'content-type': 'application/json',
      'idempotency-key': 'native-job-123',
      'x-ai-prompt-cache': 'enabled',
      'x-ai-prompt-cache-key': 'cache-123',
      host: 'caller.example',
    },
    body: '{}',
  });
  assert.equal(response.status, 200);
  assert.deepEqual(seen, {
    idempotency: 'native-job-123',
    cache: 'enabled',
    cacheKey: 'cache-123',
    host: new URL(fixture.upstream).host,
  });
});

test('exact routes, auth, headers, and upgrade methods fail before upstream', async (t) => {
  const fixture = await fixtureServer(async (_req, res) => {
    res.end('unexpected upstream request');
  });
  const { gateway, url } = await gatewayFor(fixture.upstream);
  t.after(() => closePair(gateway, fixture));

  for (const path of ['/api/v1/models?x=1', '/api/v1/models/', 'http://other.invalid/api/v1/models']) {
    const response = await fetch(`${url}/${path.startsWith('http') ? path : path.slice(1)}`, {
      headers: { authorization: `Bearer ${TOKEN}` },
    });
    assert.ok([404, 400].includes(response.status), `${path}: ${response.status}`);
  }
  const unauthorized = await fetch(`${url}/api/v1/models`, { headers: { authorization: 'Bearer wrong' } });
  assert.equal(unauthorized.status, 401);
  const unsupported = await fetch(`${url}/api/v1/models`, {
    headers: { authorization: `Bearer ${TOKEN}`, 'x-not-allowed': 'x' },
  });
  assert.equal(unsupported.status, 400);
  const wrongMethod = await fetch(`${url}/api/v1/models`, {
    method: 'POST',
    headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json' },
    body: '{}',
  });
  assert.equal(wrongMethod.status, 404);
  assert.equal(fixture.requests.length, 0);

  await new Promise((resolve) => {
    const socket = net.connect(new URL(url).port, '127.0.0.1', () => {
      socket.end(`CONNECT 127.0.0.1:443 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n`);
    });
    socket.setTimeout(1_000, () => { socket.destroy(); resolve(); });
    socket.once('close', resolve);
    socket.once('error', resolve);
  });
  assert.equal(fixture.requests.length, 0);

  await new Promise((resolve) => {
    const socket = net.connect(new URL(url).port, '127.0.0.1', () => {
      socket.end(`GET /api/v1/models HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer ${TOKEN}\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\n`);
    });
    socket.setTimeout(1_000, () => { socket.destroy(); resolve(); });
    socket.once('close', resolve);
    socket.once('error', resolve);
  });
  assert.equal(fixture.requests.length, 0);
});

test('body, response, concurrency, and timeout bounds clean up work', async (t) => {
  let release;
  const fixture = await fixtureServer(async (req, res) => {
    if (req.url.endsWith('models')) {
      await new Promise((resolve) => { release = resolve; });
    }
    res.end('ok');
  });
  const { gateway, url } = await gatewayFor(fixture.upstream, {
    maxBodyBytes: 8,
    maxConcurrent: 1,
    requestTimeoutMs: 40,
  });
  t.after(async () => { release?.(); await closePair(gateway, fixture); });

  const tooLarge = await fetch(`${url}/api/v1/chat/completions`, {
    method: 'POST',
    headers: { authorization: `Bearer ${TOKEN}`, 'content-type': 'application/json' },
    body: '0123456789',
  });
  assert.equal(tooLarge.status, 413);
  assert.equal(fixture.requests.length, 0);

  const first = fetch(`${url}/api/v1/models`, { headers: { authorization: `Bearer ${TOKEN}` } });
  await new Promise((resolve) => setTimeout(resolve, 10));
  const busy = await fetch(`${url}/api/v1/models`, { headers: { authorization: `Bearer ${TOKEN}` } });
  assert.equal(busy.status, 503);
  const timedOut = await first;
  assert.equal(timedOut.status, 504);
  release?.();
});

test('caller disconnect cancels the upstream request and gateway close joins in-flight work', async (t) => {
  let receivedResolve;
  let abortedResolve;
  const received = new Promise((resolve) => { receivedResolve = resolve; });
  const aborted = new Promise((resolve) => { abortedResolve = resolve; });
  const fixture = await fixtureServer(async (req, res) => {
    receivedResolve();
    req.once('aborted', () => abortedResolve());
    await aborted;
    res.end('late');
  });
  const { gateway, url } = await gatewayFor(fixture.upstream, { requestTimeoutMs: 5_000 });
  t.after(() => closePair(gateway, fixture));

  const controller = new AbortController();
  const request = fetch(`${url}/api/v1/models`, {
    headers: { authorization: `Bearer ${TOKEN}` },
    signal: controller.signal,
  }).catch((error) => error);
  await received;
  controller.abort();
  const clientError = await request;
  assert.equal(clientError.name, 'AbortError');
  await Promise.race([
    aborted,
    new Promise((_, reject) => setTimeout(() => reject(new Error('upstream abort not observed')), 1_000)),
  ]);
  await gateway.close();
});

test('production config requires private files and cannot be redirected by env', async () => {
  assert.throws(() => loadProductionConfig({}), /credential file configuration is required/);
  assert.throws(() => loadProductionConfig({
    HSM_CREDENTIAL_GATEWAY_KEY_FILE: '/tmp/key',
    HSM_CREDENTIAL_GATEWAY_TOKEN_FILE: '/tmp/token',
    HSM_CREDENTIAL_GATEWAY_UPSTREAM: 'http://127.0.0.1:9/api/v1',
  }), /unsupported configuration/);

  const directory = await mkdtemp(join(tmpdir(), 'credential-gateway-'));
  const keyFile = join(directory, 'key');
  const tokenFile = join(directory, 'token');
  await writeFile(keyFile, `${KEY}\n`, { mode: 0o600 });
  await writeFile(tokenFile, `${PRODUCTION_TOKEN}\n`, { mode: 0o600 });
  await chmod(keyFile, 0o600);
  await chmod(tokenFile, 0o600);
  try {
    const gateway = await createProductionGateway({
      HSM_CREDENTIAL_GATEWAY_KEY_FILE: keyFile,
      HSM_CREDENTIAL_GATEWAY_TOKEN_FILE: tokenFile,
      HSM_CREDENTIAL_GATEWAY_PORT: '3850',
    });
    assert.equal(gateway.config.upstream, 'https://openrouter.ai/api/v1');
    await gateway.close();
    await writeFile(tokenFile, `${TOKEN}\n`);
    await chmod(tokenFile, 0o600);
    await assert.rejects(
      createProductionGateway({ HSM_CREDENTIAL_GATEWAY_KEY_FILE: keyFile, HSM_CREDENTIAL_GATEWAY_TOKEN_FILE: tokenFile }),
      /invalid production format/,
    );
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('credential files are owned private regular files with bounded printable contents', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'credential-file-'));
  const file = join(directory, 'credential');
  const link = join(directory, 'credential-link');
  try {
    await writeFile(file, `${KEY}\n`);
    await chmod(file, 0o600);
    assert.equal(await readCredentialFile(file, { name: 'test credential' }), KEY);

    await chmod(file, 0o644);
    await assert.rejects(readCredentialFile(file, { name: 'test credential' }), /private regular file/);
    await chmod(file, 0o600);

    await writeFile(file, `${'a'.repeat(32)}\r\n`);
    await chmod(file, 0o600);
    await assert.rejects(readCredentialFile(file, { name: 'test credential' }), /invalid contents/);

    await writeFile(file, `${'a'.repeat(4096)}\n`);
    await chmod(file, 0o600);
    assert.equal((await readCredentialFile(file, { name: 'test credential' })).length, 4096);
    await writeFile(file, `${'a'.repeat(4097)}`);
    await chmod(file, 0o600);
    await assert.rejects(readCredentialFile(file, { name: 'test credential' }), /valid private regular file|changed while being read|invalid contents/);

    await symlink(file, link);
    await assert.rejects(readCredentialFile(link, { name: 'test credential' }), /unavailable/);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test('factory only permits loopback fixture upstreams and rejects endpoint tricks', () => {
  assert.throws(() => createCredentialGateway({ upstream: 'http://example.com/api/v1', key: KEY, token: TOKEN }), /loopback/);
  assert.throws(() => createCredentialGateway({ upstream: 'http://127.0.0.1:1234/api/v1?x=1', key: KEY, token: TOKEN }), /query/);
  assert.throws(() => createCredentialGateway({ upstream: 'https://openrouter.ai/api/v1?x=1', key: KEY, token: TOKEN, production: true }), /query/);
});
