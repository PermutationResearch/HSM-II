import test from 'node:test';
import assert from 'node:assert/strict';
import { createSentinelInspector, createSentinelReputation } from '../comparison/sentinel-inspection.mjs';

test('sends selected content to Sentinel in observe mode and reports its assessment', async () => {
  let request;
  const inspect = createSentinelInspector({ baseUrl: 'http://localhost:8000', apiKey: 'test', fetchImpl: async (url, options) => {
    request = { url: url.href, ...options };
    return { ok: true, json: async () => ({ suspicious: true, reason: 'prompt-injection', _meta: { degraded: false, enforcement: { mode: 'observe', shadowMode: true } } }) };
  } });
  const result = await inspect('source text');
  assert.equal(request.url, 'http://localhost:8000/inspect');
  assert.deepEqual(JSON.parse(request.body), { prompt: 'source text', mode: 'observe', shadowMode: true });
  assert.equal(result.suspicious, true);
  assert.equal(result.degraded, false);
});

test('does not present an unconfirmed observe-mode response as an inspection', async () => {
  const inspect = createSentinelInspector({ baseUrl: 'http://localhost', apiKey: 'test', fetchImpl: async () => ({ ok: true, json: async () => ({ suspicious: false }) }) });
  await assert.rejects(inspect('text'), /did not confirm observe mode/);
});

test('reads the explicitly named subject and preserves Sentinel score maturity', async () => {
  let url;
  const lookup = createSentinelReputation({ baseUrl: 'http://localhost:8000', apiKey: 'test', fetchImpl: async input => {
    url = input;
    return { ok: true, json: async () => ({ combinedScore: -20, confidence: 0.3, evidenceStatus: 'thin_file', modelVersion: 'v1', reasonCodes: ['few_events'] }) };
  } });
  const result = await lookup('tool:example:search:v1');
  assert.equal(url.searchParams.get('query'), 'tool:example:search:v1');
  assert.equal(result.score, -20);
  assert.equal(result.evidenceStatus, 'thin_file');
  assert.deepEqual(result.reasonCodes, ['few_events']);
});
