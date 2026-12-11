import test from 'node:test';
import assert from 'node:assert/strict';
import { createComposerCatalog } from '../research/composer-catalog.mjs';

const readTool = () => ({ name: 'read_saved', description: 'Read retained Research metadata.',
  annotations: { readOnlyHint: true }, inputSchema: { type: 'object', required: ['id'], properties: { id: { type: 'string' } }, additionalProperties: false },
  handler: () => { throw Error('Catalog must not execute tools'); } });
const source = () => ({ id: 'new-provider', title: 'New provider', provider: 'https://api.provider.example/v1',
  tools: [{ name: 'read_saved', group: 'saved_records' }], feeds: ['read_saved'], limits: 'Read quota', terms: 'Provider terms' });
const book = () => ({ id: 'saved_book', title: 'Saved Research playbook', description: 'Review saved Research.',
  commands: [{ name: 'refresh', description: 'Refresh the saved view' }] });

test('new registered tools, sources, playbooks and commands appear without editing the composer', () => {
  const tools = [readTool()], sources = [source()], books = [book()];
  const catalog = createComposerCatalog({ tools: () => tools, sources: () => sources, playbooks: () => books });
  assert.deepEqual(catalog.catalog().items.map(item => item.kind), ['tool', 'source', 'playbook', 'command']);
  tools.push({ ...readTool(), name: 'new_capability' });
  sources.push({ ...source(), id: 'another-provider' }); books.push({ ...book(), id: 'another_book' });
  const updated = catalog.catalog();
  assert.equal(updated.coverage.tools.count, 2); assert.equal(updated.coverage.sources.count, 2);
  assert.equal(updated.coverage.playbooks.count, 2); assert.equal(updated.coverage.commands.count, 2);
  assert.equal(updated.coverage.tools.status, 'complete');
});

test('full required input schemas survive while tool handlers and private actions never enter browser metadata', async () => {
  const tool = readTool(), action = { tool: 'read_saved', args: { id: 'record-1', private_action_marker: 'host only' } };
  const catalog = createComposerCatalog({ tools: () => [tool], collections: () => [{ type: 'document', id: 'record-1', title: 'Saved document', detail: 'A retained document', read_only: true, action }] });
  const publicCatalog = catalog.catalog(), capability = publicCatalog.items.find(item => item.kind === 'tool');
  assert.deepEqual(capability.schema, tool.inputSchema); assert.deepEqual(capability.reference, { kind: 'tool', id: 'read_saved' });
  assert.equal(capability.read_only, true); assert.equal(capability.preview_only, false);
  capability.schema.required.push('changed'); assert.deepEqual(tool.inputSchema.required, ['id'], 'metadata copies cannot change registered schemas');
  const encoded = JSON.stringify(publicCatalog);
  assert.ok(!encoded.includes('private_action_marker')); assert.ok(!encoded.includes('handler')); assert.ok(!encoded.includes('host only'));
  const resolved = await catalog.resolve({ kind: 'document', id: 'record-1' });
  assert.deepEqual(resolved.action, action); assert.equal(resolved.item.read_only, true);
});

test('write tools and unclassified handlers are marked preview-only and are never invoked', async () => {
  let calls = 0;
  const tools = [{ name: 'save_watch', description: 'Save a watch.', annotations: { readOnlyHint: false }, inputSchema: { type: 'object' }, handler: () => calls++ },
    { name: 'unclassified', description: 'An unclassified tool.', handler: () => calls++ }];
  const catalog = createComposerCatalog({ tools: () => tools });
  for (const item of catalog.catalog().items) { assert.equal(item.read_only, false); assert.equal(item.preview_only, true); assert.match(item.action_description, /after you send it/); }
  await catalog.search('watch'); await catalog.resolve({ kind: 'tool', id: 'save_watch' });
  assert.equal(calls, 0);
});

test('source aliases and registered groups are derived from manifests and associated tool metadata', async () => {
  const tool = { ...readTool(), groups: ['research_records'] };
  const catalog = createComposerCatalog({ tools: () => [tool], sources: [source()] });
  const item = catalog.catalog().items.find(item => item.kind === 'source');
  assert.deepEqual(item.aliases, ['new-provider', 'New provider', 'api.provider.example', 'new provider']);
  assert.deepEqual(item.groups, ['saved_records', 'research_records']);
  assert.deepEqual(item.capabilities, [{ id: 'read_saved', label: 'saved' }], 'source cards expose registered capabilities without tool handlers');
  assert.deepEqual(catalog.catalog().items[0].source, [{ id: 'new-provider', label: 'New provider' }]);
  assert.ok((await catalog.search('api.provider.example')).results.some(result => result.kind === 'source'));
  assert.ok((await catalog.search('research_records')).results.some(result => result.kind === 'source'));
});

