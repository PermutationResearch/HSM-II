// Output shaping as a design surface (2026-11-08): what the model reads of each tool result is bounded, carries an
// evidence handle, and can be zoomed back to the full data in this turn or a later one; run_code's inner calls are
// tapped (shown as they run, each kept by handle). The model never meets "narrow the request" or a silent cut.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { digest, zoom, shapeForModel, SHAPE_BUDGET } from '../core/output-shape.mjs';
import { createEvidenceStore } from '../core/evidence-store.mjs';
import { createCodeRunner, tapDigest } from '../core/code-runner.mjs';
import { runAgentTurn } from '../core/local-research-agent.mjs';

const temp = t => { const d = mkdtempSync(join(tmpdir(), 'shape-')); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };
const rows = n => Array.from({ length: n }, (_, i) => ({ time: 1794000000 + i * 3600, open: 100 + i, high: 101 + i, low: 99 + i, close: 100.5 + i, volume: 10 + i }));

test('digest keeps every scalar, counts lists with their ends, and stays bounded however large the input', () => {
  const d = digest({ kind: 'x', symbol: 'BTC', note: 'n'.repeat(5000), rows: rows(5000), nested: { a: { b: { c: { d: [1, 2, 3] } } } } });
  assert.equal(d.kind, 'x');
  assert.equal(d.rows.count, 5000);
  assert.equal(d.rows.last.close, 5099.5);
  assert.match(d.note, /… \(5000 chars\)$/);
  assert.ok(JSON.stringify(d).length < 2000);
});

test('zoom pages a list, names the fields when a path misses, and pages long text', () => {
  const v = { rows: rows(100), meta: { a: 1 } };
  const p1 = zoom(v, { path: 'rows', limit: 30 });
  assert.deepEqual([p1.count, p1.items.length, p1.next_offset], [100, 30, 30]);
  assert.equal(zoom(v, { path: 'rows', offset: 90, limit: 30 }).next_offset, null);
  assert.equal(zoom(v, { path: 'rows.-1.close' }).value, 199.5);
  assert.throws(() => zoom(v, { path: 'row' }), /no row \(fields: rows, meta\)/);
  assert.equal(zoom({ t: 'x'.repeat(30000) }, { path: 't' }).next_offset, 12000);
});

test('a very wide result falls back to its scalars and a list of what else it holds', () => {
  const wide = Object.fromEntries(Array.from({ length: 400 }, (_, i) => [`f${i}`, { a: i, b: [1, 2, 3, 4], c: 'x'.repeat(50) }]));
  const s = shapeForModel({ kind: 'wide', ...wide }, { tool: 't', evidenceId: 'ev_0000000000000000' });
  assert.ok(JSON.stringify(s).length < SHAPE_BUDGET + 1500 + 400 * 30, 'bounded');
  assert.equal(s.kind, 'wide');
  assert.ok(s.other_fields.includes('f0 (object)'));
});

// Large realistic payloads, one per bulky kind plus kinds with no envelope of their own.
const PAYLOADS = {
  get_series: { kind: 'price_series', series_id: 'crypto:coinbase:BTC-USD:1h', symbol: 'BTC-USD', interval: '1h', rows: rows(2000), summary: { points: 2000 }, note: 'n' },
  get_trades: { kind: 'perp_trades', venue: 'hyperliquid', symbol: 'BTC', trades: rows(200).map(r => ({ time: r.time, side: 'buy', price: r.close, size: 1, notional: r.close })), note: 'n' },
  chain_transfers: { kind: 'chain_transfers', symbol: 'NVDA', count: 1200, recent: rows(200).map(r => ({ block: r.time, tx: '0x' + 'a'.repeat(64), from: '0x' + '1'.repeat(40), to: '0x' + '2'.repeat(40), amount: r.close })), largest: [], note: 'n' },
  earnings_calendar: { kind: 'earnings_calendar', total: 987, reports: rows(200).map((r, i) => ({ date: '2026-11-09', symbol: `S${i}`, name: `Company ${i} Incorporated`, market_cap: r.close * 1e6 })), note: 'n' },
  source_health: { schema: 'something/v1', entries: rows(3000), stats: { mean: 1.5 }, note: 'An untyped bulky result.' },
};

