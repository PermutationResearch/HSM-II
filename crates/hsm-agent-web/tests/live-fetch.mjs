import assert from 'node:assert/strict';
import http from 'node:http';
import { once } from 'node:events';
import { pathToFileURL } from 'node:url';

const bindingPath = process.argv[2];
assert.ok(bindingPath, 'usage: node live-fetch.mjs <wasm-bindgen-js>');
const { BrowserAgent } = await import(pathToFileURL(bindingPath));

const requests = [];
const responseClosedAt = new Map();
const aborted = new Set();
const server = http.createServer(async (request, response) => {
  let body = '';
  request.setEncoding('utf8');
  for await (const chunk of request) body += chunk;
  const parsed = JSON.parse(body);
  const prompt = parsed.messages.at(-1)?.content;
  requests.push({ headers: request.headers, parsed, prompt });
  request.on('aborted', () => aborted.add(prompt));
  response.on('close', () => responseClosedAt.set(prompt, performance.now()));

  if (prompt === 'timeout') {
    setTimeout(() => {
      if (!response.destroyed) response.writeHead(204).end();
    }, 500);
    return;
  }

  response.writeHead(200, {
    'content-type': 'text/event-stream',
    'cache-control': 'no-cache',
  });
  response.flushHeaders();
  if (prompt === 'cancel') {
    response.write('data: {"choices":[{"delta":{"content":"partial"}}]}\n\n');
    return;
  }

  response.write('data: {"choices":[{"delta":{"content":"hello "}}]}\n\n');
  setTimeout(() => {
    response.write('data: {"choices":[{"delta":{"content":"from fetch"}}]}\n\n');
    response.write('data: [DONE]\n\n');
    setTimeout(() => response.end(), 400);
  }, 20);
});
server.listen(0, '127.0.0.1');
await once(server, 'listening');
const baseUrl = `http://127.0.0.1:${server.address().port}/v1`;

try {
  const agent = BrowserAgent.openAi(baseUrl, 'node-fetch-proof', undefined, 1_000, 4_194_304);
  const turn = await agent.prompt('stream');
  const events = [];
  let firstDeltaAt;
  while (true) {
    const raw = await agent.nextEvent();
    assert.notEqual(raw, undefined, 'event stream closed before a terminal event');
    const event = JSON.parse(raw);
    events.push(event);
    if (event.type === 'assistant.delta' && firstDeltaAt === undefined) {
      firstDeltaAt = performance.now();
      assert.equal(responseClosedAt.has('stream'), false, 'first chunk arrived only after EOF');
    }
    if (event.type === 'run.completed' || event.type === 'run.failed') break;
  }
  const completedAt = performance.now();
  assert.equal(await turn.result(), 'hello from fetch');
  assert.equal(responseClosedAt.has('stream'), false, '[DONE] waited for response EOF');
  assert.ok(firstDeltaAt <= completedAt);
  assert.deepEqual(events.map((event) => event.seq), events.map((_, index) => index + 1));
  assert.equal(events.filter((event) => event.type === 'run.completed').length, 1);

  const sent = requests.find((entry) => entry.prompt === 'stream');
  assert.equal(sent.headers['content-type'], 'application/json');
  assert.match(sent.headers['idempotency-key'], /^web-[^:]+:1$/);
  assert.equal(sent.parsed.model, 'node-fetch-proof');
  assert.equal(sent.parsed.stream, true);

  const timeoutAgent = BrowserAgent.openAi(baseUrl, 'node-fetch-proof', undefined, 60, 4_194_304);
  const timeoutTurn = await timeoutAgent.prompt('timeout');
  await assert.rejects(timeoutTurn.result(), (error) => {
    assert.equal(error.code, 'reconciliation_required');
    assert.match(error.message, /outcome is unknown/i);
    return true;
  });

  const cancelAgent = BrowserAgent.openAi(baseUrl, 'node-fetch-proof', undefined, 1_000, 4_194_304);
  const cancelTurn = await cancelAgent.prompt('cancel');
  while (true) {
    const event = JSON.parse(await cancelAgent.nextEvent());
    if (event.type === 'assistant.delta') break;
  }
  const cancelledResult = cancelTurn.result();
  assert.equal(cancelTurn.cancel(), true);
  assert.equal(cancelTurn.cancel(), false);
  await assert.rejects(cancelledResult, (error) => error.code === 'cancelled');

  const boundedAgent = BrowserAgent.openAi(baseUrl, 'node-fetch-proof', undefined, 1_000, 32);
  const boundedTurn = await boundedAgent.prompt('stream');
  await assert.rejects(boundedTurn.result(), (error) => {
    assert.equal(error.code, 'reconciliation_required');
    assert.match(error.message, /response exceeds 32 bytes/i);
    return true;
  });

  console.log(JSON.stringify({
    liveFetch: true,
    streamedBeforeEof: true,
    doneBeforeEof: true,
    timeoutFailClosed: true,
    cancellation: true,
    responseBound: true,
    requests: requests.length,
  }));
} finally {
  server.closeAllConnections();
  server.close();
  await once(server, 'close');
}
