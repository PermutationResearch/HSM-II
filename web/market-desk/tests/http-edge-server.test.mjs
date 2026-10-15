// End-to-end: the real server must not serve private files and must survive a
// malformed request (both reproduced against the unfixed server on 2026-09-29).
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { request as httpRequest } from 'node:http';
import { fileURLToPath } from 'node:url';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dir = mkdtempSync(join(tmpdir(), 'http-edge-'));
const port = 20_000 + Math.floor(Math.random() * 20_000);
const child = spawn(process.execPath, ['server.mjs'], {
  cwd: root,
  env: { ...process.env, PORT: String(port), HOST: '127.0.0.1', RPC_DISABLED: '1', CAPTURE_DB_PATH: '', ISSUER_REGISTRY_PATH: '',
    OFFICIAL_STOCK_CACHE_PATH: '', STATE_PATH: join(dir, 'state.json'), PARTICIPANTS_PATH: join(dir, 'p.sqlite'),
    PLATFORM_SESSION_SECRET: 'z'.repeat(64), API_BURST: '1000' },
  stdio: ['ignore', 'pipe', 'pipe'],
});
let output = '';
child.stdout.on('data', chunk => { output += chunk; });
child.stderr.on('data', chunk => { output += chunk; });

// Raw path: fetch() would normalise or reject the malformed escape before sending it.
const get = path => new Promise((resolve, reject) => {
  const req = httpRequest({ host: '127.0.0.1', port, path, method: 'GET', headers: { 'accept-encoding': 'identity' } }, res => {
    const chunks = []; res.on('data', c => chunks.push(c)); res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks).toString() }));
  });
  req.on('error', reject); req.end();
});

try {
  for (let i = 0; ; i++) {
    try { if ((await get('/api/status')).status === 200) break; } catch {}
    if (i > 100) throw new Error(`server did not start:\n${output}`);
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  for (const path of ['/Runtime/session-secret', '/RUNTIME/state.json', '/runtime/session-secret', '/server.mjs', '/package.json',
    '/AGENTS.md', '/tests/http-edge-server.test.mjs', '/node_modules/react/package.json', '/.env', '/data/official-stocks.json']) {
    assert.equal((await get(path)).status, 404, `${path} must be 404`);
  }
  const page = await get('/');
  assert.equal(page.status, 200);
  assert.match(page.headers['content-security-policy'], /font-src 'self'/);
  assert.doesNotMatch(page.headers['content-security-policy'], /googleapis|unsafe-inline/);
  assert.equal((await get('/stocks')).status, 200);
  assert.equal((await get('/position-sizing.mjs')).status, 200, 'modules the pages import are served');

  const malformed = await get('/%E0%A4%A');
  assert.equal(malformed.status, 404);
  assert.equal((await get('/api/trader/%E0%A4%A')).status, 400);
  assert.equal(child.exitCode, null, 'the server is still running after malformed requests');
  assert.equal((await get('/api/status')).status, 200);
  console.log('http-edge-server: private files 404 (including case-variant runtime paths), malformed escapes answered, server stays up');
} finally {
  child.kill('SIGTERM');
}
