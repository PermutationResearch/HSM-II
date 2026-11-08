// The research chat's packaging lines (research/AGENTS.md): new modules import nothing from the host app, sources do
// not import each other, sources stay small, and no new non-code files land beside the code. The lists of existing
// exceptions only shrink.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';

const DIR = new URL('../research/', import.meta.url).pathname;
const modules = readdirSync(DIR).filter(f => f.endsWith('.mjs'));
const importsOf = f => [...readFileSync(join(DIR, f), 'utf8').matchAll(/(?:from\s*|import\s*\(\s*)['"]([^'"]+)['"]/g)].map(m => m[1]);

// Modules that reached outside research/ on 2026-11-08. Remove a name when it stops; never add one.
const HOST_IMPORT_BASELINE = ['archive-journal.mjs', 'build-connector-reference.mjs', 'build-mcp-app-host.mjs', 'build-workspace-app.mjs', 'chat-memory.mjs', 'common-data.mjs', 'hearth-mcp-server.mjs', 'local-research-agent.mjs', 'local-workspace-server.mjs', 'research-backup.mjs', 'workspace-monitor.mjs'];
const SOURCES = ['kalshi.mjs', 'morpho.mjs', 'hyperliquid-candles.mjs', 'top-markets.mjs', 'market-data.mjs', 'macro-board.mjs', 'daily-forecast.mjs', 'hyperliquid-perps.mjs', 'backpack-perps.mjs', 'okx-liquidations.mjs',
  'coinbase.mjs', 'binance.mjs', 'frankfurter.mjs', 'fred.mjs', 'yahoo-chart.mjs', 'aave.mjs', 'polymarket-gamma.mjs',
  'robinhood-chain.mjs', 'desk-mcp.mjs', 'solana-token.mjs', 'dexscreener.mjs', 'defillama-protocols.mjs', 'nasdaq-calendar.mjs', 'thelma.mjs'];
// Non-code files already here on 2026-11-08; they move out at extraction.
const NON_CODE_BASELINE = ['alphalab-mcp-sanitized-2026-11-06.har', 'alphalab-reference-2026-11-06.json', 'alphalab-mcp-tools-2026-11-06.json', 'alphalab-rea-wire-2026-11-06.json', 'alphalab-workflow-observations-2026-11-06.json', 'financial-connectors-reference.json', 'thelma_outcomes.py', '__pycache__'];

test('no module outside the baseline imports from the host app', () => {
  const outside = modules.filter(f => importsOf(f).some(p => p.startsWith('../')));
  assert.deepEqual(outside.filter(f => !HOST_IMPORT_BASELINE.includes(f)), [], 'new host imports: pass the capability in as an argument instead');
  assert.deepEqual(HOST_IMPORT_BASELINE.filter(f => !outside.includes(f)), [], 'a baseline module no longer imports the host: remove it from the list so it cannot regress');
});

test('a data source imports only Node built-ins: no other source, no host', () => {
  for (const f of SOURCES) {
    const local = importsOf(f).filter(p => !p.startsWith('node:'));
    assert.deepEqual(local, [], `${f} imports ${local.join(', ')}`);
  }
});

test('sources stay under 20 KB', () => {
  for (const f of SOURCES) assert.ok(statSync(join(DIR, f)).size < 20 * 1024, `${f} is ${Math.round(statSync(join(DIR, f)).size / 1024)} KB`);
});

test('no new captures, dumps or Python files beside the code', () => {
  const nonCode = readdirSync(DIR).filter(f => /\.(har|py|pyc)$/.test(f) || f === '__pycache__' || (/\.json$/.test(f) && !/^(package|codex-response\.schema)/.test(f) && statSync(join(DIR, f)).size > 50 * 1024) || (!/\.(m?js|md)$/.test(f) && /-reference-|-wire-|-observations-/.test(f)));
  assert.deepEqual(nonCode.filter(f => !NON_CODE_BASELINE.includes(f)), [], 'put captures and reference material in a notes location, not research/');
});
