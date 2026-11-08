import assert from 'node:assert/strict';
import { openHarnessStore } from '../harness-store.mjs';
import { sundayReopen, afterHoursDropExit, momentumRebalance, entryGates } from '../harness-signals.mjs';
import { DEFAULT_HARNESS_CONFIG as config } from '../harness-config.mjs';
import { ny, poolObs, quoteObs, futuresObs } from './harness-fixtures.mjs';

const pools = [{ symbol: 'NVDA' }];
const none = new Map();

// --- Sunday reopen: futures move since Friday 17:00 minus the DEX move since Friday 20:00 ---
function weekendStore({ sundayBarFetchedAt = ny('2026-09-20T18:15'), fridayPool = true } = {}) {
  const s = openHarnessStore(':memory:');
  s.record([futuresObs({ close: 100, at: ny('2026-09-18T17:00') }),
    futuresObs({ close: 101, at: ny('2026-09-20T18:15'), fetchedAt: sundayBarFetchedAt }),
    poolObs({ mid: 200.4, at: ny('2026-09-20T18:30') })]);
  if (fridayPool) s.record([poolObs({ mid: 200, at: ny('2026-09-18T19:59') })]);
  return s;
}
{
  const store = weekendStore(), at = ny('2026-09-20T18:30');
  const { proposals, notes } = sundayReopen({ store, at, config, positions: none, pools });
  assert.equal(proposals.length, 1, JSON.stringify(notes));
  const [p] = proposals;
  assert.equal(p.side, 'buy'); assert.equal(p.target_pct, 5); assert.equal(p.weekend, true); assert.equal(p.inputs.length, 4);
  assert.ok(Math.abs(p.detail.expected_jump_pct - 0.8) < 1e-9, 'expected = +1.0% futures - 0.2% DEX weekend move');
}
{
  // Look-ahead guard: the Sunday bar observed at 18:15 but fetched at 18:40 is unknown at 18:30.
  const store = weekendStore({ sundayBarFetchedAt: ny('2026-09-20T18:40') });
  const { proposals, notes } = sundayReopen({ store, at: ny('2026-09-20T18:30'), config, positions: none, pools });
  assert.equal(proposals.length, 0, 'a price fetched after the decision time cannot trigger a trade');
  assert.ok(notes[0].reasons.some(r => /no Sunday bar yet|not fresh/.test(r)), JSON.stringify(notes));
}
{
  const store = weekendStore({ fridayPool: false });
  const { proposals, notes } = sundayReopen({ store, at: ny('2026-09-20T18:30'), config, positions: none, pools });
  assert.equal(proposals.length, 0);
  assert.equal(notes[0].status, 'unavailable');
  assert.ok(notes[0].reasons.some(r => /Friday 19:00-20:00 pool price not in store/.test(r)), 'missing Friday price is reported, not assumed');
}
{
  // Small expected move: no trade, with the numbers recorded.
  const store = openHarnessStore(':memory:');
  store.record([futuresObs({ close: 100, at: ny('2026-09-18T17:00') }), futuresObs({ close: 100.1, at: ny('2026-09-20T18:15') }),
    poolObs({ mid: 200, at: ny('2026-09-18T19:59') }), poolObs({ mid: 200, at: ny('2026-09-20T18:30') })]);
  const { proposals, notes } = sundayReopen({ store, at: ny('2026-09-20T18:30'), config, positions: none, pools });
  assert.equal(proposals.length, 0); assert.equal(notes[0].status, 'no_trade');
  // A held position with a negative expected jump is exited.
  store.record([futuresObs({ close: 99, at: ny('2026-09-20T18:45') }), poolObs({ mid: 200, at: ny('2026-09-20T18:46') })]);
  const held = new Map([['NVDA', { signal: 'momentum_6_1', opened_at: ny('2026-09-15T16:15') }]]);
  const out = sundayReopen({ store, at: ny('2026-09-20T18:46'), config, positions: held, pools });
  assert.equal(out.proposals[0].side, 'sell'); assert.match(out.proposals[0].reason, /-1\.00%/);
}
{
  // Holding window: a reopen position is kept before 20:45 and exited after.
  const pos = new Map([['NVDA', { signal: 'sunday_reopen_futures', opened_at: ny('2026-09-20T18:30') }]]);
  const store = openHarnessStore(':memory:');
  assert.equal(sundayReopen({ store, at: ny('2026-09-20T19:30'), config, positions: pos, pools }).proposals.filter(p => p.side === 'sell').length, 0);
  const exit = sundayReopen({ store, at: ny('2026-09-20T20:50'), config, positions: pos, pools }).proposals;
  assert.equal(exit.length, 1); assert.equal(exit[0].side, 'sell'); assert.match(exit[0].reason, /holding window/);
  assert.equal(sundayReopen({ store, at: ny('2026-09-19T18:30'), config, positions: none, pools }).notes.length, 0, 'Saturday: rule is idle');
}

