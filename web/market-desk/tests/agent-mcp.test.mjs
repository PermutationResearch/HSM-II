import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { handleMcpMessage, createMcpHttpHandler, validateArguments, MCP_PROTOCOL_VERSIONS } from '../agent-mcp.mjs';

const echo = {
  name: 'echo', description: 'echo', handler: (args) => ({ echoed: args }),
  inputSchema: { type: 'object', additionalProperties: false, required: ['word'], properties: {
    word: { type: 'string', maxLength: 5 }, count: { type: 'integer', minimum: 1, maximum: 3 },
    list: { type: 'array', maxItems: 2, items: { type: 'string', pattern: '^0x[0-9a-f]{2}$' } } } },
};
const failing = { name: 'broken', description: 'fails', inputSchema: { type: 'object', properties: {} }, handler: () => { throw new Error('upstream down'); } };
const server = { tools: [echo, failing], serverInfo: { name: 'test', version: '1' }, instructions: 'read-only' };
const call = (method, params, id = 1) => handleMcpMessage({ jsonrpc: '2.0', id, method, params }, server);

// 1. initialize negotiates a supported protocol version and advertises tools only
{
  const reply = await call('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'c', version: '1' } });
  assert.equal(reply.result.protocolVersion, '2025-06-18');
  assert.deepEqual(reply.result.capabilities, { tools: { listChanged: false } });
  assert.equal(reply.result.instructions, 'read-only');
  const unknown = await call('initialize', { protocolVersion: '1999-01-01' });
  assert.equal(unknown.result.protocolVersion, MCP_PROTOCOL_VERSIONS[0], 'an unknown version gets the latest supported');
}

// 2. tools/list marks every tool read-only; notifications get no reply
{
  const { result } = await call('tools/list', {});
  assert.deepEqual(result.tools.map(t => t.name), ['echo', 'broken']);
  for (const tool of result.tools) assert.deepEqual(tool.annotations, { readOnlyHint: true, destructiveHint: false, idempotentHint: true, openWorldHint: false });
  assert.equal(await handleMcpMessage({ jsonrpc: '2.0', method: 'notifications/initialized' }, server), null);
}

// 3. tools/call validates arguments before the handler runs, and reports handler failures as tool errors
{
  const ok = await call('tools/call', { name: 'echo', arguments: { word: 'hi', count: 2, list: ['0xab'] } });
  assert.deepEqual(ok.result.structuredContent, { echoed: { word: 'hi', count: 2, list: ['0xab'] } });
  assert.equal(JSON.parse(ok.result.content[0].text).echoed.word, 'hi', 'text content mirrors the structured result');
  const cases = [
    [{}, /missing required argument "word"/],
    [{ word: 'toolong' }, /at most 5 characters/],
    [{ word: 'a', count: 1.5 }, /must be an integer/],
    [{ word: 'a', count: 9 }, /at most 3/],
    [{ word: 'a', list: ['0xzz'] }, /item must match/],
    [{ word: 'a', list: ['0x01', '0x02', '0x03'] }, /at most 2 items/],
    [{ word: 'a', extra: true }, /unknown argument "extra"/],
  ];
  for (const [args, message] of cases) {
    const reply = await call('tools/call', { name: 'echo', arguments: args });
    assert.equal(reply.error.code, -32602, JSON.stringify(args));
    assert.match(reply.error.message, message);
  }
  assert.equal((await call('tools/call', { name: 'nope' })).error.code, -32602);
  const broken = await call('tools/call', { name: 'broken', arguments: {} });
  assert.equal(broken.result.isError, true);
  assert.match(broken.result.content[0].text, /broken failed: upstream down/);
  assert.equal((await call('resources/list', {})).error.code, -32601);
  assert.equal((await handleMcpMessage([{ jsonrpc: '2.0', id: 1, method: 'ping' }], server)).error.code, -32600, 'batches are refused');
  assert.equal(validateArguments(echo.inputSchema, 'x'), 'arguments must be an object');
  assert.equal(validateArguments(echo.inputSchema, { word: 'a', x: 1 }), 'unknown argument "x"; accepted: word, count, list', 'an unknown argument names the accepted ones, so the model can correct its call');
}

// 4. HTTP edge: POST only, origin check, body cap, 202 for notifications, protocol header on initialize
{
  const handle = createMcpHttpHandler({ server, maxBodyBytes: 512, originAllowed: (req) => !req.headers.origin || req.headers.origin === 'https://good.example' });
  const http = createServer((request, response) => {
    handle(request, (status, body, headers = {}) => { response.writeHead(status, { 'content-type': 'application/json', ...headers }); response.end(body === null ? '' : JSON.stringify(body)); });
  });
  await new Promise(resolve => http.listen(0, '127.0.0.1', resolve));
  const url = `http://127.0.0.1:${http.address().port}/mcp`;
  const post = (body, headers = {}) => fetch(url, { method: 'POST', headers: { 'content-type': 'application/json', accept: 'application/json, text/event-stream', ...headers }, body: typeof body === 'string' ? body : JSON.stringify(body) });
  try {
    const init = await post({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2025-11-25' } });
    assert.equal(init.status, 200);
    assert.equal(init.headers.get('mcp-protocol-version'), '2025-11-25');
    assert.equal((await post({ jsonrpc: '2.0', method: 'notifications/initialized' })).status, 202);
    assert.equal((await fetch(url)).status, 405, 'no SSE stream');
    assert.equal((await post({ jsonrpc: '2.0', id: 2, method: 'ping' }, { origin: 'https://evil.example' })).status, 403, 'foreign browser origins are refused');
    assert.equal((await post({ jsonrpc: '2.0', id: 3, method: 'ping' }, { origin: 'https://good.example' })).status, 200);
    assert.equal((await post('{not json')).status, 400);
    assert.equal((await post('x'.repeat(600))).status, 413, 'oversized bodies are cut off');
  } finally {
    await new Promise(resolve => http.close(resolve));
  }
}

console.log('agent MCP: version negotiation, read-only annotations, argument validation, tool errors, HTTP edge passed');
