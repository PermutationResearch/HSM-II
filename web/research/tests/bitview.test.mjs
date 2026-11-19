// Bitview recipes (2026-11-09): Alpha Lab's on-chain metrics rebuilt from Bitview series. Cohort measures sum the
// Bitview bands an Alpha Lab band spans, ratios divide sums, SOPR is value spent over its cost basis, HODL waves are
// shares of supply, rolling metrics use only each day's past, the day still running is dropped, and metrics out of
// reach name their reason instead of being approximated.
import test from 'node:test';
import assert from 'node:assert/strict';
import { createBitview, alphalabRecipe } from '../sources/bitview/bitview.mjs';

const NOW = Date.parse('2026-11-09T12:00:00Z'), DATES = ['2026-11-06', '2026-11-07', '2026-11-08', '2026-11-09'];
function fake(values) {
  const asked = [];
  const fetchImpl = async url => {
    const u = new URL(url), names = u.searchParams.get('series').split(','), start = Number(u.searchParams.get('start'));
    asked.push(names);
    return new Response(JSON.stringify(names.map(n => ({ index: 'day1', data: (n === 'date' ? DATES : values[n] || DATES.map(() => null)).slice(start) }))), { status: 200 });
  };
  return { asked, bitview: createBitview({ fetchImpl, now: () => NOW }) };
}

test('an Alpha Lab age band sums the Bitview bands it spans; ratios divide the sums', async () => {
  const { bitview } = fake({ 'age_1y_to_18m_supply': [1, 1, 2, 9], 'age_18m_to_2y_supply': [3, 3, 4, 9], 'age_1y_to_18m_realized_cap': [10, 10, 30, 9], 'age_18m_to_2y_realized_cap': [20, 20, 30, 9] });
  const supply = await bitview.metric({ id: 'brk_supply_age_1y_2y', days: 3 });
  assert.deepEqual(supply.rows, [{ date: '2026-11-06', value: 4 }, { date: '2026-11-07', value: 4 }, { date: '2026-11-08', value: 6 }], 'summed, and the running day is dropped');
  const price = await bitview.metric({ id: 'brk_rprice_age_1y_2y', days: 3 });
  assert.equal(price.rows.at(-1).value, 10, 'realized price is summed realized cap over summed supply');
  assert.equal(price.how, 'realized cap / supply');
});

test('SOPR is value spent over its cost basis; a HODL wave is the band share of supply', async () => {
  const { bitview } = fake({ sth_value_destroyed_sum_24h: [110, 110, 110, 1], sth_net_realized_pnl_sum_24h: [10, 10, 10, 1], age_under_1h_supply: [1, 1, 1, 1], age_1h_to_1d_supply: [1, 1, 1, 1], circulating_supply: [200, 200, 200, 200] });
  assert.equal((await bitview.metric({ id: 'brk_sopr_lthsth_sth', days: 3 })).rows.at(-1).value, 1.1);
  assert.equal((await bitview.metric({ id: 'hodlw_24h', days: 3 })).rows.at(-1).value, 1);
});

test('rolling metrics read only each day\'s past', async () => {
  const issuance = [100, 100, 400, 999];
  const { bitview, asked } = fake({ subsidy_sum_24h_usd: issuance });
  const r = await bitview.metric({ id: 'puell', days: 3 });
  assert.equal(r.rows.length, 0, 'fewer than 365 days of history gives no Puell value, not a short-window one');
  assert.ok(asked.flat().includes('subsidy_sum_24h_usd'));
  const recipe = alphalabRecipe('puell'), cols = { subsidy_sum_24h_usd: [...Array(364).fill(100), 400] };
  assert.equal(recipe.at(cols, 364), 400 / ((364 * 100 + 400) / 365), 'day i uses days i-364..i only');
});

test('metrics out of reach say why, by kind', () => {
  assert.equal(alphalabRecipe('ex_balance').unavailable, 'entity');
  assert.equal(alphalabRecipe('proximity_mvrv').unavailable, 'proprietary');
  assert.equal(alphalabRecipe('brk_rcap_pnl_61_8_38_2_pct').unavailable, 'bands');
  assert.equal(alphalabRecipe('soprws_1_10').unavailable, 'parts');
  assert.equal(alphalabRecipe('get_funding'), null);
});

test('an unavailable metric is refused with its reason, not approximated', async () => {
  const { bitview, asked } = fake({});
  await assert.rejects(bitview.metric({ id: 'soprws_1_10' }), /not available from Bitview: Bitview does not publish/);
  assert.equal(asked.length, 0, 'nothing is fetched');
});

test('a long read asks for fewer series at a time, so no request passes the weight Bitview allows', async () => {
  const names = Array.from({ length: 10 }, (_, i) => `band_${i}`), { asked, bitview } = fake(Object.fromEntries(names.map((n, i) => [n, DATES.map((_, d) => i * 10 + d)])));
  const weight = (list, days) => list.reduce((w, n) => w + (n === 'date' ? 4 : 16) * days, 0);
  const long = await bitview.daily(names, 3650);
  assert.ok(asked.length > 1 && asked.every(list => weight(list, 3650) <= 320000), `request weights ${asked.map(list => weight(list, 3650)).join(', ')} must each stay within 320000`);
  assert.deepEqual(asked.flat().sort(), ['date', ...names].sort(), 'every series is asked for once');
  assert.deepEqual(long.map(r => [r.date, r.values.band_0, r.values.band_9]), [['2026-11-06', 0, 90], ['2026-11-07', 1, 91], ['2026-11-08', 2, 92]], 'and the parts line up by day');
  asked.length = 0;
  await bitview.daily(names, 365);
  assert.equal(asked.length, 1, 'a short read is still one request');
});