// --- After-hours drop exit: drop >= 3% vs the 16:00 quote, confirmed 30+ minutes apart ---
const heldNvda = new Map([['NVDA', { signal: 'momentum_6_1', opened_at: ny('2026-09-01T16:15') }]]);
{
  const store = openHarnessStore(':memory:');
  store.record([quoteObs({ mid: 100, at: ny('2026-09-22T15:59') }), quoteObs({ mid: 96.5, at: ny('2026-09-22T17:00') }), quoteObs({ mid: 96, at: ny('2026-09-22T17:40') })]);
  const { proposals } = afterHoursDropExit({ store, at: ny('2026-09-22T17:40'), config, positions: heldNvda });
  assert.equal(proposals.length, 1); assert.equal(proposals[0].side, 'sell'); assert.equal(proposals[0].inputs.length, 3);
  assert.ok(Math.abs(proposals[0].detail.drop_now_pct + 4) < 1e-9);
}
{
  // Unconfirmed: the only after-hours quote is 10 minutes old.
  const store = openHarnessStore(':memory:');
  store.record([quoteObs({ mid: 100, at: ny('2026-09-22T15:59') }), quoteObs({ mid: 96, at: ny('2026-09-22T17:30') }), quoteObs({ mid: 96, at: ny('2026-09-22T17:40') })]);
  const { proposals, notes } = afterHoursDropExit({ store, at: ny('2026-09-22T17:40'), config, positions: heldNvda });
  assert.equal(proposals.length, 0, 'a single dip without the 30-minute confirmation does not exit');
  assert.match(notes[0].reasons.join(), /at least 30 min old/);
}
{
  const store = openHarnessStore(':memory:');
  store.record([quoteObs({ mid: 100, at: ny('2026-09-22T15:59') }), quoteObs({ mid: 98, at: ny('2026-09-22T17:00') }), quoteObs({ mid: 98, at: ny('2026-09-22T17:40') })]);
  const r = afterHoursDropExit({ store, at: ny('2026-09-22T17:40'), config, positions: heldNvda });
  assert.equal(r.proposals.length + r.notes.length, 0, 'a -2% move is below the rule');
  const noClose = openHarnessStore(':memory:');
  noClose.record([quoteObs({ mid: 96, at: ny('2026-09-22T17:00') }), quoteObs({ mid: 96, at: ny('2026-09-22T17:40') })]);
  assert.match(afterHoursDropExit({ store: noClose, at: ny('2026-09-22T17:40'), config, positions: heldNvda }).notes[0].reasons.join(), /15:55-16:00/);
}

// --- Momentum: rank the whole universe, trade only names with pools, exit below the top 40% ---
{
  const store = openHarnessStore(':memory:'), at = ny('2026-09-22T16:15');
  store.record(Array.from({ length: 25 }, (_, i) => ({ source: 't', kind: 'momentum', key: `S${i}`, observed_at: at - 3600, fetched_at: at - 3000,
    max_age_s: 4 * 86_400, value: { m6_1_pct: 100 - i, m12_1_pct: 50, above_ma200: i !== 2, vol_pct: 50, last_close: 10 } })));
  const positions = new Map([['S20', { signal: 'momentum_6_1', opened_at: at - 30 * 86_400 }], ['S1', { signal: 'momentum_6_1', opened_at: at - 30 * 86_400 }]]);
  const r = momentumRebalance({ store, at, config, positions, pools: [{ symbol: 'S1' }, { symbol: 'S3' }, { symbol: 'S20' }], lastRebalanceMonth: '2026-08' });
  assert.equal(r.rebalanced, true);
  assert.deepEqual(r.proposals.filter(p => p.side === 'sell').map(p => p.symbol), ['S20'], 'rank 21/25 is below the top 40%');
  assert.deepEqual(r.proposals.filter(p => p.side === 'buy').map(p => p.symbol), ['S3'], 'S1 already held; S0/S4 lack pools; S2 below its 200-day average');
  assert.equal(r.slots, 2, 'top_n 3 minus the kept momentum position (S1); S20 is being sold');
  assert.ok(Math.abs(r.proposals.find(p => p.symbol === 'S3').target_pct - 25 / 50 * 100 / 3) < 1e-9, 'vol-scaled weight');
  assert.match(r.notes[0].reasons[0], /S0 S2 S4/);
  assert.equal(momentumRebalance({ store, at, config, positions, pools: [], lastRebalanceMonth: '2026-09' }).rebalanced, false, 'once per month');
  assert.equal(momentumRebalance({ store, at: ny('2026-09-22T15:00'), config, positions, pools: [], lastRebalanceMonth: '2026-08' }).rebalanced, false, 'only after the close');
  const thin = openHarnessStore(':memory:');
  assert.equal(momentumRebalance({ store: thin, at, config, positions: none, pools: [], lastRebalanceMonth: null }).notes[0].status, 'unavailable');
}