test('every tool message the model reads is within budget, carries a handle, and zooms back to what was left out, in a later turn too', async t => {
  const home = temp(t), store = createEvidenceStore({ home });
  t.after(() => store.close());
  const tools = Object.entries(PAYLOADS).map(([name, payload]) => ({ name, description: 'Fixture.', inputSchema: { type: 'object', properties: {}, additionalProperties: true }, handler: () => payload }));
  let seen, step = 0;
  await runAgentTurn({ question: 'Show everything', toolMap: false, tools, evidenceStore: store, emit: () => {},
    modelCall: async ({ messages }) => { if (step++ === 0) return { content: '', tool_calls: Object.keys(PAYLOADS).slice(0, 4).map(name => ({ function: { name, arguments: {} } })) }; if (step === 2) return { content: '', tool_calls: [{ function: { name: 'source_health', arguments: {} } }] }; seen = messages; return { content: 'Shown.' }; } });
  const toolMessages = seen.filter(m => m.role === 'tool');
  assert.equal(toolMessages.length, 5);
  for (const m of toolMessages) {
    assert.ok(m.content.length <= SHAPE_BUDGET + 4000, `${m.tool_name}: ${m.content.length} chars reached the model`);
    assert.doesNotMatch(m.content, /narrow the request/);
    const body = JSON.parse(m.content);
    assert.match(body.evidence_id, /^ev_[0-9a-f]{16}$/, `${m.tool_name} has a handle`);
    const full = store.get(body.evidence_id);
    assert.deepEqual(full.payload, PAYLOADS[m.tool_name], `${m.tool_name}: the handle holds the whole result`);
  }
  const unknown = JSON.parse(toolMessages.find(m => m.tool_name === 'source_health').content);
  assert.equal(unknown.model_context_truncated, true);
  assert.equal(unknown.entries.count, 3000);
  // A later turn (or another conversation) zooms the same handle instead of re-running the tool.
  const zoomTool = store.tools()[0];
  const page = zoomTool.handler({ evidence_id: unknown.evidence_id, path: 'entries', offset: 2990, limit: 50 });
  assert.deepEqual([page.items.length, page.next_offset, page.items.at(-1).close], [10, null, 3099.5]);
});

test('identical results share a handle; different arguments do not', t => {
  const store = createEvidenceStore({ home: temp(t) });
  t.after(() => store.close());
  const a = store.put({ tool: 'x', args: { s: 1 }, payload: { v: 1 } });
  assert.equal(store.put({ tool: 'x', args: { s: 1 }, payload: { v: 1 } }), a);
  assert.notEqual(store.put({ tool: 'x', args: { s: 2 }, payload: { v: 1 } }), a);
  assert.throws(() => store.get('ev_nothing'), /ev_ followed by 16 hex/);
});

test('run_code is tapped: each inner call shows while it runs and is kept by handle with a one-line digest', async t => {
  const store = createEvidenceStore({ home: temp(t) });
  t.after(() => store.close());
  const taps = [];
  const runner = createCodeRunner({ evidence: store, readOnlyTools: () => ['get_series'], runTool: async (name, args) => ({ kind: 'price_series', symbol: args.asset, rows: rows(50), summary: { change_pct: 3.2 } }) });
  const r = await runner.runCode({ code: "const a = await tool('get_series', {asset:'BTC'}); const b = await tool('get_series', {asset:'ETH'}); return a.rows.length + b.rows.length;", onTap: e => taps.push(e) });
  assert.equal(r.result, 100);
  assert.deepEqual(taps.map(e => [e.label, e.status]), [['run_code → get_series', 'running'], ['run_code → get_series', 'done'], ['run_code → get_series', 'running'], ['run_code → get_series', 'done']]);
  assert.equal(new Set(taps.map(e => e.id)).size, 2, 'one progress row per inner call');
  for (const receipt of r.receipts) {
    assert.match(receipt.evidence_id, /^ev_/);
    assert.equal(store.get(receipt.evidence_id).args.asset, receipt.args.asset);
    assert.equal(receipt.digest, 'price_series · rows: 50');
  }
  assert.equal(tapDigest({ kind: 'k', n: 1.23456789, at_time: 5 }), 'k · n 1.23457');
});

