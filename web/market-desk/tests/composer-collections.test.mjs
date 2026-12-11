import test from 'node:test';
import assert from 'node:assert/strict';
import { createComposerCollections } from '../research/composer-collections.mjs';

function fixture({ jobs: jobChanges = {}, desk: deskChanges = {}, cards: cardChanges = {}, products = [] } = {}) {
  const forbidden = label => () => assert.fail(`A saved-object preview must not ${label}`);
  const jobs = {
    listComparisons: () => [], listScenarios: () => [], list: () => [],
    listPolymarketWatches: () => [], listWorkspace: () => [],
    ...jobChanges,
  };
  const desk = {
    series: { status: () => ({ series: [] }), getSeries: forbidden('fetch a live series'), load: forbidden('load an unrequested series') },
    watches: { listWatches: () => ({ watches: [] }) },
    ideas: { openIdeas: () => [], decayCheck: forbidden('check idea decay') },
    research: { list: () => ({ hypotheses: [] }), grade: forbidden('grade a hypothesis') },
    memory: { listPins: () => ({ pins: [] }) },
    ...deskChanges,
  };
  const cards = { list: () => ({ cards: [], dashboards: [] }), render: forbidden('refresh a card'), ...cardChanges };
  const tools = () => [{ name: 'get_workspace_signal', inputSchema: { properties: { product: { enum: products } } } }];
  return createComposerCollections({ jobs, desk, cards, tools });
}

test('a new public experiment family appears without adding a composer-specific family list', async () => {
  const saved = { id: 'yield-01', question: 'Does the yield curve predict the next move?', product: 'rates', created_at: 123, result: { observations: 42 } };
  const collections = fixture({ jobs: {
    listYieldCurveExperiments: () => [{ id: saved.id, question: saved.question, product: saved.product }],
    getYieldCurveExperiment: id => { assert.equal(id, saved.id); return saved; },
  } });
  const { items, coverage } = collections.collections();
  const entry = items.find(item => item.type === 'yield-curve-experiment');
  assert.equal(entry.id, saved.id);
  assert.equal(entry.title, saved.question);
  assert.deepEqual(entry.action, { collection: 'local', kind: 'yield-curve-experiment', id: saved.id });
  assert.equal(entry.read_only, true);
  assert.equal(coverage.find(row => row.kind === 'yield-curve-experiment').status, 'available');
  assert.deepEqual(await collections.readStored({ item: { kind: entry.type, id: entry.id }, action: entry.action }), saved);
});

test('catalog identities preserve stored IDs independently of readable labels and object family', async () => {
  const collections = fixture({ jobs: {
    listComparisons: () => [{ id: 'shared-id', question: 'Compare BTC venues', product: 'venues' }],
    getComparison: id => ({ id, question: 'Compare BTC venues', result: { spread: 3 } }),
    listScenarios: () => [{ id: 'shared-id', name: 'A named scenario', scenario: { event: 'Meeting' } }],
    list: () => [{ id: 'signal-01', name: 'My saved signal', symbol: 'BTC' }],
  }, desk: {
    memory: { listPins: () => ({ pins: [{ id: 'pin-01', title: 'Book evidence' }] }) },
  }, cards: { list: () => ({ cards: [{ id: 'card-01', title: 'BTC depth', source: 'backpack_book' }], dashboards: [{ name: 'Opening desk', cards: 1 }] }) } });
  const { items } = collections.collections();
  assert.deepEqual(items.map(({ type, id, title }) => [type, id, title]), [
    ['comparison', 'shared-id', 'Compare BTC venues'],
    ['scenario', 'shared-id', 'A named scenario'],
    ['research-signal', 'signal-01', 'My saved signal'],
    ['pin', 'pin-01', 'Book evidence'],
    ['card', 'card-01', 'BTC depth'],
    ['dashboard', 'Opening desk', 'Opening desk'],
  ]);
  assert.equal((await collections.readStored({ item: { kind: 'comparison', id: 'shared-id' } })).question, 'Compare BTC venues');
  assert.equal((await collections.readStored({ item: { kind: 'scenario', id: 'shared-id' } })).name, 'A named scenario');
  assert.equal(await collections.readStored({ item: { kind: 'comparison', id: 'missing-id' } }), null);
});

