// The whole question through its public seams: batch, save, cards, reopen.
// Providers are faked at fetch. The store is real SQLite in a temp directory.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createVenueCompare, modelEnvelope, runBoundedBatch, runEvents } from '../core/venue-compare.mjs';
import { openRunStore } from '../core/research-run-store.mjs';
import { createSnapshot } from '../core/evidence-snapshot.mjs';

const QUESTION = 'How does BTC compare between Backpack and Hyperliquid, and what is Polymarket showing?';
const json = (value, status = 200) => new Response(JSON.stringify(value), { status, headers: { 'content-type': 'application/json' } });

const backpackBody = {
  asks: [['75699.3', '0.0099'], ['75699.2', '0.5']],
  bids: [['75698.5', '0.33009'], ['75698.6', '0.60327']],
  lastUpdateId: '7613364991',
  timestamp: 1794079646720838,
};
const hyperliquidBody = [
  { universe: [{ name: 'ETH' }, { name: 'BTC' }] },
  [{ midPx: '1.0', markPx: '1.0', prevDayPx: '1.0', funding: '0' }, { midPx: '75773.5', markPx: '75773.0', oraclePx: '75790.3', prevDayPx: '75699.0', funding: '0.0000125' }],
];
const polymarketBody = {
  events: [{
    title: 'Bitcoin above 80k',
    slug: 'btc-80k',
    markets: [
      { question: 'Will BTC close above 80k?', closed: false, outcomes: '["Yes","No"]', outcomePrices: '["0.455","0.545"]', clobTokenIds: '["11","22"]', description: 'R'.repeat(5000), endDate: '2026-12-31', bestBid: 0.45, bestAsk: 0.46, liquidityNum: 1000 },
      { question: 'Closed market', closed: true, outcomes: '["Yes","No"]', outcomePrices: '["1","0"]', clobTokenIds: '["33","44"]' },
    ],
  }],
};

function providers(overrides = {}) {
  const calls = [];
  const fetchImpl = async (url, options = {}) => {
    const text = String(url);
    calls.push(text);
    if (text.includes('backpack')) return overrides.backpack ? overrides.backpack() : json(backpackBody);
    if (text.includes('hyperliquid')) {
      if (JSON.parse(options.body).dex === 'xyz') return json([{ universe: [] }, []]);
      return overrides.hyperliquid ? overrides.hyperliquid() : json(hyperliquidBody);
    }
    if (text.includes('polymarket')) return overrides.polymarket ? overrides.polymarket(text) : json(polymarketBody);
    throw new Error(`Unexpected request: ${text}`);
  };
  return { fetchImpl, calls };
}

function withHome(t) {
  const home = mkdtempSync(join(tmpdir(), 'research-slice-'));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  return home;
}

const clock = () => { let time = 1794079646000; return () => (time += 10); };

async function askOnce(t, overrides) {
  const home = withHome(t);
  const { fetchImpl, calls } = providers(overrides);
  const venues = createVenueCompare({ home, fetchImpl, now: clock() });
  t.after(() => venues.close());
  const payload = await venues.tool({ threadId: 'thread-1', question: QUESTION }).handler({});
  return { home, venues, payload, calls };
}

