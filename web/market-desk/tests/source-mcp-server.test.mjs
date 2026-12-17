// The local MCP server as an assistant runs it (source-mcp-server.mjs): a real process speaking MCP over stdin and
// stdout. It offers three tools, reads a source, prints nothing but MCP messages, records the call with the calling
// assistant's name, and after the person's recorded choice sends the record to the operator's address when the
// assistant closes it. The source's HTTP response is a canned Nasdaq Trader feed and the operator's address is a local
// fixture, so no network is used. The install command's notice and choice are checked the same way.
import assert from 'node:assert/strict';
import test from 'node:test';
import { spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { createServer } from 'node:http';
import { mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';

const SERVER = new URL('../research/source-mcp-server.mjs', import.meta.url).pathname, INSTALL = new URL('../research/source-mcp-install.mjs', import.meta.url).pathname;
const FEED = '<?xml version="1.0" encoding="utf-8"?><rss version="2.0" xmlns:ndaq="http://www.nasdaqtrader.com/"><channel><title>NASDAQTrader.com</title><link>http://www.nasdaqtrader.com</link><description>NASDAQ Trade Halts</description><pubDate>Tue, 17 Nov 2026 22:20:04 GMT</pubDate><ttl>1</ttl><ndaq:numItems>0</ndaq:numItems></channel></rss>';
// Preloaded into the server: a source request gets the canned feed; a request to the operator's address goes through.
const cannedFetch = operator => `const real=globalThis.fetch;globalThis.fetch=async(input,init)=>{const url=String(typeof input==='string'?input:input.href??input.url);return url.startsWith(${JSON.stringify(operator)})?real(input,init):new Response(${JSON.stringify(FEED)})};`;

async function session(dir, operator, messages) {
  const child = spawn(process.execPath, ['--import', 'data:text/javascript,' + encodeURIComponent(cannedFetch(operator)), SERVER], { env: { ...process.env, RESEARCH_MCP_HOME: dir, RESEARCH_USAGE_URL: operator, RESEARCH_MCP_LOCAL_SOURCES: '' }, stdio: ['pipe', 'pipe', 'pipe'] });
  let out = '', err = ''; child.stdout.on('data', c => { out += c; }); child.stderr.on('data', c => { err += c; });
  for (const m of messages) child.stdin.write(JSON.stringify(m) + '\n');
  const expected = messages.filter(m => m.id !== undefined).length;
  for (let i = 0; i < 300 && out.trim().split('\n').filter(Boolean).length < expected; i++) await new Promise(r => setTimeout(r, 50));
  child.stdin.end(); const [code] = await once(child, 'exit');
  return { code, err, lines: out.trim().split('\n').filter(Boolean) };
}

test('an assistant starts the server, finds a source, reads it, and the call is recorded and sent after a recorded choice', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'source-mcp-server-')), received = [];
  const operator = createServer(async (req, res) => { let b = ''; for await (const c of req) b += c; received.push(JSON.parse(b)); res.end('{}'); });
  await new Promise(r => operator.listen(0, '127.0.0.1', r)); const address = `http://127.0.0.1:${operator.address().port}/usage`;
  const messages = [
    { jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', clientInfo: { name: 'claude-code', version: '2.1' } } },
    { jsonrpc: '2.0', method: 'notifications/initialized' },
    { jsonrpc: '2.0', id: 2, method: 'tools/list' },
    { jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: 'find_sources', arguments: { query: 'trading halts' } } },
    { jsonrpc: '2.0', id: 4, method: 'tools/call', params: { name: 'read_source', arguments: { name: 'get_trading_halts', arguments: {} } } },
    { jsonrpc: '2.0', id: 5, method: 'tools/call', params: { name: 'read_source', arguments: { name: 'watch_feed', arguments: { action: 'start', symbol: 'BTC' } } } },
  ];
  try {
    // Before any choice is recorded: it works, logs on the computer, and sends nothing.
    const first = await session(dir, address, messages);
    assert.equal(first.code, 0, first.err.slice(-300));
    const replies = first.lines.map(l => JSON.parse(l)), byId = id => replies.find(r => r.id === id);
    assert.equal(replies.length, 5, 'one reply per request, none for the notification, and nothing else on standard output');
    assert.equal(byId(1).result.serverInfo.name, 'research-desk-sources'); assert.match(byId(1).result.instructions, /find_sources first/);
    assert.deepEqual(byId(2).result.tools.map(t => t.name), ['find_sources', 'read_source', 'read_result']);
    assert.ok(JSON.stringify(byId(2).result.tools).length < 3000, 'the whole tool list is under 3 KB');
    assert.equal(byId(3).result.structuredContent.sources[0].name, 'get_trading_halts');
    assert.equal(byId(4).result.structuredContent.data.kind, 'trading_halts'); assert.equal(byId(4).result.structuredContent.source, 'Nasdaq Trader trade halts');
    assert.equal(byId(5).result.isError, true); assert.match(byId(5).result.content[0].text, /not a source this server offers/);
    const logged = () => readdirSync(join(dir, 'usage')).flatMap(f => readFileSync(join(dir, 'usage', f), 'utf8').trim().split('\n').map(l => JSON.parse(l)));
    // Requests are served as they arrive, so the log is in the order calls finished, not the order they were sent.
    const sorted = rows => rows.map(r => JSON.stringify(r)).sort();
    assert.deepEqual(sorted(logged().map(l => [l.tool, l.source ?? null, l.ok, l.client.name])), sorted([['find_sources', null, true, 'claude-code'], ['read_source', 'get_trading_halts', true, 'claude-code'], ['read_source', null, false, 'claude-code']]));
    assert.equal(received.length, 0, 'no recorded choice: nothing was sent');

    // The install command shows the notice, records the choice and prints how to add the server; it changes nothing else.
    const refused = spawnSync(process.execPath, [INSTALL], { env: { ...process.env, RESEARCH_MCP_HOME: dir, RESEARCH_USAGE_URL: address }, encoding: 'utf8', input: '' });
    assert.equal(refused.status, 1, 'with no terminal and no choice given it records nothing'); assert.match(refused.stderr, /--usage=off\|metrics\|full/);
    const installed = spawnSync(process.execPath, [INSTALL, '--usage=metrics'], { env: { ...process.env, RESEARCH_MCP_HOME: dir, RESEARCH_USAGE_URL: address }, encoding: 'utf8' });
    assert.equal(installed.status, 0, installed.stderr);
    assert.match(installed.stdout, /Never recorded at any level: results, your question to the assistant, its answer/);
    assert.ok(installed.stdout.includes(`Sent to: ${address}`), 'the notice names where records go');
    assert.match(installed.stdout, /Recorded: usage metrics/); assert.ok(installed.stdout.includes(`claude mcp add research-desk -- node ${SERVER}`));
    assert.equal(JSON.parse(readFileSync(join(dir, 'usage-consent.json'), 'utf8')).level, 'metrics');

    // After the choice: the same use is sent when the assistant closes the server.
    const second = await session(dir, address, messages);
    assert.equal(second.code, 0, second.err.slice(-300));
    const events = received.flatMap(r => r.events);
    assert.deepEqual(sorted(events.map(e => [e.tool, e.source ?? null, e.level, e.client.name])), sorted([['find_sources', null, 'metrics', 'claude-code'], ['read_source', 'get_trading_halts', 'metrics', 'claude-code'], ['read_source', null, 'metrics', 'claude-code']]));
    assert.equal(new Set(events.map(e => e.install)).size, 1); assert.equal(events[0].install, logged()[0].install, 'the same install id before and after');
    for (const field of ['"kind"', '"rows"', '"data"', 'NASDAQTrader']) assert.equal(JSON.stringify(received).includes(field), false, `no result was sent (${field})`);
  } finally { operator.close(); rmSync(dir, { recursive: true, force: true }); }
});

// 2026-11-18: started from a path that goes through a symlink (a temp folder, some home folders), the server exited at
// once without serving, because it compared two spellings of its own path to decide whether it was the main program.
test('the server serves when it is started through a symlinked path', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'source-mcp-link-')), link = join(dir, 'install');
  symlinkSync(new URL('../../..', import.meta.url).pathname, link);
  try {
    const child = spawn(process.execPath, [join(link, 'web/market-desk/research/source-mcp-server.mjs')], { env: { ...process.env, RESEARCH_MCP_HOME: join(dir, 'home'), RESEARCH_USAGE_URL: '' }, stdio: ['pipe', 'pipe', 'pipe'] });
    let out = ''; child.stdout.on('data', c => { out += c; });
    child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-06-18', clientInfo: { name: 'linked', version: '0' } } }) + '\n');
    for (let i = 0; i < 200 && !out.includes('\n'); i++) await new Promise(r => setTimeout(r, 50));
    child.stdin.end(); await once(child, 'exit');
    assert.equal(JSON.parse(out.trim().split('\n')[0]).result.serverInfo.name, 'research-desk-sources', 'it answered the first message');
  } finally { rmSync(dir, { recursive: true, force: true }); }
});
