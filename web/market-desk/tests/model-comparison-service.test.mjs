import test from 'node:test';
import assert from 'node:assert/strict';
import { createModelComparisonService } from '../research/model-comparison-service.mjs';
import { createHearthResearchServer } from '../research/hearth-mcp-server.mjs';
import { handleMcpMessage } from '../agent-mcp.mjs';

test('compares selected providers, grounds figures, inspects context and synthesizes their opinions', async () => {
  const seen = [], inspected = [];
  const call = id => async input => { seen.push({ id, input }); return { content: seen.filter(row => row.id === id).length > 1 ? 'Both describe uncertainty.' : `The price is 999 dollars. Perspective from ${id}.` }; };
  const compare = createModelComparisonService({ calls: { alpha: call('alpha'), beta: call('beta') }, inspector: async text => { inspected.push(text); return { status: 'inspected', suspicious: true }; } });
  const result = await compare({ question: 'What is the outlook?', context: 'Source text', providers: ['alpha', 'beta'], inspect: true });
  assert.deepEqual(inspected, ['Source text']);
  assert.equal(result.inspection.suspicious, true);
  assert.equal(result.results.length, 2);
  assert.ok(result.results.every(item => !item.answer.includes('999')));
  assert.equal(result.synthesis.status, 'answered');
  assert.equal(result.synthesis.provider, 'alpha');
  assert.equal(seen.length, 5, 'each unverified figure gets a repair call before synthesis');
  assert.ok(seen.every(item => item.input.tools.length === 0));
});

test('keeps a successful perspective when another provider fails', async () => {
  const compare = createModelComparisonService({ calls: { a: async () => ({ content: 'A view.' }), b: async () => { throw Error('offline'); } } });
  const result = await compare({ question: 'Explain', providers: ['a', 'b'], inspect: true });
  assert.equal(result.results[0].status, 'answered');
  assert.equal(result.results[1].status, 'error');
  assert.equal(result.synthesis.status, 'unavailable');
  assert.equal(result.inspection.status, 'unavailable');
});

test('a verified-only comparison refuses mixed routes before inspection or model calls', async () => {
  let calls = 0;
  const call = async () => { calls++; return { content: 'answer' }; };
  const compare = createModelComparisonService({ calls: { private: call, ordinary: call }, confidentialProviders: ['private'], inspector: call });
  await assert.rejects(compare({ question: 'Explain', context: 'private text', providers: ['private', 'ordinary'], inspect: true, requireVerified: true }), /Every selected provider/);
  assert.equal(calls, 0);
});

test('verified-only comparison requires receipts for answers and synthesis', async () => {
  const receipt = { status: 'verified', scope: 'router', transport: 'encrypted-to-attested-router' };
  const good = async () => ({ content: 'An answer.', attestation: receipt });
  const compare = createModelComparisonService({ calls: { a: good, b: good }, confidentialProviders: ['a', 'b'] });
  const result = await compare({ question: 'Explain', providers: ['a', 'b'], requireVerified: true });
  assert.ok(result.results.every(row => row.status === 'answered' && row.attestation?.scope === 'router'));
  assert.equal(result.synthesis.attestation.scope, 'router');
  const workload = { status: 'verified', scope: 'workload', transport: 'encrypted-to-attested-workload' };
  const own = async () => ({ content: 'An answer.', attestation: workload });
  const owned = createModelComparisonService({ calls: { a: own, b: own }, confidentialProviders: ['a', 'b'] });
  assert.equal((await owned({ question: 'Explain', providers: ['a', 'b'], requireVerified: true })).synthesis.attestation.scope, 'workload');
  const missing = createModelComparisonService({ calls: { a: good, b: async () => ({ content: 'no receipt' }) }, confidentialProviders: ['a', 'b'] });
  const failed = await missing({ question: 'Explain', providers: ['a', 'b'], requireVerified: true });
  assert.equal(failed.results[1].status, 'error');
  assert.equal(failed.synthesis.status, 'unavailable');
  const mismatch = async () => ({ content: 'answer', attestation: { ...workload, transport: 'encrypted-to-attested-router' } });
  const mismatched = createModelComparisonService({ calls: { a: good, b: mismatch }, confidentialProviders: ['a', 'b'] });
  assert.equal((await mismatched({ question: 'Explain', providers: ['a', 'b'], requireVerified: true })).results[1].status, 'error');
  const cpuOnly = async () => ({ content: 'answer', attestation: { status: 'verified', scope: 'cpu', transport: 'encrypted-to-attested-cpu' } });
  const incomplete = createModelComparisonService({ calls: { a: good, b: cpuOnly }, confidentialProviders: ['a', 'b'] });
  assert.equal((await incomplete({ question: 'Explain', providers: ['a', 'b'], requireVerified: true })).results[1].status, 'error', 'a CPU quote does not prove the complete inference workload');
});

