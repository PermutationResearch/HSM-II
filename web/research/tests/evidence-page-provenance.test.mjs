import test from 'node:test';
import assert from 'node:assert/strict';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {createEvidenceStore} from '../core/evidence-store.mjs';
import {runAgentTurn} from '../core/local-research-agent.mjs';
import {shapeForModel} from '../core/output-shape.mjs';

function fixture(t) {
  const home = mkdtempSync(join(tmpdir(), 'page-provenance-'));
  let store = createEvidenceStore({home, now: () => 1900000000000});
  t.after(() => { store.close(); rmSync(home, {recursive: true, force: true}); });
  return {
    get store() { return store; },
    reopen() { store.close(); store = createEvidenceStore({home}); },
    page(id, options = {}) { return store.tools()[0].handler({evidence_id: id, ...options}); },
  };
}

test('each list, object, scalar and text page keeps retained declarations across reopening', t => {
  const f = fixture(t), payload = {source: 'Native venue', observed_at: 1794448788,
    provider_time: null, units: {price: 'USD', funding: 'decimal per hour'},
    note: 'Positive funding: longs pay shorts.', rows: [{price: 12}, {price: 13}], text: 'x'.repeat(25000)};
  const id = f.store.put({tool: 'fixture', payload});
  const before = f.page(id, {path: 'rows', limit: 1});
  f.reopen();
  for (const options of [{path: 'rows', offset: 1}, {path: 'rows.0'}, {path: 'rows.0.price'}, {path: 'text', offset: 12000}]) {
    const page = f.page(id, options);
    assert.deepEqual(page.provenance, before.provenance);
    assert.equal(page.provenance.parent_evidence_id, id);
    assert.deepEqual(page.provenance.contexts[0].timestamps, {observed_at: 1794448788, provider_time: null});
    assert.deepEqual(page.provenance.contexts[0].units, {units: payload.units});
    assert.equal(page.provenance.contexts[0].source.source, 'Native venue');
    assert.equal(page.provenance.contexts[0].note, payload.note);
  }
  assert.deepEqual(f.store.get(id).payload, payload, 'old immutable evidence is never rewritten');
});

test('unknown metadata stays null rather than using save time or guessing USD', t => {
  const f = fixture(t), id = f.store.put({tool: 'fixture', args: {currency: 'USD'}, payload: {rows: [{price: 12}]}});
  assert.deepEqual(f.page(id, {path: 'rows'}).provenance.contexts[0],
    {path: '', source: null, timestamps: null, units: null, scope: null, note: null});
});

test('nested and mixed-source results retain scoped metadata without merging sibling observations', t => {
  const f = fixture(t), payload = {source: 'Comparison', observed_at: 100,
    venues: [{source: 'A', observed_at: 90, unit: 'decimal per hour', rows: [1, 2]},
      {source: 'B', observed_at: 95, unit: 'percent per 8 hours', rows: [3, 4]}]};
  const id = f.store.put({tool: 'fixture', payload});
  const contexts = f.page(id, {path: 'venues.-1.rows', limit: 1}).provenance.contexts;
  assert.equal(contexts.length, 2);
  assert.equal(contexts[0].source.source, 'Comparison');
  assert.deepEqual(contexts[1], {path: 'venues.-1', source: {source: 'B'}, timestamps: {observed_at: 95},
    units: {unit: 'percent per 8 hours'}, scope: null, note: null});
  assert.doesNotMatch(JSON.stringify(contexts), /decimal per hour/);
  const all = f.page(id, {path: 'venues'});
  assert.deepEqual(all.items, payload.venues, 'per-row source and units remain on mixed-source pages');
});

test('metadata envelopes and millisecond provider times keep their original field names and values', t => {
  const f = fixture(t), payload = {meta: {source_id: 'venue', observed_at_ms: 1794448788123,
    provider_time: {timestamp: 1794448777000, unit: 'milliseconds'}, metric_units: 'unverified'}, data: {rows: [1, 2]}};
  const id = f.store.put({tool: 'fixture', payload});
  const meta = f.page(id, {path: 'data.rows'}).provenance.contexts.find(c => c.path === 'meta');
  assert.deepEqual(meta.timestamps, {observed_at_ms: 1794448788123, provider_time: payload.meta.provider_time});
  assert.equal(meta.units.metric_units, 'unverified');
});

test('paging an already retained page preserves its original provenance', t => {
  const f = fixture(t), id = f.store.put({tool: 'fixture', payload: {source: 'A', unit: 'USD', observed_at: 42, rows: [1, 2]}});
  const page = f.page(id, {path: 'rows'}), child = f.store.put({tool: 'zoom_evidence', payload: page});
  const reopened = f.page(child, {path: 'items'});
  assert.equal(reopened.provenance.parent_evidence_id, child);
  assert.deepEqual(reopened.provenance.contexts, page.provenance.contexts);
});

test('model shaping preserves provenance before rows and declares oversized metadata omissions', t => {
  const f = fixture(t), payload = {source: 'A', observed_at: 42, units: {price: 'USD'}, rows: Array.from({length: 100}, (_, i) => ({time: i, price: i}))};
  const id = f.store.put({tool: 'fixture', payload}), page = f.page(id, {path: 'rows', limit: 100});
  const shaped = shapeForModel(page, {tool: 'zoom_evidence', evidenceId: 'ev_0000000000000000'});
  assert.deepEqual(shaped.provenance, page.provenance);
  assert.ok(Buffer.byteLength(JSON.stringify(shaped)) <= 6000);
  const wide = f.store.put({tool: 'fixture', payload: {units: Object.fromEntries(Array.from({length: 500}, (_, i) => ['f' + i, 'USD'])), rows: [1]}});
  const widePage = f.page(wide, {path: 'rows'});
  assert.equal(widePage.provenance.contexts[0].units.units.omitted, true);
  assert.equal(widePage.provenance.contexts[0].units.units.retrieval_path, 'units');
  assert.equal(f.page(wide, {path: 'units.f499'}).text, 'USD');
  const tiny = shapeForModel(page, {tool: 'zoom_evidence', evidenceId: id, budget: 512});
  assert.ok(Buffer.byteLength(JSON.stringify(tiny)) <= 512);
  assert.equal(tiny.provenance.metadata_omitted, true);
});

test('the model receives provenance on zoom pages without changing the selected rows', async t => {
  const f = fixture(t), payload = {source: 'Venue', observed_at: 42, unit: 'USD', rows: [{price: 12}, {price: 13}]};
  const id = f.store.put({tool: 'fixture', payload}); let step = 0, seen;
  await runAgentTurn({question: 'Read the retained price', toolMap: false, tools: f.store.tools(), evidenceStore: f.store,
    emit: () => {}, modelCall: async ({messages}) => {
      if (!step++) return {tool_calls: [{function: {name: 'zoom_evidence', arguments: {evidence_id: id, path: 'rows', offset: 1}}}]};
      seen = JSON.parse(messages.at(-1).content); return {content: 'Read.'};
    }});
  assert.equal(seen.provenance.parent_evidence_id, id);
  assert.equal(seen.provenance.contexts[0].timestamps.observed_at, 42);
  assert.equal(seen.provenance.contexts[0].units.unit, 'USD');
  assert.deepEqual(seen.items, [{price: 13}]);
});