test('search merges every launcher collection type and new types, with truthful truncation and absent-type metadata', async () => {
  const kinds = ['dashboard', 'card', 'series', 'watch', 'idea', 'hypothesis', 'pin', 'future_collection'];
  const entries = kinds.map((type, i) => ({ type, id: `saved-${i}`, title: `Saved ${type}`, detail: 'Existing saved object', action: { tool: 'read_saved', args: { id: `saved-${i}` } } }));
  const calls = [], catalog = createComposerCatalog({ tools: () => [readTool()], playbooks: () => [book()], search: async args => { calls.push(args); return { results: entries, total: 80 }; } });
  const result = await catalog.search('saved', { limit: 40 });
  for (const kind of kinds) assert.ok(result.results.some(item => item.kind === kind), `includes ${kind}`);
  assert.deepEqual(calls, [{ query: 'saved', limit: 40 }]);
  assert.equal(result.coverage.launcher.total, 80); assert.equal(result.coverage.launcher.truncated, true);
  assert.equal(result.coverage.collections.total, null); assert.equal(result.coverage.collections.complete, false);
  assert.equal(result.coverage.collections.types.find(item => item.kind === 'pin').count, 1);
  const smaller = await catalog.search('saved', { limit: 2 }); assert.equal(smaller.results.length, 2);
  const absent = createComposerCatalog({ search: () => ({ results: [], total: 0 }) });
  const absentPins = (await absent.search('missing')).coverage.collections.types.find(item => item.kind === 'pin');
  assert.deepEqual(absentPins, { kind: 'pin', count: 0, status: 'not_returned', complete: false });
  assert.equal(absent.catalog().coverage.collections.types.find(item => item.kind === 'pin').count, null, 'an unqueried collection is not claimed empty');
});

test('local host collections join browse, search and resolve without an entity call or public action args', async () => {
  const action = { collection: 'jobs', method: 'listComparisons', id: 'c1' };
  const objects = [{ type: 'comparison', id: 'c1', title: 'Saved BTC comparison', detail: 'Retained research', read_only: true, action }];
  const coverage = { comparisons: { returned: 1, limit: 50, complete: false } };
  const catalog = createComposerCatalog({ collections: () => ({ items: objects, coverage }) });
  const initial = catalog.catalog();
  assert.equal(initial.items[0].kind, 'comparison'); assert.equal(initial.items[0].read_only, true);
  assert.deepEqual(initial.coverage.collections.listings, coverage);
  assert.equal((await catalog.search('BTC')).results[0].id, 'c1');
  assert.deepEqual((await catalog.resolve({ kind: 'comparison', id: 'c1' })).action, action);
  objects.push({ ...objects[0], type: 'job', id: 'job-2', title: 'New saved job' });
  assert.ok(catalog.catalog().items.some(item => item.kind === 'job'));
  objects.shift();
  await assert.rejects(catalog.resolve({ kind: 'comparison', id: 'c1' }), /no longer available/);
});

test('resolve looks up stable IDs afresh and ignores text or actions supplied by the client', async () => {
  const tools = [readTool()], objects = [{ type: 'watch', id: 'watch-1', title: 'Saved watch', action: { tool: 'read_saved', args: { id: 'watch-1' } } }];
  const catalog = createComposerCatalog({ tools: () => tools, search: () => ({ results: objects, total: objects.length }) });
  const tool = await catalog.resolve({ kind: 'tool', id: 'read_saved', label: 'Client text', action: { tool: 'delete_all' } });
  assert.equal(tool.item.label, 'read saved'); assert.deepEqual(tool.action, { tool: 'read_saved' });
  assert.equal((await catalog.resolve({ kind: 'watch', id: 'watch-1' })).item.label, 'Saved watch');
  objects.length = 0;
  await assert.rejects(catalog.resolve({ kind: 'watch', id: 'watch-1' }), /no longer available/);
  tools.length = 0;
  objects.push({ type: 'tool', id: 'read_saved', title: 'A stale tool result', action: { tool: 'read_saved' } });
  await assert.rejects(catalog.resolve({ kind: 'tool', id: 'read_saved' }), /no longer available/);
  assert.equal((await catalog.search('stale')).results.length, 0, 'launcher results cannot resurrect an unregistered tool');
});

test('unavailable collection search does not hide registered capabilities or claim saved objects are absent', async () => {
  const catalog = createComposerCatalog({ tools: () => [readTool()], search: async () => { throw Error('Local collection index unavailable'); } });
  const result = await catalog.search('read');
  assert.equal(result.results[0].id, 'read_saved'); assert.equal(result.coverage.launcher.status, 'unavailable');
  assert.equal(result.coverage.collections.count, null);
  assert.equal(result.coverage.collections.types.find(item => item.kind === 'watch').status, 'unavailable');
});