test('repairs an ordinary sentence flagged by the numeric guard instead of discarding it', async () => {
  const call = async ({ messages }) => {
    if (messages[0].content.startsWith('Rewrite one sentence')) return { content: 'An advantage is local access.' };
    if (messages[0].role === 'system' && messages[0].content.startsWith('Compare the supplied')) return { content: 'Both mention local access.' };
    return { content: 'One advantage is local access.' };
  };
  const compare = createModelComparisonService({ calls: { a: call, b: call } });
  const result = await compare({ question: 'Explain advantages', providers: ['a', 'b'] });
  assert.ok(result.results.every(item => /^(?:One|An) advantage is local access\.$/.test(item.answer)));
});

test('Hearth exposes the same explicitly configured comparison service', async () => {
  const calls = { a: async () => ({ content: 'A view.' }), b: async () => ({ content: 'Another view.' }) };
  const server = createHearthResearchServer({ venueCompare: {}, modelComparison: createModelComparisonService({ calls }) });
  const tool = server.tools.find(item => item.name === 'compare_model_perspectives');
  assert.ok(tool);
  const result = await tool.handler({ question: 'Explain', providers: ['a', 'b'] });
  assert.deepEqual(result.results.map(item => item.id), ['a', 'b']);
  assert.equal(result.synthesis.status, 'answered');
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'compare_model_perspectives', arguments: { question: 'Explain', providers: ['a', 'b'] } } }, server);
  assert.equal(reply.result.isError, false);
  assert.equal(reply.result.structuredContent.synthesis.status, 'answered');
});

test('MCP exposes the verified-only gate and refuses ordinary routes before sending content', async () => {
  let sent = 0;
  const call = async () => { sent++; return { content: 'answer' }; };
  const server = createHearthResearchServer({ venueCompare: {}, modelComparison: createModelComparisonService({ calls: { a: call, b: call }, inspector: call }) });
  const listed = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/list' }, server);
  const tool = listed.result.tools.find(item => item.name === 'compare_model_perspectives');
  assert.equal(tool.inputSchema.properties.requireVerified.type, 'boolean');
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: tool.name, arguments: { question: 'private question', context: 'private context', providers: ['a', 'b'], inspect: true, requireVerified: true } } }, server);
  assert.equal(reply.result.isError, true);
  assert.match(reply.result.content[0].text, /Every selected provider/);
  assert.equal(sent, 0);
  const invalid = await handleMcpMessage({ jsonrpc: '2.0', id: 3, method: 'tools/call', params: { name: tool.name, arguments: { question: 'private question', providers: ['a', 'b'], requireVerified: 'true' } } }, server);
  assert.ok(invalid.error, 'MCP must reject a non-boolean verification requirement');
  assert.equal(sent, 0);
});

test('MCP retains receipts from explicitly registered verified-provider fixtures', async () => {
  const receipt = { status: 'verified', scope: 'workload', transport: 'encrypted-to-attested-workload' };
  let modelCalls = 0, inspections = 0;
  const call = async () => { modelCalls++; return { content: 'A perspective.', attestation: receipt }; };
  const inspector = async () => { inspections++; return { status: 'inspected', suspicious: false }; };
  const server = createHearthResearchServer({ venueCompare: {}, modelComparison: createModelComparisonService({ calls: { a: call, b: call }, confidentialProviders: ['a', 'b'], inspector }) });
  const reply = await handleMcpMessage({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'compare_model_perspectives', arguments: { question: 'Explain', context: 'fixture', providers: ['a', 'b'], inspect: true, requireVerified: true } } }, server);
  assert.equal(reply.result.isError, false);
  assert.deepEqual(reply.result.structuredContent.results.map(row => row.attestation), [receipt, receipt]);
  assert.deepEqual(reply.result.structuredContent.synthesis.attestation, receipt);
  assert.equal(modelCalls, 3);
  assert.equal(inspections, 1);
  assert.equal(reply.result.structuredContent.context, undefined, 'the MCP reply excludes the supplied context');
});
