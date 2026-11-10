// The public HTTP edge: which files may be served, how request paths decode,
// who the client is behind a proxy, and a short-lived body cache so a request
// loop cannot make the server recompute or recompress the same payload.
// Pure (clock and fs injectable) so every rule is unit-testable.
import { gzip as gzipCallback } from 'node:zlib';
import { promisify } from 'node:util';
import { readFile, stat } from 'node:fs/promises';
import { realpathSync } from 'node:fs';
import { join } from 'node:path';

const gzip = promisify(gzipCallback);

// Every file a browser needs. Anything else under the app root (source,
// runtime/, tests/, node_modules/, docs, dotfiles, data/) is never served.
// Exact, case-sensitive names: on a case-insensitive filesystem "/Runtime/x"
// resolves to runtime/x, so the name itself is the boundary, not the path.
export const PUBLIC_FILES = Object.freeze(new Set([
  'index.html', 'stocks.html', 'portfolio.html', 'account.html', 'hyperliquid.html',
  'app.js', 'shell.js', 'tape-controls.js', 'tape-labels.js', 'tape-source.js', 'pulse-dashboard.js',
  'stocks.js', 'research-card.js', 'stock-tape.js', 'stock-pulse.js', 'stock-flow.js', 'portfolio.js', 'account.js', 'account-privy.js', 'hyperliquid.js',
  // ES modules imported by the pages above.
  'stock-viz.mjs', 'position-sizing.mjs', 'portfolio-navigation.mjs', 'portfolio-model.mjs', 'portfolio-examples.mjs',
  'style.css', 'win98.css', 'instrument.css', 'stocks.css', 'portfolio.css', 'account.css', 'hyperliquid.css', 'hyperliquid-explorer.css', 'verify.css',
  'robots.txt', 'llms.txt',
  // Machine-readable API docs linked from llms.txt (not AGENTS.md or any other note).
  'AGENT_API.md', 'VERIFY_API.md',
  // Offline fixtures app.js falls back to when /api is unreachable (public snapshot data).
  ...['status', 'overview', 'tape', 'closed', 'traders', 'tokens', 'flow', 'radar'].map(name => `data/${name}.json`),
]));
const FONT_FILE = /^fonts\/[a-z0-9][a-z0-9-]*\.(woff2|css|txt)$/;

/** decodeURIComponent that answers null instead of throwing on a malformed escape. */
export function safeDecode(text) {
  try { return decodeURIComponent(text); } catch { return null; }
}

/**
 * Map a request pathname to a servable file name relative to root, or null.
 * `realpath` is injectable so a symlinked font cannot point outside fonts/.
 */
export function publicFile(pathname, { root, realpath = realpathSync } = {}) {
  if (typeof pathname !== 'string' || !pathname.startsWith('/')) return null;
  const decoded = pathname === '/' ? 'index.html' : safeDecode(pathname.slice(1));
  if (decoded === null || decoded.includes('\0')) return null;
  if (PUBLIC_FILES.has(decoded)) return decoded;
  if (!FONT_FILE.test(decoded)) return null;
  try {
    const fontsDir = realpath(join(root, 'fonts'));
    const real = realpath(join(root, decoded));
    return real.startsWith(`${fontsDir}/`) ? decoded : null;
  } catch { return null; }
}

/**
 * The client address used for rate limits. Behind `trustedHops` proxies that
 * each APPEND to X-Forwarded-For, the entry the nearest trusted proxy wrote is
 * the one `trustedHops` places from the right; anything left of it is
 * client-supplied and spoofable.
 */
export function clientAddress(request, { trustedHops = 0 } = {}) {
  const remote = request?.socket?.remoteAddress || 'unknown';
  if (!trustedHops) return remote;
  const chain = String(request?.headers?.['x-forwarded-for'] || '').split(',').map(part => part.trim()).filter(Boolean);
  return chain.length >= trustedHops ? chain[chain.length - trustedHops] : remote;
}

const LOOPBACK = new Set(['127.0.0.1', '::1', 'localhost']);
/**
 * A server reachable from other machines must know its public https origin:
 * without it the session cookie loses Secure and sign-in messages name
 * whatever Host header the client sent. Returns an error string or null.
 */
export function originConfigError({ host, publicOrigin, allowInsecure = false }) {
  if (LOOPBACK.has(String(host)) || allowInsecure) return null;
  if (!publicOrigin) return `HOST=${host} is reachable from other machines: set PUBLIC_ORIGIN=https://<your domain> (or ALLOW_INSECURE_ORIGIN=1 for a private network)`;
  if (!/^https:\/\/[^/\s]+$/.test(publicOrigin)) return `PUBLIC_ORIGIN must be an https origin without a path, got ${publicOrigin}`;
  return null;
}

async function packed(buffer) {
  return { raw: buffer, gzip: buffer.length >= 1_400 ? await gzip(buffer) : null };
}

/**
 * Static files, read and gzipped once, re-read only when the file's mtime or
 * size changes. Compression runs on the libuv pool, never the event loop.
 */
export function createStaticCache({ root, maxEntries = 64, statImpl = stat, readImpl = readFile } = {}) {
  const entries = new Map();
  return {
    async get(name) {
      const path = join(root, name);
      const info = await statImpl(path);
      const cached = entries.get(name);
      if (cached && cached.mtimeMs === info.mtimeMs && cached.size === info.size) return cached.body;
      const body = await packed(await readImpl(path));
      entries.delete(name);
      entries.set(name, { mtimeMs: info.mtimeMs, size: info.size, body });
      while (entries.size > maxEntries) entries.delete(entries.keys().next().value);
      return body;
    },
    size: () => entries.size,
  };
}

/**
 * Short-lived cache for computed JSON. Concurrent callers of the same key share
 * one computation (single flight); the serialized and gzipped body is reused
 * until `ttlMs` passes. Bounded by `maxEntries`, oldest evicted first.
 */
export function createResponseCache({ ttlMs = 2_000, maxEntries = 256, now = () => Date.now() } = {}) {
  const entries = new Map();
  let computed = 0;
  return {
    async get(key, compute) {
      const hit = entries.get(key);
      if (hit && now() - hit.at < ttlMs) return hit.body;
      if (hit?.pending) return hit.pending;
      const pending = (async () => packed(Buffer.from(JSON.stringify(await compute()))))();
      entries.set(key, { at: -Infinity, pending });
      try {
        const body = await pending;
        computed += 1;
        entries.delete(key);
        entries.set(key, { at: now(), body });
        while (entries.size > maxEntries) entries.delete(entries.keys().next().value);
        return body;
      } catch (error) {
        entries.delete(key);
        throw error;
      }
    },
    clear() { entries.clear(); },
    stats: () => ({ entries: entries.size, computed, ttl_ms: ttlMs }),
  };
}