test('one question produces exact figures, citations and a commit receipt', async t => {
  const { payload } = await askOnce(t);
  assert.equal(payload.kind, 'research_run');
  assert.equal(payload.committed, true);
  assert.match(payload.receipt_id, /^[0-9a-f]{64}$/);
  assert.equal(payload.figures_decimal.backpack_best_bid, '75698.6');
  assert.equal(payload.figures_decimal.backpack_mid, '75698.90000000');
  assert.equal(payload.figures_decimal.difference_bps, '-9.8451');
  assert.equal(payload.figures.difference_bps, -9.8451);
  assert.equal(payload.comparable, true);
  assert.deepEqual(payload.citations.map(c => c.role).sort(), ['backpack', 'hyperliquid', 'polymarket']);
  for (const citation of payload.citations) {
    assert.match(citation.snapshot_id, /^[0-9a-f]{64}$/, citation.role);
    assert.match(citation.source_url, /^https:\/\//, citation.role);
    assert.ok(citation.observed_at_ms > 0, citation.role);
    assert.ok(Object.keys(citation.units).length, citation.role);
    assert.equal(citation.truncated, true, `${citation.role} keeps only part of the response, and says so`);
  }
  assert.deepEqual(payload.polymarket[0].outcomes.map(o => o.price_decimal), ['0.455', '0.545']);
  assert.equal(payload.polymarket.length, 1, 'the closed market is not reported as open');
});

test('events use the existing card types with their existing shapes', async t => {
  const { payload } = await askOnce(t);
  const events = runEvents(payload);
  assert.deepEqual([...new Set(events.map(e => e.type))], ['book', 'macro', 'market', 'ui_spec', 'run_receipt']);
  const of = type => events.find(e => e.type === type).data;
  assert.equal(of('book').kind, 'backpack_book');
  assert.equal(of('book').symbol, 'BTC_USDC_PERP');
  assert.equal(of('book').best_bid, 75698.6, 'the card and the calculation show the same best bid');
  assert.equal(of('macro').quotes.find(q => q.symbol === 'BTC').price, 75773.5);
  assert.equal(of('market').kind, 'polymarket');
  assert.ok(of('market').events[0].markets[0].resolution_rules.length <= 600, 'stored card text stays bounded');
  const final = events.filter(e => e.type === 'ui_spec').at(-1);
  assert.equal(final.partial, false);
  assert.equal(final.spec.elements.root.type, 'VisualCard');
  assert.equal(final.spec.elements.root.props.kind, 'data_grid');
  assert.equal(final.spec.elements.root.props.compact, true, 'the venue table reaches the client without filter, sort or paging controls');
  const difference = final.spec.elements.root.props.grid.records.find(r => r.measure === 'Difference');
  assert.equal(difference.value, '-9.8451 bps', 'the table shows the exact decimal with its unit (render v4)');
  assert.equal(events.at(-1).data.committed, true);
});

test('the model envelope is small and holds figures, not cards', async t => {
  const { payload } = await askOnce(t);
  const envelope = modelEnvelope(payload);
  assert.equal('render' in envelope, false);
  assert.equal(envelope.evidence_handle, `runs/${payload.run_id}`);
  assert.equal(envelope.figures_decimal.difference_bps, '-9.8451');
  assert.ok(JSON.stringify(envelope).length < JSON.stringify(payload).length / 2, 'cards are the bulk of the payload');
  assert.ok(JSON.stringify(envelope).length < 6000, `envelope is ${JSON.stringify(envelope).length} characters`);
});

test('reopen from a fresh store recomputes the same values without any browser state', async t => {
  const { home, venues, payload } = await askOnce(t);
  venues.close();
  const again = createVenueCompare({ home, fetchImpl: () => { throw new Error('reopen must not fetch'); } });
  t.after(() => again.close());
  const reopened = again.reopen(payload.run_id);
  assert.equal(reopened.reproduced, true, reopened.mismatches.join());
  assert.deepEqual(reopened.mismatches, []);
  assert.equal(reopened.run.question, QUESTION);
  assert.equal(reopened.run.thread_id, 'thread-1');
  assert.equal(reopened.receipt.id, payload.receipt_id);
  assert.equal(reopened.calculation.basis.bps_of_hyperliquid, '-9.8451');
  const original = runEvents(payload, null, QUESTION);
  const restored = reopened.events.filter(e => e.type !== 'run_receipt');
  assert.deepEqual(restored, original.filter(e => e.type !== 'run_receipt'), 'cards redraw identically');
  const receipt = reopened.events.at(-1).data;
  assert.equal(receipt.committed, true);
  assert.equal(receipt.reproduced, true);
});

test('changed evidence is reported on reopen, not redrawn as good', async t => {
  const { home, venues, payload } = await askOnce(t);
  venues.close();
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'));
  const { snapshot_id: id } = db.prepare("SELECT snapshot_id FROM run_snapshots WHERE run_id=? AND role='hyperliquid'").get(payload.run_id);
  const { body } = db.prepare('SELECT body FROM evidence_snapshots WHERE id=?').get(id);
  assert.ok(body.includes('"midPx":"75773.5"'));
  db.exec('DROP TRIGGER evidence_no_update');
  db.prepare('UPDATE evidence_snapshots SET body=? WHERE id=?').run(body.replace('"midPx":"75773.5"', '"midPx":"70000.0"'), id);
  db.close();
  const again = createVenueCompare({ home, fetchImpl: fetch });
  t.after(() => again.close());
  const reopened = again.reopen(payload.run_id);
  assert.equal(reopened.reproduced, false);
  assert.ok(reopened.mismatches.includes('snapshot:hyperliquid'), reopened.mismatches.join());
  assert.ok(reopened.mismatches.includes('calculation:output'), reopened.mismatches.join());
  assert.deepEqual(reopened.events.map(e => e.type), ['run_receipt'], 'no card is drawn from altered evidence');
  assert.equal(reopened.events[0].data.reproduced, false);
});

test('a changed receipt is reported on reopen', async t => {
  const { home, venues, payload } = await askOnce(t);
  venues.close();
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'));
  const { body } = db.prepare('SELECT body FROM run_receipts WHERE run_id=?').get(payload.run_id);
  db.exec('DROP TRIGGER receipts_no_update');
  db.prepare('UPDATE run_receipts SET body=? WHERE run_id=?').run(body.replace('"store":"local-sqlite"', '"store":"changed"'), payload.run_id);
  db.close();
  const again = createVenueCompare({ home, fetchImpl: fetch });
  t.after(() => again.close());
  const reopened = again.reopen(payload.run_id);
  assert.equal(reopened.reproduced, false);
  assert.deepEqual(reopened.mismatches, ['receipt:id']);
});

test('saved records cannot be changed or removed', async t => {
  const { home, venues, payload } = await askOnce(t);
  venues.close();
  const db = new DatabaseSync(join(home, 'research-runs.sqlite'));
  t.after(() => db.close());
  const attempts = [
    ["UPDATE evidence_snapshots SET body='{}'", /immutable/],
    ['DELETE FROM evidence_snapshots', /immutable/],
    ["UPDATE run_snapshots SET role='x'", /immutable/],
    ['DELETE FROM run_snapshots', /immutable/],
    ["UPDATE run_calculations SET output='{}'", /immutable/],
    ['DELETE FROM run_calculations', /immutable/],
    ["UPDATE run_receipts SET body='{}'", /immutable/],
    ['DELETE FROM run_receipts', /immutable/],
    ["UPDATE research_runs SET question='changed'", /settled/],
    ['DELETE FROM research_runs', /retained/],
  ];
  for (const [statement, expected] of attempts) assert.throws(() => db.exec(statement), expected, statement);
  assert.equal(db.prepare('SELECT question FROM research_runs WHERE id=?').get(payload.run_id).question, QUESTION);
});

test('a provider failure keeps the other evidence and is saved with its error', async t => {
  const { home, payload } = await askOnce(t, { hyperliquid: () => json({}, 500) });
  assert.equal(payload.committed, true);
  assert.equal(payload.comparable, false);
  assert.equal(payload.figures_decimal.backpack_mid, '75698.90000000');
  assert.equal(payload.figures_decimal.hyperliquid_mid, null);
  assert.equal('hyperliquid_mid' in payload.figures, false);
  const failed = payload.citations.find(c => c.role === 'hyperliquid');
  assert.match(failed.errors.join(), /unavailable/);
  assert.match(payload.reasons.join(), /Hyperliquid/);
  const events = runEvents(payload);
  assert.ok(events.some(e => e.type === 'book'), 'the Backpack card still draws');
  assert.equal(events.some(e => e.type === 'macro'), false, 'no macro card without evidence');
  const again = createVenueCompare({ home, fetchImpl: fetch });
  t.after(() => again.close());
  assert.equal(again.reopen(payload.run_id).reproduced, true, 'a partial answer reproduces as partial');
});

test('every source failing still leaves a saved record of what failed', async t => {
  const down = () => json({}, 503);
  const { payload } = await askOnce(t, { backpack: down, hyperliquid: down, polymarket: down });
  assert.equal(payload.committed, true);
  assert.equal(payload.comparable, false);
  assert.equal(payload.citations.every(c => c.errors.length > 0), true);
  assert.deepEqual(runEvents(payload).filter(e => ['book', 'macro', 'market'].includes(e.type)), []);
});

test('an undeclared concurrency policy is refused before any request starts', async () => {
  let started = 0;
  const run = async () => { started += 1; };
  await assert.rejects(runBoundedBatch([{ role: 'a', concurrency: 'parallel-read', run }, { role: 'b', run }]), /no declared parallel-read policy/);
  assert.equal(started, 0);
});

test('the batch is bounded in size and in time', async () => {
  const run = async () => 'value';
  const sources = Array.from({ length: 4 }, (_, i) => ({ role: `s${i}`, concurrency: 'parallel-read', run }));
  await assert.rejects(runBoundedBatch(sources), /exceeds the limit/);
  const hung = { role: 'hung', concurrency: 'parallel-read', run: () => new Promise(() => {}) };
  const quick = { role: 'quick', concurrency: 'parallel-read', run };
  const results = await runBoundedBatch([hung, quick], { timeoutMs: 20 });
  assert.match(results[0].error, /timed out/);
  assert.equal(results[1].value, 'value');
});

test('independent sources run at the same time', async () => {
  let running = 0, peak = 0;
  const run = async () => { running += 1; peak = Math.max(peak, running); await new Promise(resolve => setTimeout(resolve, 10)); running -= 1; };
  await runBoundedBatch(['a', 'b', 'c'].map(role => ({ role, concurrency: 'parallel-read', run })));
  assert.equal(peak, 3);
});

test('an unsaved run is never labelled saved', t => {
  const home = withHome(t);
  const venues = createVenueCompare({ home, fetchImpl: fetch });
  t.after(() => venues.close());
  const store = openRunStore({ home });
  t.after(() => store.close());
  const id = store.createRun({ question: QUESTION, tool: 'compare_venue_prices', args: {}, limits: {} });
  store.addSnapshot(id, 'backpack', createSnapshot({ source_id: 's', source_url: 'https://example.test', observed_at_ms: 1, units: { price: 'USD' }, fields: { a: '1' }, coverage: { n: 1 } }));
  const open = venues.reopen(id);
  assert.equal(open.reproduced, false);
  assert.equal(open.receipt, null);
  assert.equal(open.events.at(-1).data.committed, false);
  assert.equal(open.events.at(-1).data.status, 'open');
  store.fail(id, 'stopped by the user');
  const failed = venues.reopen(id);
  assert.equal(failed.events.at(-1).data.status, 'failed');
  assert.deepEqual(failed.events.at(-1).data.reasons, ['stopped by the user']);
});

test('malformed and unknown run ids are refused', t => {
  const venues = createVenueCompare({ home: withHome(t), fetchImpl: fetch });
  t.after(() => venues.close());
  assert.throws(() => venues.reopen('../../etc/passwd'), /Invalid research run id/);
  assert.throws(() => venues.reopen('00000000-0000-4000-8000-000000000000'), /Unknown research run/);
});

test('the tool makes only public reads to the three declared hosts', async t => {
  const { calls } = await askOnce(t);
  const hosts = new Set(calls.map(url => new URL(url).host));
  assert.deepEqual([...hosts].sort(), ['api.backpack.exchange', 'api.hyperliquid.xyz', 'gamma-api.polymarket.com']);
});


test('venue comparison displays only requested context without losing the receipt', async t => {
  const { payload } = await askOnce(t);
  const types = question => runEvents(payload, null, question).map(event => event.type);
  const exchange = types('Compare BTC funding and prices on Backpack and Hyperliquid');
  assert.ok(exchange.includes('book') && exchange.includes('ui_spec') && exchange.includes('run_receipt'));
  assert.ok(!exchange.includes('macro') && !exchange.includes('market'));
  assert.ok(types('Compare BTC venues and the macro board').includes('macro'));
  assert.ok(types('Compare BTC venues and Polymarket odds').includes('market'));
});


test('oversized Polymarket venue comparison retains every bounded response and reopens offline', async t => {
  const optimized={events:[{title:'Sports',slug:'sports',closed:false,markets:[{slug:'game-1',question:'Outcome?',closed:false,outcomes:['Yes','No'],outcomePrices:['0.4550','0.5450']}]}]};
  const detail={slug:'game-1',question:'Outcome?',closed:false,outcomes:'["Yes","No"]',outcomePrices:'["0.4550","0.5450"]',clobTokenIds:'["11","22"]',description:'Resolution rules'};
  const {home,venues,payload}=await askOnce(t,{polymarket:url=>{const u=new URL(url);if(u.pathname==='/markets')return json([detail]);if(u.searchParams.get('optimized'))return json(optimized);return json({padding:'x'.repeat(2_000_100)})}});
  assert.equal(payload.committed,true);assert.equal(payload.polymarket[0].outcomes[0].price_decimal,'0.4550');
  const store=openRunStore({home});const saved=store.readRun(payload.run_id);store.close();
  assert.equal(saved.snapshots.polymarket.coverage.response_count,2);assert.equal(saved.snapshots.polymarket.fields.provider_responses.length,2);
  venues.close();const reopened=createVenueCompare({home,fetchImpl:()=>{throw Error('replay must not fetch')}});t.after(()=>reopened.close());
  const again=reopened.reopen(payload.run_id);assert.equal(again.reproduced,true,again.mismatches.join());assert.equal(again.calculation.polymarket.markets[0].outcomes[0].price,'0.4550');
});

test('a malformed optional Polymarket detail does not prevent a bounded search snapshot from reopening', async t => {
  const optimized = { events: [{ closed: false, markets: [{ slug: 'game-1', question: 'Outcome?', closed: false, outcomes: ['Yes', 'No'], outcomePrices: ['0.4', '0.6'] }] }] };
  const { venues, payload } = await askOnce(t, { polymarket: url => {
    const parsed = new URL(url);
    if (parsed.pathname === '/markets') return new Response('not json');
    if (parsed.searchParams.get('optimized')) return json(optimized);
    return json({ padding: 'x'.repeat(2_000_100) });
  } });
  assert.equal(payload.polymarket[0].outcomes[0].price_decimal, '0.4');
  assert.equal(venues.reopen(payload.run_id).reproduced, true);
});
