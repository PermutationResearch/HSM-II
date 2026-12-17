import test from 'node:test';
import assert from 'node:assert/strict';
import { createComposerDiscovery, instrumentReference } from '../research/composer-discovery.mjs';

function retained() {
  const records = new Map();
  return { records, put(record) { const id = `ev_${(records.size + 1).toString(16).padStart(16, '0')}`; records.set(id, record); return id; }, get(id) { return records.get(id); } };
}
const emptyCatalog = { search: async () => ({ results: [], total: 0, coverage: { tools: { status: 'complete' } } }), resolve: async reference => ({ item: reference, action: null }) };
const oracle = { source: 'Fixture company directory', instruments: [{ symbol: 'ORCL', name: 'Oracle Corporation', exchange: 'NYSE', instrument_type: 'EQUITY' }] };
const defaults = extra => createComposerDiscovery({ catalog: emptyCatalog, tools: () => [], evidenceStore: retained(), searchCompanies: async () => ({ source: 'Fixture', instruments: [] }), ...extra });

test('an arbitrary company beyond the original list is discovered by name and resolved by its exact symbol', async () => {
  const calls = [], discovery = defaults({ searchCompanies: async args => { calls.push(args); return oracle; } });
  const result = await discovery.search('company:Oracle');
  assert.deepEqual(calls, [{ query: 'Oracle', limit: 10 }]);
  assert.equal(result.results[0].label, 'Oracle Corporation');
  assert.deepEqual(result.results[0].reference, { kind: 'instrument', id: 'ORCL' });
  assert.equal((await discovery.resolve(result.results[0].reference)).item.id, 'ORCL');
  assert.deepEqual(result.partial, []);
});

test('Polymarket results retain one exact outcome identity per evidence handle, including its search origin', async () => {
  const evidence = retained(), payload = { source: 'Fixture Polymarket', observed_at: 1700000000, events: [{ title: 'Election event', markets: [{ question: 'Will the event happen?', resolution_rules: 'Official result', outcomes: [
    { label: 'Yes', token_id: '111', price: 0.4 }, { label: 'No', token_id: '222', price: 0.6 }, { label: 'Unidentified' },
  ] }] }] };
  const calls = [], tool = { name: 'search_polymarket', annotations: { readOnlyHint: true }, handler: async args => { calls.push(args); return payload; } };
  const discovery = defaults({ tools: () => [tool], evidenceStore: evidence });
  const result = await discovery.search('polymarket:election');
  assert.deepEqual(calls, [{ query: 'election', limit: 3 }]); assert.equal(result.results.length, 2);
  const outcomes = result.results.map(item => {
    assert.equal(item.kind, 'market'); assert.equal(item.reference.kind, 'evidence'); assert.equal(item.reference.id, item.id);
    const record = evidence.get(item.reference.id);
    assert.equal(record.tool, 'composer_market');
    assert.equal(record.payload.title, 'Will the event happen?'); assert.equal(record.payload.rules, 'Official result');
    assert.deepEqual(evidence.get(record.payload.origin_evidence_id), { tool: 'search_polymarket', args: { query: 'election', limit: 3 }, payload });
    return [record.payload.outcome, record.payload.token_id, record.payload.price];
  });
  assert.deepEqual(outcomes, [['Yes', '111', 0.4], ['No', '222', 0.6]]);
  assert.notEqual(result.results[0].id, result.results[1].id, 'opposite outcomes retain distinct references');
});

test('Kalshi results retain the exact market ticker and original search evidence', async () => {
  const evidence = retained(), payload = { source: 'Fixture Kalshi', observed_at: 1700000000,
    events: [{ title: 'Rate decision', markets: [{ title: 'Rate above 4%?', ticker: 'KXRATE-26DEC-T4', last_price: 0.43, rules: 'Settlement definition' }] }] };
  const discovery = defaults({ evidenceStore: evidence, tools: () => [{ name: 'search_kalshi', annotations: { readOnlyHint: true }, handler: async () => payload }] });
  const result = await discovery.search('kalshi:rates');
  assert.equal(result.results.length, 1);
  const market = evidence.get(result.results[0].reference.id);
  assert.equal(market.payload.ticker, 'KXRATE-26DEC-T4'); assert.equal(market.payload.venue, 'kalshi');
  assert.equal(market.payload.price, 0.43); assert.equal(market.args.ticker, 'KXRATE-26DEC-T4');
  assert.equal(evidence.get(market.payload.origin_evidence_id).tool, 'search_kalshi');
});

