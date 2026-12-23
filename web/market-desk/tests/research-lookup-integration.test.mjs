// Instant lookups through the real workspace server (instant-lookup.mjs, 2026-11-18): the launcher marks the tools a
// person can run directly, a direct run reads the source and keeps the result with no model call, and a run in an
// existing conversation is saved to it. The model CLI is a fixture that records every call it receives; the source's
// HTTP response is a canned Nasdaq Trader feed, so no network is used.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = process.env.RESEARCH_SERVER_SCRIPT || new URL('../research/local-workspace-server.mjs', import.meta.url).pathname;
const FEED = '<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:ndaq="http://www.nasdaqtrader.com/"><channel><title>NASDAQTrader.com</title><link>http://www.nasdaqtrader.com</link><description>NASDAQ Trade Halts</description><pubDate>Tue, 17 Nov 2026 22:20:04 GMT</pubDate><ttl>1</ttl><ndaq:numItems>0</ndaq:numItems></channel></rss>';
// Preloaded into the server: every outbound request gets the canned feed, and each requested host is recorded.
const cannedFetch = hosts => `import fs from 'node:fs';globalThis.fetch=async input=>{fs.appendFileSync(${JSON.stringify(hosts)},new URL(typeof input==='string'?input:input.href??input.url).host+'\\n');return new Response(${JSON.stringify(FEED)})};`;

test('a direct lookup reads a source, keeps the result and makes no model call', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'research-lookup-')), bin = join(dir, 'codex'), sent = join(dir, 'model-calls.jsonl'), hosts = join(dir, 'hosts.txt');
  writeFileSync(bin, `#!/usr/bin/env node
const readline=require('readline'),fs=require('fs');
readline.createInterface({input:process.stdin}).on('line',line=>{const m=JSON.parse(line),send=v=>console.log(JSON.stringify(v));if(m.id===1)send({id:1,result:{}});else if(m.id===2)send({id:2,result:{thread:{id:'fixture'},model:'fixture-model'}});else if(m.id===3){fs.appendFileSync(${JSON.stringify(sent)},'call\\n');send({method:'item/agentMessage/delta',params:{delta:JSON.stringify({content:'Nothing to report.',tool_calls:[]})}});send({method:'turn/completed',params:{turn:{status:'completed'}}})}});
`); chmodSync(bin, 0o700);
  const child = spawn(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(cannedFetch(hosts)), SERVER], { cwd: new URL('..', import.meta.url),
    env: { ...process.env, RESEARCH_HOME: dir, MARKET_DESK_HOME: dir, MARKET_DESK_RESEARCH_STORE: join(dir, 'fixture.sqlite'), RESEARCH_CODEX_BIN: bin, RESEARCH_WORKSPACE_PORT: '0', IRONFLOW_HIP4_RESEARCH_DATASET: '' }, stdio: ['ignore', 'pipe', 'pipe'] });
  const modelCalls = () => (existsSync(sent) ? readFileSync(sent, 'utf8').trim().split('\n').filter(Boolean).length : 0);
  try {
    let url, output = ''; for await (const chunk of child.stdout) { output += chunk; url = output.match(/http:\/\/127\.0\.0\.1:\d+\/[a-f0-9]+\//)?.[0]; if (url) break; } assert.ok(url, 'fixture: the server started');
    const origin = new URL(url).origin, post = (path, body, headers = { origin }) => fetch(url + path, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) });
    const hit = async (query, id) => (await (await fetch(`${url}launcher?q=${query}`)).json()).results.find(r => r.id === id);

    const halts = await hit('halts', 'get_trading_halts'), funding = await hit('funding', 'get_funding');
    assert.ok(halts?.run, 'the launcher marks a read-only data source as runnable');
    assert.equal(halts.run.source, 'Nasdaq Trader trade halts');
    assert.ok(halts.run.fields.every(f => !f.required), 'the halts list needs no argument, so one keystroke runs it');
    assert.ok(funding?.run?.fields.some(f => f.name === 'symbol' && f.required), 'a tool with a required argument carries its form');
    assert.equal((await hit('watch feed', 'watch_feed'))?.run, undefined, 'a tool that changes something is not runnable from the launcher');

    assert.equal((await post('lookup', { name: 'get_trading_halts', args: {} }, {})).status, 403, 'a request without the page\'s origin is refused');
    const first = await post('lookup', { name: 'get_trading_halts', args: {} }), body = await first.json();
    assert.equal(first.status, 200, JSON.stringify(body).slice(0, 200));
    assert.equal(body.name, 'get_trading_halts'); assert.equal(body.data.kind, 'trading_halts'); assert.deepEqual(body.data.rows, []);
    assert.match(body.evidence_id, /^ev_[0-9a-f]{16}$/, 'the result is kept as evidence');
    assert.ok(Number.isFinite(body.ms) && body.ms >= 0);
    assert.equal(body.journaled, false, 'there is no conversation to save it to yet');
    assert.deepEqual(readFileSync(hosts, 'utf8').trim().split('\n'), ['www.nasdaqtrader.com'], 'the source was read once');
    assert.equal(modelCalls(), 0, 'no model call was made');

    for (const [request, message] of [[{ name: 'watch_feed', args: { action: 'start', symbol: 'BTC' } }, /cannot run without a question/], [{ name: 'get_funding', args: {} }, /missing required argument "symbol"/], [{ name: 'get_trading_halts', args: [] }, /tool name and its arguments/]]) {
      const refused = await post('lookup', request); assert.equal(refused.status, 400); assert.match((await refused.json()).error, message);
    }

    // A conversation exists once a question has been asked in it; a lookup there is saved to it.
    const thread = '5b0c6e0e-1d1c-4c58-9f0f-0b6d7f3a2c11', asked = await post('ask', { thread_id: thread, provider: 'codex', question: 'Anything to report on trading halts?' });
    assert.ok((await asked.text()).trim().split('\n').map(JSON.parse).some(e => e.type === 'done'), 'fixture: the turn ran to its end');
    const before = modelCalls(); assert.ok(before > 0, 'fixture: the question did call the model');
    const saved = await (await post('lookup', { thread_id: thread, name: 'get_trading_halts', args: {} })).json();
    assert.equal(saved.journaled, true, 'a lookup in an existing, idle conversation is saved to it');
    assert.equal(modelCalls(), before, 'and still makes no model call');
    const listed = (await (await fetch(url + 'threads')).json()).threads.find(t => t.id === thread);
    assert.ok(JSON.stringify(listed).includes('Lookup: get trading halts'), 'the conversation now holds the lookup');
  } finally { child.kill('SIGTERM'); if (child.exitCode === null) await once(child, 'exit'); rmSync(dir, { recursive: true, force: true }); }
});
