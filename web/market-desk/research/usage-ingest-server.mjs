#!/usr/bin/env node
// Runs the operator's usage service (usage-ingest.mjs) and reports on what it holds.
//   node usage-ingest-server.mjs                 serve
//   node usage-ingest-server.mjs summary --days 7   what was used, from the store, with no server running
//
//   USAGE_INGEST_HOME      where the store lives (default ~/.research-usage)
//   USAGE_INGEST_HOST      address to listen on (default 127.0.0.1; put it behind HTTPS before exposing it)
//   USAGE_INGEST_PORT      port (default 8787)
//   USAGE_RETENTION_DAYS   records older than this are removed at start and once a day (default 180)
//   USAGE_TRUST_PROXY      1 when a proxy in front sets X-Forwarded-For; used for the rate limit only, never stored
import { createServer } from 'node:http';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { createUsageIngest, createUsageStore } from './usage-ingest.mjs';

export function startUsageIngest({ env = process.env } = {}) {
  const home = env.USAGE_INGEST_HOME || join(homedir(), '.research-usage'), days = Number(env.USAGE_RETENTION_DAYS) > 0 ? Number(env.USAGE_RETENTION_DAYS) : 180;
  const store = createUsageStore({ path: join(home, 'usage.sqlite') }); store.prune(days);
  const timer = setInterval(() => { try { store.prune(days); } catch { /* next day */ } }, 86_400_000); timer.unref();
  const server = createServer(createUsageIngest({ store, trustProxy: env.USAGE_TRUST_PROXY === '1' }));
  return { server, store, home, close: () => new Promise(resolve => { clearInterval(timer); server.close(() => { store.close(); resolve(); }); }) };
}

async function main() {
  const [command = 'serve', ...rest] = process.argv.slice(2);
  if (command === 'summary') {
    const at = rest.indexOf('--days'), days = at >= 0 && Number(rest[at + 1]) > 0 ? Number(rest[at + 1]) : 7;
    const store = createUsageStore({ path: join(process.env.USAGE_INGEST_HOME || join(homedir(), '.research-usage'), 'usage.sqlite') });
    try { console.log(JSON.stringify(store.summary({ days }), null, 1)); } finally { store.close(); }
    return;
  }
  if (command !== 'serve') { console.error('usage: usage-ingest-server.mjs [serve | summary --days N]'); process.exit(1); }
  const { server, close } = startUsageIngest(), host = process.env.USAGE_INGEST_HOST || '127.0.0.1', port = Number(process.env.USAGE_INGEST_PORT ?? 8787);
  server.listen(port, host, () => console.log(`Usage ingest: http://${host}:${server.address().port}/usage  (installs send here when RESEARCH_USAGE_URL is this address)`));
  const stop = () => close().then(() => process.exit(0)); process.once('SIGTERM', stop); process.once('SIGINT', stop);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();