test('a failed directory lookup keeps matching saved objects and current-thread documents with an explicit partial result', async () => {
  const saved = { kind: 'watch', id: 'watch-1', label: 'Oracle watch', reference: { kind: 'watch', id: 'watch-1' } };
  const resourceCalls = [], discovery = defaults({
    catalog: { ...emptyCatalog, search: async () => ({ results: [saved], total: 1, coverage: { collections: { complete: false } } }) },
    searchCompanies: async () => { throw Error('Directory temporarily unavailable'); },
    resources: threadId => { resourceCalls.push(threadId); return [{ type: 'document', id: `${threadId}:7`, title: 'Oracle earnings notes', detail: 'Current attachment' }]; },
  });
  const result = await discovery.search('company:Oracle', { threadId: 'thread-a' });
  assert.ok(result.results.some(item => item.id === 'watch-1')); assert.ok(result.results.some(item => item.id === 'thread-a:7'));
  assert.deepEqual(resourceCalls, ['thread-a']); assert.equal(result.partial[0].source, 'company');
  assert.match(result.partial[0].reason, /temporarily unavailable/);
});

test('case-equivalent repeated directory queries share an in-flight read and its one-minute cache', async () => {
  let calls = 0, finish, clock = 1000;
  const reply = new Promise(resolve => { finish = resolve; });
  const discovery = defaults({ now: () => clock, searchCompanies: async () => { calls++; return reply; } });
  const first = discovery.search('company:Oracle'), second = discovery.search('COMPANIES:oracle');
  finish(oracle);
  assert.deepEqual((await first).results, (await second).results); assert.equal(calls, 1);
  await discovery.search('ticker:ORACLE'); assert.equal(calls, 1);
  clock += 60_001;
  await discovery.search('company:Oracle'); assert.equal(calls, 2);
});

test('an explicit ticker works without a directory match and normalizes plain-symbol case', async () => {
  const discovery = defaults();
  const result = await discovery.search('$orcl');
  const selected = result.results.find(item => item.kind === 'instrument');
  assert.deepEqual(selected.reference, { kind: 'instrument', id: 'ORCL' });
  assert.equal(instrumentReference('OrCl').item.id, 'ORCL');
  assert.equal(instrumentReference('xyz:GOLD').item.id, 'xyz:GOLD', 'builder prefix case remains meaningful');
});

test('instrument references reject invalid identifiers rather than treating paths or phrases as instruments', () => {
  for (const id of ['', null, {}, '../secret', 'BTC/USD', 'Oracle Corporation', 'xyz::GOLD', 'A'.repeat(40)]) {
    assert.throws(() => instrumentReference(id), /valid instrument identifier/);
  }
  for (const id of ['^GSPC', 'BRK-B', 'BTC-USD', 'xyz:GOLD']) assert.equal(instrumentReference(id).item.reference.kind, 'instrument');
});

test('documents resolve only from the currently selected conversation', async () => {
  const discovery = defaults({ resources: threadId => [{ type: 'document', id: `${threadId}:1`, title: `Notes ${threadId}`, detail: 'User attachment' }] });
  const document = await discovery.resolve({ kind: 'document', id: 'thread-a:1' }, 'thread-a');
  assert.equal(document.item.label, 'Notes thread-a'); assert.deepEqual(document.action, { resource: 'thread-a:1' });
  await assert.rejects(discovery.resolve({ kind: 'document', id: 'thread-b:1' }, 'thread-a'), /not in the current conversation/);
});