// --- Entry gates ---
{
  const at = ny('2026-09-22T11:00');
  const base = () => { const s = openHarnessStore(':memory:'); s.record([poolObs({ mid: 200.2, at }), quoteObs({ mid: 200, at })]); return s; };
  let g = entryGates({ store: base(), at, config, symbol: 'NVDA' });
  assert.deepEqual(g.vetoes, []); assert.deepEqual(g.notes, ['Thelma: not covered']);

  let s = base();
  s.record([{ source: 't', kind: 'thelma', key: 'NVDA', observed_at: at - 6 * 86_400, fetched_at: at - 60, max_age_s: 36 * 3600, value: { verdict: 'avoid', constraints: [] } }]);
  g = entryGates({ store: s, at, config, symbol: 'NVDA' });
  assert.deepEqual(g.vetoes, [], 'a 6-day-old Thelma verdict is not applied');
  assert.match(g.notes[0], /not applied, snapshot 144 h old/);

  s = base();
  s.record([{ source: 't', kind: 'thelma', key: 'NVDA', observed_at: at - 3600, fetched_at: at - 60, max_age_s: 36 * 3600, value: { verdict: 'study', constraints: ['company_deterioration'] } }]);
  assert.deepEqual(entryGates({ store: s, at, config, symbol: 'NVDA' }).vetoes, ['Thelma constraint company_deterioration']);

  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 204, at, oraclePaused: true }), quoteObs({ mid: 200, at, pending: '1.05' })]);
  g = entryGates({ store: s, at, config, symbol: 'NVDA' });
  assert.equal(g.vetoes.length, 3, JSON.stringify(g.vetoes));
  assert.ok(g.vetoes.some(v => /pending corporate action/.test(v)) && g.vetoes.some(v => /oraclePaused/.test(v)) && g.vetoes.some(v => /200 bps from Robinhood quote/.test(v)));

  // Weekend: Friday's quote is expected to be old; only halts and corporate actions still apply.
  const sun = ny('2026-09-20T18:30');
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 205, at: sun }), quoteObs({ mid: 200, at: ny('2026-09-18T19:59') })]);
  assert.deepEqual(entryGates({ store: s, at: sun, config, symbol: 'NVDA', weekend: true }).vetoes, []);
  assert.equal(entryGates({ store: s, at: sun, config, symbol: 'NVDA' }).vetoes.length, 1, 'outside the weekend rule the old quote vetoes');

  // A quote too wide to be a reference. Observed 2026-11-07: from Friday 20:00 Robinhood's NVDA
  // quote froze at bid 188.85 / ask 193.38 (237 bps) while the pool kept trading near 186.86-188.3;
  // the gate compared the pool with that lopsided mid and reported "pool -223 bps from Robinhood quote".
  const wideQuote = ({ bid, ask, at: when }) => { const q = quoteObs({ mid: (bid + ask) / 2, at: when }); q.value.bid = bid; q.value.ask = ask; return q; };
  const sat = ny('2026-09-19T21:10'); // a Saturday, without the weekend rule (as research sampling runs)
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 186.86, at: sat }), wideQuote({ bid: 188.8463, ask: 193.3798, at: sat })]);
  g = entryGates({ store: s, at: sat, config, symbol: 'NVDA' });
  assert.deepEqual(g.vetoes, ['Robinhood quote too wide to compare: spread 237 bps (limit 100)'], 'not a divergence the pool caused');
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 190.1, at: sat }), wideQuote({ bid: 188.8463, ask: 193.3798, at: sat })]);
  assert.deepEqual(entryGates({ store: s, at: sat, config, symbol: 'NVDA' }).vetoes, ['Robinhood quote too wide to compare: spread 237 bps (limit 100)'], 'a pool near that mid is not a pass either');
  // The widest regular-session quote seen since 2026-09-23 was 65.6 bps; it is still a reference.
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 200.2, at }), wideQuote({ bid: 199.35, ask: 200.65, at })]);
  assert.deepEqual(entryGates({ store: s, at, config, symbol: 'NVDA' }).vetoes, []);
  // A tight quote with a real divergence still vetoes on the gap.
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 204, at }), quoteObs({ mid: 200, at })]);
  assert.deepEqual(entryGates({ store: s, at, config, symbol: 'NVDA' }).vetoes, ['pool 200 bps from Robinhood quote (limit 150)']);
  // The weekend rule still skips the quote entirely.
  s = openHarnessStore(':memory:');
  s.record([poolObs({ mid: 186.86, at: sat }), wideQuote({ bid: 188.8463, ask: 193.3798, at: sat })]);
  assert.deepEqual(entryGates({ store: s, at: sat, config, symbol: 'NVDA', weekend: true }).vetoes, []);
}
console.log('harness-signals ok');
