// Fixes from the 15-chat live test (2026-11-09), through public seams:
// - options payloads carry percent copies (an answer said "put IV is 0.4167 ... annualized decimals") and tell the
//   model their card is on screen (a payoff was drawn three times);
// - every labelled source tool is marked read-only, so run_code may call it (Coin Metrics was refused), and write
//   tools stay unmarked;
// - Hyperliquid candles return the period's high and low with dates (the asked-for high and low were held back);
// - a chain scan's first read gets its manifest floor, not 8 s (TSLA holders timed out twice).
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { thalexTools } from '../research/thalex-options.mjs';
import { researchTools } from '../research-mcp.mjs';
import { createHyperliquidCandles } from '../../research/sources/hyperliquid-candles/hyperliquid-candles.mjs';
import { createSourceCalls } from '../../research/latency/source-calls.mjs';
import { market, NOW } from './thalex-fixture.mjs';

test('options payloads carry percent copies and say their card is already shown', async () => {
  const t = Object.fromEntries(thalexTools(market(), { now: () => NOW }).map(x => [x.name, x.handler]));
  const skew = await t.vol_skew({}), t30 = skew.tenors.find(x => x.tenor_days === 30);
  assert.equal(t30.put_iv_pct, +(t30.put_iv * 100).toFixed(2));
  assert.ok(Math.abs(t30.risk_reversal_pts - t30.risk_reversal * 100) < 0.01, 'risk reversal in vol points');
  assert.match(skew.presentation_hints.already_displayed, /skew card/);
  const term = await t.vol_term_structure({});
  assert.equal(term.rows[0].atm_iv_pct, +(term.rows[0].atm_iv * 100).toFixed(2));
  const pay = await t.options_payoff({ legs: [{ type: 'call', strike: 100000 }] });
  assert.equal(pay.legs[0].iv_pct, +(pay.legs[0].iv * 100).toFixed(2));
  assert.match(pay.presentation_hints.already_displayed, /payoff card/);
});

test('labelled source tools are read-only for run_code; write tools are not marked', () => {
  const tools = Object.fromEntries(researchTools(new Proxy({}, { get: () => () => null })).map(t => [t.name, t]));
  for (const name of ['get_free_crypto_metrics', 'get_macro_board', 'search_polymarket', 'get_backpack_depth', 'options_payoff'])
    assert.equal(tools[name].annotations?.readOnlyHint, true, `${name} is a read`);
  assert.equal(tools.save_research_signal.annotations?.readOnlyHint, false, 'a write keeps its own mark');
  const writes = Object.values(tools).filter(t => t.annotations?.readOnlyHint === false || /^(save|create|start|stop|retire|update|remove|publish)_/.test(t.name));
  assert.ok(writes.length > 5 && writes.every(t => t.annotations?.readOnlyHint !== true), `no write tool is marked read-only: ${writes.filter(t => t.annotations?.readOnlyHint === true).map(t => t.name)}`);
});

test('candles carry the period high and low with their dates', async () => {
  const day = 86400, t0 = Date.UTC(2026, 10, 1) / 1000;
  const raw = [[t0, 100, 110, 95, 105], [t0 + day, 105, 120, 101, 118], [t0 + 2 * day, 118, 119, 90, 92]].map(([t, o, h, l, c]) => ({ t: t * 1000, T: (t + day) * 1000 - 1, o: String(o), h: String(h), l: String(l), c: String(c), v: '1', n: 1 }));
  const fetchImpl = async (url, init) => { const body = JSON.parse(init?.body || '{}'); return new Response(JSON.stringify(body.type === 'candleSnapshot' ? raw : body.type === 'meta' ? { universe: [{ name: 'BTC' }] } : []), { status: 200 }); };
  const r = await createHyperliquidCandles({ fetchImpl, now: () => (t0 + 3 * day) * 1000 })({ coin: 'BTC', interval: '1d', days: 3 });
  assert.deepEqual([r.period_high, r.period_high_at, r.period_low, r.period_low_at, r.first_open, r.last_close], [120, '2026-11-02', 90, '2026-11-03', 100, 92]);
  assert.equal(r.change_pct, -8);
});

test('a chain scan gets its manifest floor on the first read; other sources keep 8 s', t => {
  const home = mkdtempSync(join(tmpdir(), 'floors-')); t.after(() => rmSync(home, { recursive: true, force: true }));
  const calls = createSourceCalls({ home, tools: ['token_holders', 'get_funding'] }); t.after(() => calls.close());
  assert.equal(calls.deadline('token_holders'), 20000);
  assert.equal(calls.deadline('get_funding'), 8000);
});
