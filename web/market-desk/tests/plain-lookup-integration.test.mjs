// Plain lookups through the real workspace server (plain-lookup.mjs, 2026-11-22): a plain question is answered by its
// one read with no model call, and anything else (a question needing thought, or a read that fails) answers
// matched:false so the page asks the model. The model CLI is a fixture that records every call; every outbound request
// gets a canned Backpack depth snapshot, or a failure for a symbol named FAIL, so no network is used.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const DEPTH = { lastUpdateId: '42', bids: [['61000', '0.5'], ['60990', '1.2']], asks: [['61010', '0.4'], ['61020', '2']] };
const cannedFetch = hosts => `import fs from 'node:fs';globalThis.fetch=async input=>{const u=new URL(typeof input==='string'?input:input.href??input.url);fs.appendFileSync(${JSON.stringify(hosts)},u.host+u.pathname+'?'+u.searchParams.get('symbol')+'\\n');return u.searchParams.get('symbol')==='DOGE_USDC'?new Response('down',{status:503}):new Response(${JSON.stringify(JSON.stringify(DEPTH))},{headers:{'content-type':'application/json'}})};`;

test('a plain question is read with no model call; anything else is left to the model', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-plain-')), bin = join(dir, 'codex'), sent = join(dir, 'model-calls.jsonl'), hosts = join(dir, 'hosts.txt');
  writeFileSync(bin, `#!/usr/bin/env node\nrequire('fs').appendFileSync(${JSON.stringify(sent)},'call\\n');process.exit(1);\n`); chmodSync(bin, 0o700);
  const child = spawn(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(cannedFetch(hosts)), SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: bin, RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  const modelCalls = () => (existsSync(sent) ? readFileSync(sent, 'utf8').trim().split('\n').filter(Boolean).length : 0);
  const reads = () => (existsSync(hosts) ? readFileSync(hosts, 'utf8').trim().split('\n').filter(Boolean) : []);
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const origin = new URL(url).origin, ask = async question => { const r = await fetch(url + 'lookup', { method: 'POST', headers: { 'content-type': 'application/json', origin }, body: JSON.stringify({ question }) }); assert.equal(r.status, 200); return r.json(); };

    const book = await ask('Show me the BTC order book.');
    assert.equal(book.matched, true, JSON.stringify(book).slice(0, 300));
    assert.deepEqual([book.kind, book.name, book.args], ['book', 'get_backpack_depth', { symbol: 'BTC_USDC' }]);
    assert.deepEqual([book.data.best_bid, book.data.best_ask], [61000, 61010], 'the card carries the source\'s own numbers');
    assert.equal(book.source, 'Backpack public depth', 'the page can say where the read came from');
    assert.equal(book.summary, 'BTC on Backpack: best bid 61,000, best ask 61,010, spread 10.', 'with a one-line answer from the read');
    assert.match(book.evidence_id, /^ev_[0-9a-f]{16}$/, 'kept as evidence, as a turn would keep it');
    assert.deepEqual(reads(), ['api.backpack.exchange/api/v1/depth?BTC_USDC'], 'one read, of the named market');

    assert.deepEqual(await ask('Why is BTC down?'), { matched: false }, 'a question needing thought reads nothing');
    const failed = await ask('DOGE order book');
    assert.equal(failed.matched, false, 'a read that fails is handed to the model, not shown as an error');
    assert.match(failed.reason, /\S/, 'with the reason kept for the log');
    assert.equal(reads().length, 2, 'only the plain questions read a source');
    assert.equal(modelCalls(), 0, 'no model call was made for any of them');
  } finally { child.kill(); rmSync(dir, { recursive: true, force: true }); }
});