test('a stored series preview reads its retained series ID without requesting a live instrument', async () => {
  const id = 'equity:yahoo:NVDA:1d', retained = { series_id: id, stored: true, rows: [{ time: 123, close: 7 }] };
  const collections = fixture({ desk: {
    series: {
      status: () => ({ series: [{ series_id: id, symbol: 'NVDA', rows: 1, source: 'Yahoo' }] }),
      load: async args => { assert.deepEqual(args, { series_id: id }); return retained; },
      getSeries: () => assert.fail('A stored-series preview fetched live prices'),
    },
  } });
  const entry = collections.collections().items.find(item => item.type === 'series');
  assert.equal(entry.id, id);
  assert.equal(entry.title, 'NVDA');
  assert.deepEqual(await collections.readStored({ item: { kind: entry.type, id: entry.id } }), retained);
});

test('hypothesis, idea and card previews use the saved record rather than grading, decay or rendering', async () => {
  const collections = fixture({ desk: {
    research: { list: () => ({ hypotheses: [{ id: 'h-1', statement: 'A frozen condition', last_grade: { status: 'pending' } }] }), grade: () => assert.fail('A preview graded a hypothesis') },
    ideas: { openIdeas: () => [{ id: 'i-1', title: 'An existing idea' }], decayCheck: () => assert.fail('A preview checked idea decay') },
  }, cards: {
    list: () => ({ cards: [{ id: 'c-1', title: 'Frozen market card', source: 'morpho_markets' }], dashboards: [] }),
    render: () => assert.fail('A preview refreshed a card source'),
  } });
  assert.equal((await collections.readStored({ item: { kind: 'hypothesis', id: 'h-1' } })).statement, 'A frozen condition');
  assert.equal((await collections.readStored({ item: { kind: 'idea', id: 'i-1' } })).title, 'An existing idea');
  assert.equal((await collections.readStored({ item: { kind: 'card', id: 'c-1' } })).source, 'morpho_markets');
});

test('rule families come from the registered product schema and retain retired records', async () => {
  const known = ['custom-desk', 'new-program'];
  const collections = fixture({ products: known, jobs: {
    listWorkspace: (product, options) => {
      assert.ok(known.includes(product), `Unexpected hardcoded product ${product}`);
      assert.deepEqual(options, { includeRetired: true });
      return [{ id: 'same-rule-id', name: `${product} threshold`, product, retired: true, record: { selection: { rule: [{ id: 'close', op: '>', value: 2 }] } } }];
    },
  } });
  const entries = collections.collections().items.filter(item => item.type.startsWith('rule-'));
  assert.deepEqual(entries.map(entry => [entry.type, entry.id, entry.title]), [
    ['rule-custom-desk', 'same-rule-id', 'custom-desk threshold'],
    ['rule-new-program', 'same-rule-id', 'new-program threshold'],
  ]);
  for (const entry of entries) assert.equal((await collections.readStored({ item: { kind: entry.type, id: entry.id } })).retired, true);
});

test('capped list results disclose possible truncation instead of claiming complete coverage', () => {
  const rows = count => Array.from({ length: count }, (_, index) => ({ id: String(index), name: `Record ${index}` }));
  const collections = fixture({ jobs: {
    listYieldCurveExperiments: () => rows(50), listComparisons: () => rows(50),
    listScenarios: () => rows(30), listPolymarketWatches: () => rows(100),
  } });
  const { coverage } = collections.collections();
  for (const [kind, cap] of [['yield-curve-experiment', 50], ['comparison', 50], ['scenario', 30], ['polymarket-watch', 100]]) {
    const row = coverage.find(entry => entry.kind === kind);
    assert.deepEqual(row, { kind, returned: cap, status: 'possibly_truncated', cap });
  }
  assert.equal(coverage.find(entry => entry.kind === 'watch').status, 'available');
});