test('flow_state: over budget the model still reads the metrics, the profile and which presets fire, and zooms the bars back', t => {
  const home = temp(t), store = createEvidenceStore({ home });
  t.after(() => store.close());
  const payload = { kind: 'flow_state', symbol: 'BTCUSDT', interval: '5m', source: 'binance_klines', engine: 'e'.repeat(64), observed_at: 1794158700,
    metrics: { time: 1794158400, close: 75747.3, delta: 213596.97, delta_z: 3.4, delta_share: 0.31, volume_z: 0.056, cvd_share_24: -0.18, price_change_24: -0.004 },
    triggers: ['delta_surge_buy', 'delta_surge_sell', 'volume_spike_buy', 'volume_spike_sell', 'cvd_divergence_bull', 'cvd_divergence_bear', 'value_area_break_up', 'value_area_break_down'].map((name, i) => ({ name, label: `${name} label`, fires: i === 0, crossing: i === 0, value: i, direction: i % 2 ? -1 : 1, key: `flow-v1:${name}:5m` })),
    profile: { step: 10, poc_price: 76035, value_area_low_price: 75900, value_area_high_price: 76090, buy_share: 0.45, exact: false }, footprint: { available: false, reason: 'no Pinechart core' },
    rows: rows(48).map(r => ({ time: r.time, close: r.close, delta: r.close * 3.3, cvd: r.close * 17.1, volume: r.close * 1000.7, trades: 2986 })), note: 'n'.repeat(400) };
  const id = store.put({ tool: 'flow_state', args: { symbol: 'BTC' }, payload });
  assert.ok(JSON.stringify(payload).length > SHAPE_BUDGET, 'a realistic flow_state is over budget');
  const text = JSON.stringify(shapeForModel(payload, { tool: 'flow_state', evidenceId: id }));
  assert.ok(text.length <= SHAPE_BUDGET + 4000, `${text.length} chars`);
  const seen = JSON.parse(text);
  assert.equal(seen.evidence_id, id);
  assert.match(text, /"delta_z":3\.4/, 'the metrics survive');
  assert.match(text, /"value_area_high_price":76090/, 'the value area survives');
  assert.match(text, /delta_surge_buy/, 'the presets are named');
  const page = store.tools()[0].handler({ evidence_id: id, path: 'rows', offset: 40, limit: 20 });
  assert.equal(page.items.length, 8);
});

test('a program that returns nothing is told so, instead of leaving only its run counters to cite', async t => {
  // The 2026-11-21 benchmark: a backtest program computed returns but returned nothing; the answer then cited
  // budget.max_calls and budget.calls_used as "the strategy returned 1 versus 1".
  const store = createEvidenceStore({ home: temp(t) });
  t.after(() => store.close());
  const runner = createCodeRunner({ evidence: store, readOnlyTools: () => ['get_series'], runTool: async () => ({ kind: 'price_series', rows: rows(5) }) });
  const silent = await runner.runCode({ code: "const a = await tool('get_series', {asset:'BTC'}); const total = a.rows.length;" });
  assert.equal(silent.result, null);
  assert.match(silent.note, /returned no value, so nothing it computed can be cited/);
  const answered = await runner.runCode({ code: "return 7;" });
  assert.doesNotMatch(answered.note, /returned no value/, 'a program that returns keeps the usual note');
});
