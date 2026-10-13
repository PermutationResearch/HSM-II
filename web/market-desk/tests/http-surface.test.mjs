import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { gunzipSync } from 'node:zlib';
import { publicFile, safeDecode, clientAddress, originConfigError, createStaticCache, createResponseCache, PUBLIC_FILES } from '../http-surface.mjs';

const root = mkdtempSync(join(tmpdir(), 'http-surface-'));
mkdirSync(join(root, 'fonts')); mkdirSync(join(root, 'runtime'));
writeFileSync(join(root, 'fonts', 'geist-400.woff2'), 'font');
writeFileSync(join(root, 'runtime', 'session-secret'), 'secret');
symlinkSync(join(root, 'runtime', 'session-secret'), join(root, 'fonts', 'leak.woff2'));

// Allowlist: pages and their modules are served; nothing else under the root is.
assert.equal(publicFile('/', { root }), 'index.html');
assert.equal(publicFile('/stocks.js', { root }), 'stocks.js');
assert.equal(publicFile('/position-sizing.mjs', { root }), 'position-sizing.mjs');
assert.equal(publicFile('/data/tape.json', { root }), 'data/tape.json');
for (const blocked of ['/server.mjs', '/package.json', '/AGENTS.md', '/.env', '/tests/participants.test.mjs',
  '/node_modules/react/package.json', '/runtime/session-secret', '/Runtime/session-secret', '/RUNTIME/state.json',
  '/data/official-stocks.json', '/STOCKS.JS', '/../server.mjs', '/%2e%2e/server.mjs', '/stocks.js%00.css']) {
  assert.equal(publicFile(blocked, { root }), null, `${blocked} must not be served`);
}
assert.equal(publicFile('/fonts/geist-400.woff2', { root }), 'fonts/geist-400.woff2');
assert.equal(publicFile('/fonts/leak.woff2', { root }), null, 'a symlink out of fonts/ is refused');
assert.equal(publicFile('/fonts/../runtime/session-secret', { root }), null);
assert.equal(publicFile('/fonts/Geist.woff2', { root }), null, 'font names are lowercase and exact');
assert.ok(!PUBLIC_FILES.has('server.mjs') && !PUBLIC_FILES.has('participants.mjs'));
// The two API references llms.txt links are public; the repo's other notes are not.
assert.ok(PUBLIC_FILES.has('AGENT_API.md') && PUBLIC_FILES.has('VERIFY_API.md'));
for (const note of ['AGENTS.md', 'ROBINHOOD_AGENT_TOOLS.md', 'HARNESS.md', 'NOTES.md']) assert.ok(!PUBLIC_FILES.has(note), note);

// Malformed escapes answer null instead of throwing (one such request used to kill the process).
assert.equal(safeDecode('%E0%A4%A'), null);
assert.equal(publicFile('/%E0%A4%A', { root }), null);
assert.equal(safeDecode('a%20b'), 'a b');

// Client address: the right-most entry written by our own proxy, never the spoofable left end.
const request = (xff, remote = '10.0.0.1') => ({ headers: { 'x-forwarded-for': xff }, socket: { remoteAddress: remote } });
assert.equal(clientAddress(request('6.6.6.6, 1.2.3.4')), '10.0.0.1', 'without trusted proxies the header is ignored');
assert.equal(clientAddress(request('6.6.6.6, 1.2.3.4'), { trustedHops: 1 }), '1.2.3.4', 'a forged left-most entry does not pick the bucket');
assert.equal(clientAddress(request('6.6.6.6, 1.2.3.4, 5.5.5.5'), { trustedHops: 2 }), '1.2.3.4');
assert.equal(clientAddress(request(''), { trustedHops: 1 }), '10.0.0.1');

// Origin: a server reachable from other machines must know its https origin.
assert.equal(originConfigError({ host: '127.0.0.1' }), null);
assert.match(originConfigError({ host: '0.0.0.0' }), /PUBLIC_ORIGIN/);
assert.match(originConfigError({ host: '0.0.0.0', publicOrigin: 'http://example.com' }), /https/);
assert.equal(originConfigError({ host: '0.0.0.0', publicOrigin: 'https://example.com' }), null);
assert.equal(originConfigError({ host: '0.0.0.0', allowInsecure: true }), null);

// Static cache: read and compressed once, re-read when the file changes.
let reads = 0, mtimeMs = 1;
const big = Buffer.from('x'.repeat(5_000));
const statics = createStaticCache({ root, statImpl: async () => ({ mtimeMs, size: big.length }), readImpl: async () => { reads += 1; return big; } });
const first = await statics.get('app.js');
assert.equal(gunzipSync(first.gzip).toString(), big.toString());
await statics.get('app.js');
assert.equal(reads, 1, 'an unchanged file is not re-read or recompressed');
mtimeMs = 2; await statics.get('app.js');
assert.equal(reads, 2, 'a changed file is re-read');

// Response cache: concurrent callers share one computation; the TTL bounds reuse.
let clock = 0, computations = 0;
const cache = createResponseCache({ ttlMs: 1_000, now: () => clock });
const compute = async () => { computations += 1; await new Promise(resolve => setTimeout(resolve, 5)); return { n: computations, pad: 'y'.repeat(2_000) }; };
const [a, b] = await Promise.all([cache.get('k', compute), cache.get('k', compute)]);
assert.equal(computations, 1, 'concurrent requests share one computation');
assert.equal(a, b);
assert.equal(JSON.parse(gunzipSync(a.gzip)).n, 1);
clock = 999; await cache.get('k', compute); assert.equal(computations, 1);
clock = 1_000; await cache.get('k', compute); assert.equal(computations, 2, 'expired entries recompute');
await assert.rejects(cache.get('bad', async () => { throw new Error('boom'); }), /boom/);
await cache.get('bad', async () => ({ ok: true }));
assert.equal(cache.stats().entries, 2, 'a failed computation is not cached');

console.log('http-surface: allowlist (case, traversal, symlink, NUL), safe decode, proxy client address, origin check, static and response caches passed');
