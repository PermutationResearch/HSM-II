import test from 'node:test';
import assert from 'node:assert/strict';
import { compareModels } from '../comparison/model-comparison.mjs';

test('compares the same question and context without exposing tools, and keeps each answer', async () => {
  const inputs = [], arrived = [];
  const model = id => ({ id, call: async input => { inputs.push(input); return { content: `View from ${id}` }; } });
  const comparison = await compareModels({ question: 'What follows?', context: 'Evidence: a source.', models: [model('one'), model('two')], onResult: result => arrived.push(result.id) });
  assert.deepEqual(comparison.results.map(r => r.answer), ['View from one', 'View from two']);
  assert.deepEqual(inputs[0], inputs[1]);
  assert.deepEqual(inputs[0].tools, []);
  assert.match(inputs[0].messages[1].content, /Evidence: a source/);
  assert.equal(arrived.length, 2);
  assert.equal(comparison.context, 'Evidence: a source.');
});

test('reports a failed model while retaining the other answer', async () => {
  const result = await compareModels({ question: 'Explain', models: [{ id: 'a', call: async () => { throw Error('offline'); } }, { id: 'b', call: async () => ({ content: 'Available' }) }] });
  assert.deepEqual(result.results, [{ id: 'a', status: 'error', error: 'offline' }, { id: 'b', status: 'answered', answer: 'Available' }]);
});

test('rejects duplicate model identities and propagates cancellation', async () => {
  const call = async () => ({ content: 'answer' });
  await assert.rejects(compareModels({ question: 'Q', models: [{ id: 'a', call }, { id: 'a', call }] }), /distinct/);
  const controller = new AbortController(); controller.abort();
  await assert.rejects(compareModels({ question: 'Q', models: [{ id: 'a', call }, { id: 'b', call }], signal: controller.signal }), { name: 'AbortError' });
});
