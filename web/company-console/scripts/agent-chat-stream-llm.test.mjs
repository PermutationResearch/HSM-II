import assert from 'node:assert/strict';
import test from 'node:test';

const backend = { provider: 'sglang', baseUrl: 'http://fixture.invalid/v1', model: 'fixture-model', apiKey: 'synthetic-only' };
const delta = text => `data: ${JSON.stringify({ choices: [{ delta: { content: text } }] })}\n`;

async function withProvider(chunks, run, cancelError) {
  const originalFetch = globalThis.fetch;
  let cursor = 0, cancelCalls = 0;
  const body = new ReadableStream({
    pull(controller) {
      if (cursor === chunks.length) { controller.close(); return; }
      controller.enqueue(new TextEncoder().encode(chunks[cursor++]));
    },
    cancel() { cancelCalls += 1; if (cancelError) throw cancelError; },
  }, { highWaterMark: 0 });
  globalThis.fetch = async (url, init) => {
    assert.equal(String(url), 'http://fixture.invalid/v1/chat/completions');
    assert.equal(init?.method, 'POST');
    return new Response(body, { status: 200 });
  };
  try {
    const { streamAgentChat } = await import('../app/lib/agent-chat-stream-llm.ts');
    await run({ body, cancelled: () => cancelCalls,
      stream: write => streamAgentChat({ backend, messages: [{ role: 'user', content: 'fixture' }], maxTokens: 32, temperature: 0, write }) });
  } finally {
    globalThis.fetch = originalFetch;
    if (!body.locked) await body.cancel().catch(() => {});
  }
}

test('consumer rejection stops delivery and propagates the exact original error', async () => {
  const original = new Error('consumer disconnected');
  await withProvider([delta('a'), delta('b')], async ({ stream, body, cancelled }) => {
    const attempted = [];
    await assert.rejects(stream(async event => { attempted.push(event.text); throw original; }), error => error === original);
    assert.deepEqual(attempted, ['a']);
    assert.equal(cancelled(), 1, 'unfinished provider must be cancelled');
    assert.equal(body.locked, false);
  });
});

test('normal provider EOF releases the reader while preserving ordered deltas', async () => {
  await withProvider([delta('a'), delta('b')], async ({ stream, body }) => {
    const delivered = [];
    const full = await stream(async event => delivered.push(event.text));
    assert.equal(full, 'ab');
    assert.deepEqual(delivered, ['a', 'b']);
    assert.equal(body.locked, false, 'finished parser must release its reader');
  });
});

test('provider cancellation failure does not replace the rejected consumer cause', async () => {
  const original = new Error('consumer disconnected');
  await withProvider([delta('a'), delta('b')], async ({ stream, body }) => {
    await assert.rejects(stream(async () => { throw original; }), error => error === original);
    assert.equal(body.locked, false);
  }, new Error('provider cancellation failed'));
});

test('malformed provider lines remain ignorable without losing valid following deltas', async () => {
  await withProvider([': keepalive\n', 'data: {broken\n', delta('valid')], async ({ stream }) => {
    const delivered = [];
    assert.equal(await stream(async event => delivered.push(event.text)), 'valid');
    assert.deepEqual(delivered, ['valid']);
  });
});
