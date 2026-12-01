// The series catalog and point-in-time stamping: each named series is read from its own source in the right shape and
// units, a registered FRED id never reaches Yahoo, every row carries when its value was first public, a study sees
// only values public by then, a revised value keeps what was first published, and the same data gives the same bytes.
// Readers are faked at their HTTP seam or as plain functions; nothing here touches the network.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createSeriesDesk, guessKind, SERIES_KINDS } from '../series/series-desk.mjs';
import { CATALOG, catalogList, catalogSearch, describe, lookup, pointInTime } from '../series/catalog.mjs';
import { createLauncher } from '../core/launcher.mjs';
import { alignAsOf, asOf, contentHash, knownIndex, periodEnd, stamp, usable } from '../series/point-in-time.mjs';
import { backtest, forward, ruleSearch } from '../series/series-compute.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';
import { createJobRunner } from '../core/job-runner.mjs';
import { createBundesbank, parseBundesbankCsv } from '../sources/bundesbank/bundesbank.mjs';
import { createStoxx, parseStoxxHistory } from '../sources/stoxx/stoxx.mjs';
import { FRED_NAMES } from '../sources/fred/fred.mjs';
import { createTftcEtfFlows, parseEtfFlows } from '../sources/tftc-etf-flows/tftc-etf-flows.mjs';
import { createBitview } from '../sources/bitview/bitview.mjs';

const DAY = 86400, HOUR = 3600, utc = (y, m, d, h = 0) => Date.UTC(y, m - 1, d, h) / 1000;
const NOW = utc(2026, 11, 18, 19) * 1000;
const text = body => ({ ok: true, status: 200, text: async () => body, json: async () => JSON.parse(body) });
const BUND_CSV = ['"",BBSSY.D.REN.EUR.A630.000000WT1010.A,BBSSY.D.REN.EUR.A630.000000WT1010.A_FLAGS', '"",Daily yield of the current 10 year federal bond,', 'Comment (in english),,', 'Decimals,2,', 'Time format code,P1D,', 'category,ZRWR,', 'unit,PROZENT,', 'unit multiplier,One,',
  'last update,2026-11-18 12:31:26,', '2026-11-13,3.30,', '2026-11-14,.,No value available', '2026-11-15,.,No value available', '2026-11-16,3.33,', '2026-11-17,3.35,', '2026-11-18,3.36,', ''].join('\n');
const days = (n, value = i => 100 + i, end = utc(2026, 11, 17)) => Array.from({ length: n }, (_, i) => ({ time: end - (n - 1 - i) * DAY, close: value(i) }));

function deskWith(t, readers, { now = () => NOW } = {}) {
  const home = mkdtempSync(join(tmpdir(), 'series-catalog-')), jobs = createJobRunner({ home, now });
  const desk = createSeriesDesk({ home, jobs, now, readers, fredIds: Object.keys(FRED_NAMES) });
  t.after(() => { desk.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); });
  return { desk, jobs, home };
}

test('Bundesbank yields: the CSV is read in percent, days with no fixing are skipped, and only the asked span is requested', async () => {
  const parsed = parseBundesbankCsv(BUND_CSV);
  assert.equal(parsed.unit, 'PROZENT');
  assert.equal(parsed.last_update, '2026-11-18 12:31:26');
  assert.deepEqual(parsed.rows.map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close]), [['2026-11-13', 3.3], ['2026-11-16', 3.33], ['2026-11-17', 3.35], ['2026-11-18', 3.36]]);
  const asked = [], bank = createBundesbank({ now: () => NOW, fetchImpl: async url => { asked.push(url); return text(BUND_CSV); } });
  const r = await bank.series({ id: 'de10y', days: 30 });
  assert.match(asked[0], /BBSSY\/D\.REN\.EUR\.A630\.000000WT1010\.A\?format=csv&lang=en&startPeriod=2026-10-19$/);
  assert.equal(r.unit, 'percent per annum');
  assert.equal(r.symbol, 'DE10Y');
  assert.match(r.payload_sha256, /^[0-9a-f]{64}$/);
  await bank.series({ id: 'DE2Y' });
  assert.match(asked[1], /A610\.000000WT0202\.A/);
  await assert.rejects(bank.series({ id: 'DE30Y' }), /id must be one of DE10Y, DE2Y/);
  await assert.rejects(createBundesbank({ fetchImpl: async () => text(BUND_CSV.replace('PROZENT', 'EUR')) }).series({ id: 'DE10Y' }), /expected a percent series/);
});

test('VSTOXX: the STOXX history file is read by symbol with day-first dates, oldest first', async () => {
  const file = 'Date;Symbol;Indexvalue\n17.11.2026;V2TX;21.8684\n04.01.1999;V2TX;18.2033\n18.11.2026;V2TX;22.1821\n18.11.2026;OTHER;1\n';
  assert.deepEqual(parseStoxxHistory(file, 'V2TX').map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close]), [['1999-01-04', 18.2033], ['2026-11-17', 21.8684], ['2026-11-18', 22.1821]]);
  const r = await createStoxx({ now: () => NOW, fetchImpl: async () => text(file) }).series({ symbol: 'V2TX', days: 30 });
  assert.deepEqual(r.rows.map(x => x.close), [21.8684, 22.1821], 'rows older than the span are left out');
  assert.equal(r.unit, 'index points');
  await assert.rejects(createStoxx({ fetchImpl: async () => text('Date;Symbol;Indexvalue\n') }).series({ symbol: 'V2TX' }), /held no rows/);
});

test('every catalog series has a kind the desk reads, units, a publication rule with its basis, and a revision statement', () => {
  for (const [asset, entry] of Object.entries(CATALOG)) {
    assert.ok(SERIES_KINDS.includes(entry.kind), `${asset}: kind ${entry.kind}`);
    if (entry.unavailable) { assert.match(entry.unavailable, /No free source/); continue; }
    assert.equal(typeof entry.read, 'function', `${asset} has a reader`);
    assert.ok(entry.units && entry.units.length > 2, `${asset} states its units`);
    assert.ok(['period_end', 'next_observation', 'next_weekday', 'weekly_release'].includes(entry.publication.rule), `${asset}: rule`);
    assert.ok(['reported', 'measured', 'assumed'].includes(entry.publication.basis), `${asset}: publication basis`);
    assert.ok(entry.publication.basis !== 'reported' || /^https:\/\//.test(entry.publication.url), `${asset}: a reported rule names its page`);
    assert.ok(entry.publication.statement.length > 20 && entry.revision.statement.length > 20, `${asset}: statements`);
    assert.ok(['final', 'revised', 'adjusted', 'unknown'].includes(entry.revision.behavior), `${asset}: revision`);
    assert.equal(guessKind(asset), entry.kind, `${asset} is never guessed`);
  }
  assert.equal(lookup('bund10y'), CATALOG.DE10Y);
  assert.equal(lookup('^STOXX50E'), CATALOG.SX5E);
  assert.equal(lookup('VSTOXX'), CATALOG.V2TX, 'six letters would otherwise read as an FX pair');
  assert.equal(lookup('DGS10', 'equity'), null, 'a kind that contradicts the entry asks for something else');
  assert.ok(catalogList().some(e => e.asset === 'XAUUSD' && e.unavailable));
});

test('a registered FRED id is read from FRED and never routed to Yahoo', async t => {
  const calls = [], rows = days(5);
  const { desk } = deskWith(t, { fred: async a => { calls.push(['fred', a.id]); return { symbol: a.id, source: 'FRED', rows }; }, yahoo: async a => { calls.push(['yahoo', a.symbol]); throw new Error('Yahoo returned HTTP 404'); } });
  for (const id of new Set([...Object.keys(FRED_NAMES), 'DGS30', 'DGS5', 'DCOILWTICO'])) {
    assert.equal(guessKind(id, Object.keys(FRED_NAMES)), 'rate', `${id} is a rate`);
    const r = await desk.getSeries({ asset: id });
    assert.equal(r.series_id, `rate:fred:${id}:1d`);
  }
  assert.equal(calls.filter(c => c[0] === 'yahoo').length, 0);
  assert.equal((await desk.getSeries({ asset: 'DGS30' })).units.prices, 'percent per annum');
  await assert.rejects(desk.getSeries({ asset: 'NOSUCHCO' }), /HTTP 404\. series_status lists the catalog/);
  assert.equal(calls.at(-1)[1], 'NOSUCHCO', 'an unregistered name is still read as a ticker');
});

test('the German curve: DE10Y, DE2Y and the derived spread on dates both have', async t => {
  const ten = days(4, i => 3.3 + i / 100), two = [...days(4, i => 3.0 + i / 50).slice(0, 2), ...days(4, i => 3.0 + i / 50).slice(3)];
  const { desk } = deskWith(t, { bundesbank: async ({ id }) => ({ symbol: id, source: 'Deutsche Bundesbank time series database', unit: 'percent per annum', payload_sha256: 'a'.repeat(64), rows: id === 'DE10Y' ? ten : two }) });
  const y = await desk.getSeries({ asset: 'DE10Y' });
  assert.equal(y.series_id, 'rate:bundesbank:DE10Y:1d');
  assert.equal(y.units.prices, 'percent per annum');
  assert.equal(y.data.payload_hash, 'a'.repeat(64));
  const spread = await desk.getSeries({ asset: 'DE10Y2Y' });
  assert.equal(spread.series_id, 'rate:bundesbank:DE10Y2Y:1d');
  assert.equal(spread.units.prices, 'percentage points');
  assert.deepEqual(spread.rows.map(r => r.close), [0.3, 0.29, 0.27], 'the date only one series has is left out');
  assert.equal(spread.data.derived, 'DE10Y - DE2Y');
});

test('index, oil and metals: named series resolve to their provider symbols; spot gold and silver say why they are missing', async t => {
  const asked = [];
  const { desk } = deskWith(t, { yahoo: async a => { asked.push(a.symbol); return { symbol: a.symbol, source: 'Yahoo', currency: 'USD', rows: days(3).map(r => ({ ...r, open: r.close, high: r.close, low: r.close, volume: 1 })) }; },
    stoxx: async a => ({ symbol: a.symbol, source: 'STOXX Ltd. index history file', unit: 'index points', rows: days(3) }) });
  for (const [asset, symbol, units] of [['SX5E', '^STOXX50E', 'index points (EUR)'], ['WTI', 'CL=F', 'USD per barrel'], ['GOLD_FUT', 'GC=F', 'USD per troy ounce'], ['SILVER_FUT', 'SI=F', 'USD per troy ounce']]) {
    const r = await desk.getSeries({ asset });
    assert.equal(r.series_id, `equity:yahoo:${symbol}:1d`);
    assert.equal(r.units.prices, units);
    assert.equal(r.data.revision.behavior, 'adjusted');
    assert.equal(r.data.point_in_time.status, 'timing_only');
  }
  assert.deepEqual(asked, ['^STOXX50E', 'CL=F', 'GC=F', 'SI=F']);
  const v = await desk.getSeries({ asset: 'VSTOXX' });
  assert.equal(v.series_id, 'rate:stoxx:V2TX:1d');
  assert.equal(v.units.prices, 'index points');
  await assert.rejects(desk.getSeries({ asset: 'XAUUSD' }), /No free source of daily spot gold history.*GOLD_FUT is the COMEX front-month future, which is not spot/);
  await assert.rejects(desk.getSeries({ asset: 'XAG/USD' }), /spot silver/);
  await assert.rejects(desk.getSeries({ asset: 'DE10Y' }), /read from bundesbank, which this desk was started without/);
});

test('Bitcoin chain series: old supply is the sum of age bands over circulating supply, and realized volatility uses only past days', async t => {
  const bands5 = ['5y_to_6y', '6y_to_7y', '7y_to_8y', '8y_to_10y', '10y_to_12y', '12y_to_15y', 'over_15y'], asked = [];
  const price = i => 50000 * Math.exp(0.02 * Math.sin(i * 1.7) + 0.0004 * i);
  // Like Bitview, the fake returns the last n of its 800 complete days.
  const bitview = async (names, n) => { asked.push(names); return Array.from({ length: 800 }, (_, i) => ({ date: new Date((utc(2024, 1, 1) + i * DAY) * 1000).toISOString().slice(0, 10),
    values: Object.fromEntries(names.map(name => [name, name === 'circulating_supply' ? 20_000_000 : name === 'price_close' ? price(i) : name === 'age_3y_to_4y_supply' ? 800_000 : name === 'age_4y_to_5y_supply' ? (i === 798 ? null : 700_000) : 500_000])) })).slice(-n); };
  const { desk } = deskWith(t, { bitview });
  const five = await desk.getSeries({ asset: 'BTC_SUPPLY_5Y_PLUS', days: 3 });
  assert.deepEqual(asked[0], [...bands5.map(b => `age_${b}_supply`), 'circulating_supply']);
  assert.equal(five.rows[0].close, 17.5, 'seven bands of 500,000 over 20,000,000');
  assert.equal(five.units.prices, 'percent of circulating supply');
  const three = await desk.getSeries({ asset: 'BTC_SUPPLY_3Y_PLUS', days: 3 });
  assert.equal(three.rows[0].close, 25);
  assert.equal(three.rows.length, 2, 'a day missing one band has no value, never a partial sum');
  assert.equal(three.data.revision.behavior, 'revised');
  const vol = await desk.getSeries({ asset: 'BTC_RVOL_1Y', days: 10 });
  assert.equal(vol.units.prices, 'percent, annualized');
  assert.equal(vol.rows.length, 10);
  const returns = Array.from({ length: 800 }, (_, i) => (i ? Math.log(price(i) / price(i - 1)) : null)), window = returns.slice(800 - 365), mean = window.reduce((s, x) => s + x, 0) / 365;
  const direct = Math.sqrt(window.reduce((s, x) => s + (x - mean) ** 2, 0) / 364 * 365) * 100;
  assert.ok(Math.abs(vol.rows.at(-1).close - direct) < 1e-3, `rolling ${vol.rows.at(-1).close} against direct ${direct}`);
  const { desk: later } = deskWith(t, { bitview: async (names, n) => (await bitview(names, n)).map(g => (g.date < '2026-02-28' ? g : { ...g, values: { price_close: g.values.price_close * 3 } })) });
  const changed = await later.getSeries({ asset: 'BTC_RVOL_1Y', days: 20 }), before = new Map((await desk.getSeries({ asset: 'BTC_RVOL_1Y', days: 20 })).rows.map(r => [r.time, r.close]));
  const kept = changed.rows.filter(r => r.time < utc(2026, 2, 28));
  assert.ok(kept.length >= 5 && kept.every(r => r.close === before.get(r.time)), 'days before the change keep their value');
  assert.ok(changed.rows.at(-1).close > 2 * before.get(changed.rows.at(-1).time), 'and the changed days do move it');
});

test('the free-tier series: ETF flows and volume, exchange flows, delta cap and the accumulation/distribution line', async t => {
  const file = { updatedThrough: '2026-11-17', days: [{ date: '2026-11-17', netFlowUsd: -239944866.82, perEtfUsd: { IBIT: -209542400, FBTC: 0 } }, { date: '2024-01-11', netFlowUsd: 655300000, perEtfUsd: {} }, { date: '2026-11-14', netFlowUsd: null }, { date: 'soon', netFlowUsd: 1 }] };
  assert.deepEqual(parseEtfFlows(file).map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close, r.funds]), [['2024-01-11', 655300000, 0], ['2026-11-17', -239944866.82, 2]], 'oldest first; a session with no total is skipped');
  assert.throws(() => parseEtfFlows({}), /no days list/);
  const flows = await createTftcEtfFlows({ now: () => NOW, fetchImpl: async () => text(JSON.stringify(file)) }).flows({ days: 30 });
  assert.deepEqual(flows.rows, [{ time: utc(2026, 11, 17), close: -239944866.82 }]);
  assert.match(flows.source, /TFTC.*CC BY 4\.0/, 'the attribution the licence asks for travels with the data');
  const funds = [], bar = (d, volume, close) => ({ time: utc(2026, 11, d, 14) + 1800, open: close, high: close, low: close, close, volume });
  const { desk } = deskWith(t, {
    tftc: async () => flows,
    yahoo: async a => { funds.push(a.symbol); if (a.symbol === 'FAIL') throw new Error('down'); return { symbol: a.symbol, source: 'Yahoo', rows: a.symbol === 'BTC' ? [bar(17, 10, 2)] : [bar(14, 10, 2), bar(17, 10, 2)] }; },
    bitview: async names => [100, 200, 300].map((cap, i) => ({ date: `2026-11-1${5 + i}`, values: Object.fromEntries(names.map(n => [n, n === 'market_cap' ? cap : [80, 150, 260][i]])) })),
    coinmetrics: async a => ({ rows: [{ time: '2026-11-16T00:00:00.000000000Z', values: { [a.metrics[0]]: 28742.75 } }, { time: '2026-11-15T00:00:00.000000000Z', values: { [a.metrics[0]]: 100 } }, { time: '2026-11-14T00:00:00.000000000Z', values: { [a.metrics[0]]: null } }] }),
    coinbase: async () => ({ symbol: 'BTC-USD', source: 'Coinbase Exchange public candles', rows: [{ time: utc(2026, 11, 14), open: 5, high: 10, low: 0, close: 10, volume: 5 }, { time: utc(2026, 11, 15), open: 5, high: 10, low: 0, close: 0, volume: 2 }, { time: utc(2026, 11, 16), open: 5, high: 5, low: 5, close: 5, volume: 9 }, { time: utc(2026, 11, 17), open: 5, high: 10, low: 0, close: 7.5, volume: 4 }] }) });
  const flow = await desk.getSeries({ asset: 'BTC_ETF_NET_FLOW' });
  assert.deepEqual([flow.series_id, flow.units.prices, flow.data.revision.behavior, flow.rows[0].available_at], ['rate:tftc:BTC_ETF_NET_FLOW:1d', 'USD per day', 'revised', utc(2026, 11, 18, 14)], 'a flow is public the next weekday');
  const volume = await desk.getSeries({ asset: 'BTC_ETF_VOLUME' });
  assert.equal(funds.length, 11, 'every listed fund is read');
  assert.deepEqual(volume.rows.map(r => [r.time, r.close]), [[utc(2026, 11, 14), 200], [utc(2026, 11, 17), 220]], 'shares x close summed per UTC date; a fund joins on its first day');
  assert.equal(volume.series_id, 'rate:yahoo:BTC_ETF_VOLUME:1d');
  const cap = await desk.getSeries({ asset: 'BTC_DELTA_CAP' });
  assert.deepEqual(cap.rows.map(r => r.close), [-20, 0, 60], 'realized cap minus the mean of market cap so far: 80-100, 150-150, 260-200');
  const inflow = await desk.getSeries({ asset: 'BTC_EXCHANGE_INFLOW' });
  assert.deepEqual(inflow.rows.map(r => [r.time, r.close]), [[utc(2026, 11, 15), 100], [utc(2026, 11, 16), 28742.75]], 'oldest first, the missing value left out');
  assert.deepEqual([inflow.units.prices, inflow.data.point_in_time.status, inflow.rows[1].available_at], ['BTC per day', 'no', utc(2026, 11, 17, 4)]);
  assert.equal((await desk.getSeries({ asset: 'BTC_EXCHANGE_BALANCE' })).units.prices, 'BTC');
  const line = await desk.getSeries({ asset: 'BTC_AD_LINE' });
  assert.deepEqual(line.rows.map(r => r.close), [5, 3, 3, 5], 'close at the high adds the volume, at the low takes it away, a flat bar adds nothing, three quarters up adds half');
  const { desk: short } = deskWith(t, { yahoo: async a => { if (a.symbol === 'ARKB') throw new Error('Yahoo returned HTTP 500 for ARKB'); return { symbol: a.symbol, source: 'Yahoo', rows: [bar(17, 10, 2)] }; } });
  await assert.rejects(short.getSeries({ asset: 'BTC_ETF_VOLUME' }), /HTTP 500 for ARKB/, 'a fund that cannot be read fails the total instead of leaving it short');
});

test('publication rules: when a value was first public', () => {
  const fri = utc(2026, 11, 13), mon = utc(2026, 11, 16), tue = utc(2026, 11, 17), rows = [{ time: fri, close: 1 }, { time: mon, close: 2 }, { time: tue, close: 3 }];
  assert.equal(periodEnd(utc(2026, 11, 13, 13) + 1800, { interval: '1d' }), utc(2026, 11, 14), 'a daily bar ends with its UTC day whatever time the session opened');
  assert.equal(periodEnd(utc(2026, 11, 12, 23), { interval: '1d' }), utc(2026, 11, 14), 'a session that opens at 23:00 UTC closes after midnight, so its bar ends with the next UTC day');
  assert.equal(periodEnd(utc(2026, 11, 13, 13), { interval: '1h' }), utc(2026, 11, 13, 14));
  assert.equal(periodEnd(utc(2026, 10, 1), { frequency: 'monthly' }), utc(2026, 11, 1));
  const bars = stamp(rows, { publication: { rule: 'period_end', lag_seconds: 0 }, observation: 'bar', seenAt: tue + 10 * HOUR });
  assert.deepEqual(bars.map(r => r.available_at), [fri + DAY, mon + DAY, tue + DAY]);
  assert.deepEqual(usable(bars, tue + 10 * HOUR).map(r => r.close), [1, 2], 'a bar still forming is not usable, even though the read returned it');
  const next = stamp(rows, { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR }, observation: 'point' });
  assert.deepEqual(next.map(r => r.available_at), [mon + 22 * HOUR, tue + 22 * HOUR, tue + DAY + 22 * HOUR], 'Friday is released on the next observation date, across the weekend');
  const holiday = stamp([{ time: fri, close: 1 }, { time: tue, close: 3 }], { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR }, observation: 'point' });
  assert.equal(holiday[0].available_at, tue + 22 * HOUR, 'a Monday with no observation is skipped without a holiday calendar');
  assert.equal(stamp(rows, { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR }, observation: 'point', seenAt: tue + DAY + HOUR }).at(-1).available_at, tue + DAY + HOUR, 'a point seen in a read was public by then');
  assert.equal(stamp([{ time: fri, close: 1 }], { publication: { rule: 'next_weekday', utc_seconds: 22 * HOUR }, observation: 'point' })[0].available_at, mon + 22 * HOUR);
  assert.deepEqual(stamp([{ time: fri, close: 1 }, { time: mon, close: 2 }], { publication: { rule: 'weekly_release', weekday: 1, utc_seconds: 22 * HOUR }, observation: 'point' }).map(r => r.available_at), [mon + 22 * HOUR, mon + 7 * DAY + 22 * HOUR],
    'Friday the 13th is in the Monday the 16th release; Monday the 16th waits for the 23rd');
  const monthly = stamp([{ time: utc(2026, 10, 1), close: 1 }], { publication: { rule: 'period_end', lag_seconds: 31 * DAY }, observation: 'point', frequency: 'monthly' });
  assert.equal(monthly[0].available_at, utc(2026, 12, 2));
  assert.ok(stamp([{ time: 0, close: 1 }, { time: DAY, close: 2 }], { publication: { rule: 'period_end', lag_seconds: 0 }, observation: 'point', seenAt: r => (r.time ? 100 : 5 * DAY) }).every((r, i, all) => !i || r.available_at >= all[i - 1].available_at), 'availability never runs backwards');
});

test('as-of reads: only values public at the decision time are joined', () => {
  const rows = stamp(days(5, i => i, utc(2026, 11, 13)), { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR }, observation: 'point' });
  assert.equal(asOf(rows, rows[1].available_at - 1).close, 0);
  assert.equal(asOf(rows, rows[1].available_at).close, 1);
  assert.equal(asOf(rows, rows[0].available_at - 1), null);
  assert.deepEqual(alignAsOf([rows[0].time, rows[0].available_at, rows[3].available_at + 5], rows).map(r => r?.close ?? null), [null, 0, 3]);
});

test('a study acts on a value only once it is public: market bars are unchanged, a value released a day later enters a bar later', () => {
  const plain = Array.from({ length: 300 }, (_, i) => ({ time: i * DAY, close: 100 * (1 + 0.1 * Math.sin(i / 7)) + i * 0.05 }));
  const bars = stamp(plain, { publication: { rule: 'period_end', lag_seconds: 0 }, observation: 'bar' }), late = stamp(plain, { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR }, observation: 'point' });
  assert.deepEqual(knownIndex(plain), plain.map((_, i) => i), 'rows without stamps act at once');
  assert.deepEqual(knownIndex(bars), plain.map((_, i) => i));
  assert.deepEqual(knownIndex(late).slice(0, 3), [1, 2, 3]);
  assert.equal(knownIndex(late).at(-1), 300, 'the last value is not public by the end of the last row');
  const rule = [{ feature: 'rsi_14', op: '<=', value: 35 }], a = backtest(plain, { rule }), b = backtest(bars, { rule });
  assert.deepEqual(b, a, 'stamped market bars give the same backtest as before');
  assert.deepEqual(forward(bars, 5), forward(plain, 5));
  assert.ok(a.trades > 2);
  // recent_trades is newest first, so on a short series its last entry is the first trade.
  const first = backtest(plain.slice(0, 80), { rule }).recent_trades.at(-1), delayed = backtest(late.slice(0, 80), { rule }).recent_trades.at(-1);
  assert.equal(delayed.signal_time, first.signal_time, 'the same first signal');
  assert.equal(delayed.entry_time, first.entry_time + DAY, 'entered one bar later');
  assert.equal(forward(late, 5)[10], (plain[16].close / plain[11].close - 1) * 100, 'the outcome starts where the value was public');
});

test('the store keeps what was first published: a forming bar is replaced, a finished value that changes is counted and kept', async t => {
  let clock = NOW, value = 4.1;
  const tue = utc(2026, 11, 17), wed = utc(2026, 11, 18);
  const readers = { fred: async () => ({ symbol: 'CPIAUCSL', source: 'FRED', rows: [{ time: utc(2026, 9, 1), close: 320.1 }, { time: utc(2026, 10, 1), close: value }] }),
    coinbase: async () => ({ symbol: 'BTC-USD', source: 'Coinbase', currency: 'USD', rows: [{ time: tue, open: 1, high: 2, low: 1, close: 10, volume: 1 }, { time: wed, open: 1, high: 2, low: 1, close: value, volume: 1 }] }) };
  const { desk, jobs, home } = deskWith(t, readers, { now: () => clock });
  const store = async asset => { const done = await jobs.settled(desk.backfill({ asset, days: 100 }).job.id); assert.equal(done.status, 'done', done.error); return done.result; };
  const first = await store('CPIAUCSL');
  assert.match(first.content_hash, /^[0-9a-f]{64}$/);
  await store('BTC');
  value = 4.3; clock += 2 * DAY * 1000;
  await store('CPIAUCSL'); await store('BTC');
  const db = new DatabaseSync(join(home, 'series.sqlite'), { readOnly: true });
  t.after(() => db.close());
  const row = (id, time) => db.prepare('SELECT close, first_close, first_seen_at, revisions FROM series_rows WHERE series_id=? AND time=?').get(id, time);
  assert.deepEqual({ ...row('rate:fred:CPIAUCSL:1d', utc(2026, 10, 1)) }, { close: 4.3, first_close: 4.1, first_seen_at: NOW / 1000, revisions: 1 }, 'the revised value is stored, the first one kept');
  assert.equal(row('rate:fred:CPIAUCSL:1d', utc(2026, 9, 1)).revisions, 0, 'an unchanged value is not a revision');
  assert.deepEqual({ ...row('crypto:coinbase:BTC-USD:1d', wed) }, { close: 4.3, first_close: 4.3, first_seen_at: NOW / 1000 + 2 * DAY, revisions: 0 }, 'the bar that was still forming was replaced, not revised');
  assert.equal(db.prepare('SELECT COUNT(*) n FROM series_fetches').get().n, 4);
  const cpi = await desk.load({ series_id: 'rate:fred:CPIAUCSL:1d' });
  assert.equal(cpi.rows.at(-1).close, 4.1, 'a study on a revised series uses the first-published value');
  assert.equal(cpi.data.point_in_time.status, 'from_capture');
  assert.match(cpi.data.point_in_time.note, /rows first stored from 2026-11-18/);
  assert.equal((await desk.load({ asset: 'CPIAUCSL' })).data.point_in_time.status, 'no', 'a live read of a revised series is today\'s values');
  assert.equal((await desk.load({ series_id: 'crypto:coinbase:BTC-USD:1d' })).rows.at(-1).close, 4.3, 'market data keeps its latest value');
  assert.equal(desk.status().series.find(s => s.series_id === 'rate:fred:CPIAUCSL:1d').revision, 'revised');
  assert.ok(desk.status().catalog.some(e => e.asset === 'DE10Y'));
});

test('a store made before the point-in-time columns is upgraded in place and keeps its rows', async t => {
  const home = mkdtempSync(join(tmpdir(), 'series-old-')), old = new DatabaseSync(join(home, 'series.sqlite'));
  old.exec(`CREATE TABLE series (id TEXT PRIMARY KEY, kind TEXT NOT NULL, source TEXT NOT NULL, symbol TEXT NOT NULL, interval TEXT NOT NULL, name TEXT, provider TEXT, note TEXT, rows INTEGER NOT NULL DEFAULT 0, first_time INTEGER, last_time INTEGER, updated_at INTEGER NOT NULL);
    CREATE TABLE series_rows (series_id TEXT NOT NULL, time INTEGER NOT NULL, open REAL, high REAL, low REAL, close REAL NOT NULL, volume REAL, PRIMARY KEY (series_id, time)) WITHOUT ROWID;
    INSERT INTO series VALUES ('rate:fred:DGS10:1d', 'rate', 'fred', 'DGS10', '1d', NULL, 'FRED', NULL, 2, 1, 2, ${NOW});`);
  const put = old.prepare('INSERT INTO series_rows VALUES (?, ?, NULL, NULL, NULL, ?, NULL)');
  put.run('rate:fred:DGS10:1d', utc(2026, 11, 13), 4.1); put.run('rate:fred:DGS10:1d', utc(2026, 11, 16), 4.2);
  old.close();
  const jobs = createJobRunner({ home }), desk = createSeriesDesk({ home, jobs, now: () => NOW, readers: {} });
  t.after(() => { desk.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); });
  const s = await desk.load({ series_id: 'rate:fred:DGS10:1d' });
  assert.deepEqual(s.rows.map(r => r.close), [4.1, 4.2]);
  assert.equal(s.rows[0].available_at, utc(2026, 11, 16, 22), 'old rows get their availability from the rule alone');
  assert.equal(s.data.point_in_time.status, 'no');
  createSeriesDesk({ home, jobs, now: () => NOW, readers: {} }).close();
});

test('every row carries its source, series, units, as-of time, publication, revision and content hash', async t => {
  const { desk, jobs } = deskWith(t, { bundesbank: async ({ id }) => ({ symbol: id, source: 'Deutsche Bundesbank time series database', unit: 'percent per annum', payload_sha256: 'b'.repeat(64), rows: days(4, i => 3 + i / 10, utc(2026, 11, 18)) }) });
  const live = await desk.getSeries({ asset: 'DE10Y' });
  assert.ok(live.rows.every(r => Number.isFinite(r.available_at) && !('ends_at' in r)));
  assert.equal(live.rows.at(-1).available_at, NOW / 1000, 'today\'s published value was public when it was read');
  for (const field of ['series_id', 'source', 'units', 'as_of', 'content_hash', 'publication', 'revision', 'point_in_time']) assert.ok(live.data[field] !== undefined && live.data[field] !== null, `data.${field}`);
  assert.equal(live.data.content_hash, contentHash(live.rows));
  assert.equal((await jobs.settled(desk.backfill({ asset: 'DE10Y' }).job.id)).status, 'done');
  const csv = readFileSync(desk.exportData({ series_id: 'rate:bundesbank:DE10Y:1d' }).path, 'utf8').split('\n');
  assert.equal(csv[0], 'time,date,open,high,low,close,volume,series_id,source,units,as_of,available_at,first_seen_at,first_close,revisions,publication,revision,content_hash');
  assert.match(csv[1], /^\d+,2026-11-15T00:00:00\.000Z,,,,3,,"rate:bundesbank:DE10Y:1d","Deutsche Bundesbank time series database","percent per annum",\d+,\d+,\d+,3,0,period_end\+0s,unknown,[0-9a-f]{64}$/);
  const json = JSON.parse(readFileSync(desk.exportData({ series_id: 'rate:bundesbank:DE10Y:1d', format: 'json' }).path, 'utf8'));
  assert.equal(json.data.units, 'percent per annum');
  assert.ok(json.rows.every(r => r.content_hash === live.data.content_hash && r.as_of === NOW / 1000));
});

test('a study never sees a bar that has not closed, and the same stored data gives byte-identical results', async t => {
  const end = utc(2026, 11, 18), rows = Array.from({ length: 400 }, (_, i) => ({ time: end - (399 - i) * DAY, open: 1, high: 2, low: 1, close: 100 * (1 + 0.08 * Math.sin(i / 5)) + ((i * 7919) % 13) / 10, volume: 1 }));
  const { desk, jobs } = deskWith(t, { coinbase: async () => ({ symbol: 'BTC-USD', source: 'Coinbase', currency: 'USD', rows }) });
  const live = await desk.load({ asset: 'BTC' });
  assert.equal(live.rows.length, 399, 'the bar for today, still forming at 19:00 UTC, is held back');
  assert.equal(live.data.not_yet_public, 1);
  assert.equal(live.data.units, 'USD');
  assert.equal((await jobs.settled(desk.backfill({ asset: 'BTC', days: 400 }).job.id)).status, 'done');
  const research = createSeriesResearch({ load: a => desk.load(a), db: desk.db, now: () => NOW }), tool = name => research.tools().find(x => x.name === name).handler;
  const run = async () => JSON.stringify([await tool('series_rule_search')({ series_id: 'crypto:coinbase:BTC-USD:1d', objective: 'lift' }), await tool('series_backtest')({ series_id: 'crypto:coinbase:BTC-USD:1d', rule: [{ feature: 'rsi_14', op: '<=', value: 40 }] })]);
  const one = await run(), two = await run();
  assert.equal(two, one, 'two runs over the pinned series are byte-identical');
  const search = JSON.parse(one)[0];
  assert.equal(search.rows, 399);
  assert.equal(search.data.content_hash, (await desk.load({ series_id: 'crypto:coinbase:BTC-USD:1d' })).data.content_hash);
  assert.equal(search.data.content_hash, live.data.content_hash, 'a stored series and a live read of the same rows have one hash');
  assert.deepEqual(search.rules, ruleSearch(rows.slice(0, 399), {}).rules, 'the search ran on the closed bars only');
});

test('point-in-time is said in one word for each revision behaviour', () => {
  const meta = behavior => ({ revision: { behavior } });
  assert.equal(pointInTime(meta('final')).status, 'yes');
  assert.equal(pointInTime(meta('adjusted')).status, 'timing_only');
  assert.equal(pointInTime(meta('revised')).status, 'no');
  assert.equal(pointInTime(meta('revised'), { capturedFrom: utc(2026, 11, 18) }).status, 'from_capture');
  assert.equal(pointInTime(meta('unknown')).status, 'unknown');
  assert.equal(describe({ source: 'coinbase', symbol: 'BTC-USD', currency: 'USD' }).units, 'USD');
  assert.equal(describe({ source: 'fred', symbol: 'ANYTHING' }).revision.behavior, 'revised', 'an unregistered FRED id still says FRED revises');
});

test('the desk search finds a named series by the words people use and says which get_series call reads it', () => {
  const launcher = createLauncher({ tools: () => [], collections: catalogSearch });
  const top = query => launcher.search({ query }).results[0];
  for (const [query, asset] of [['German 10-year yield', 'DE10Y'], ['german 10 year minus 2 year yield spread', 'DE10Y2Y'], ['bund yield', 'DE10Y'], ['VSTOXX level', 'V2TX'], ['euro stoxx 50', 'SX5E'], ['WTI future', 'WTI'], ['WTI crude oil spot', 'DCOILWTICO'], ['bitcoin supply 5 years', 'BTC_SUPPLY_5Y_PLUS'], ['bitcoin realized volatility', 'BTC_RVOL_1Y'], ['30-year treasury yield', 'DGS30']]) {
    const hit = top(query);
    assert.equal(hit?.id, asset, `"${query}" found ${hit?.id}`);
    assert.deepEqual(hit.action, { tool: 'get_series', args: { asset } });
  }
  assert.match(launcher.search({ query: 'spot gold' }).results.find(r => r.id === 'XAUUSD').detail, /No free source of daily spot gold/, 'a series that cannot be read says so in the search');
});

test('on-chain valuation series and the long Bitcoin price are named; ETF volume starts the day the ETFs listed', async t => {
  const n = 45, dates = Array.from({ length: n }, (_, i) => new Date((utc(2026, 11, 18) - (n - 1 - i) * DAY) * 1000).toISOString().slice(0, 10));
  const data = { market_cap: dates.map((_, i) => 1000 + 37 * i + 90 * Math.sin(i)), realized_cap: dates.map((_, i) => 600 + 9 * i), price_close: dates.map((_, i) => 50 + i), price: dates.map((_, i) => 50 + i), median_realized_price: dates.map(() => 25), sth_mvrv: dates.map((_, i) => 1 + i / 100), lth_mvrv: dates.map(() => 2), mvrv: dates.map(() => 1.5) };
  const source = createBitview({ now: () => NOW, fetchImpl: async url => { const u = new URL(url), names = u.searchParams.get('series').split(','), start = Number(u.searchParams.get('start')); return new Response(JSON.stringify(names.map(name => ({ index: 'day1', data: (name === 'date' ? dates : data[name]).slice(start) })))); } });
  const bar = (y, m, d) => ({ time: utc(y, m, d, 14) + 1800, open: 2, high: 2, low: 2, close: 2, volume: 10 });
  const { desk } = deskWith(t, { bitview: (names, days) => source.daily(names, days), yahoo: async a => ({ symbol: a.symbol, source: 'Yahoo', rows: a.symbol === 'GBTC' ? [bar(2023, 6, 1), bar(2024, 1, 10), bar(2024, 1, 11), bar(2024, 1, 12)] : [bar(2024, 1, 11), bar(2024, 1, 12)] }) });
  const price = await desk.getSeries({ asset: 'BTC_CLOSE', days: 400 });
  assert.deepEqual([price.series_id, price.series_kind, price.units.prices, price.rows.length], ['crypto:bitview:BTC_CLOSE:1d', 'crypto', 'USD', n - 1], 'the day still running is left out');
  assert.equal(price.rows.at(-1).available_at, utc(2026, 11, 18, 2), 'a UTC day is public two hours after it ends');
  await assert.rejects(desk.getSeries({ asset: 'BTC_CLOSE', interval: '1h' }), /BTC_CLOSE is a daily series/);
  const z = await desk.getSeries({ asset: 'mvrv-z', days: 400 }), recipe = await source.metric({ id: 'mvrv_z', days: 400 });
  assert.equal(z.series_id, 'rate:bitview:BTC_MVRV_Z:1d');
  assert.equal(z.rows.length, n - 1 - 29, 'thirty days of market cap before the first value');
  assert.deepEqual(z.rows.map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close]), recipe.rows.map(r => [r.date, Math.round(r.value * 1e6) / 1e6]), 'the same numbers as the Bitview reader\'s own mvrv_z recipe');
  assert.deepEqual((await desk.getSeries({ asset: 'BTC_MVRV_MEDIAN', days: 400 })).rows.slice(0, 2).map(r => r.close), [2, 2.04], 'price over the median realized price');
  assert.deepEqual([(await desk.getSeries({ asset: 'STH-MVRV', days: 400 })).series_id, (await desk.getSeries({ asset: 'BTC_LTH_MVRV', days: 400 })).rows[0].close, (await desk.getSeries({ asset: 'BTC_MARKET_CAP', days: 400 })).units.prices], ['rate:bitview:BTC_STH_MVRV:1d', 2, 'USD']);
  const volume = await desk.getSeries({ asset: 'BTC_ETF_VOLUME', days: 4000 });
  assert.deepEqual(volume.rows.map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close]), [['2024-01-11', 220], ['2024-01-12', 220]], 'GBTC traded as a trust before the listing day, and that is not ETF volume');
  for (const asset of ['BTC_CLOSE', 'BTC_MARKET_CAP', 'BTC_MVRV', 'BTC_STH_MVRV', 'BTC_LTH_MVRV', 'BTC_MVRV_MEDIAN', 'BTC_MVRV_Z']) assert.ok(desk.catalogSearch().some(e => e.id === asset && /bitcoin/i.test(e.detail)), `${asset} is findable by the words people use`);
});

test('a Thalex skew file that runs days behind says so and names the current Deribit series', async t => {
  const at = (d, h) => utc(2026, 11, d, h);
  const thalex = async () => ({ source: 'Thalex published skew history cache (thalextech.github.io)', source_through: at(8, 6), rows: [
    { time: at(7, 23), tenor_days: 30, call_iv: 0.38, put_iv: 0.44 }, { time: at(8, 5), tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }, { time: at(8, 5), tenor_days: 90, call_iv: 0.40, put_iv: 0.43 }] });
  const { desk: late } = deskWith(t, { thalex }, { now: () => at(21, 6) * 1000 });
  const skew = await late.getSeries({ asset: 'BTC_SKEW_25D_1M', days: 400 });
  assert.deepEqual(skew.stale, { days_behind: 13, last_day: '2026-11-08', use_instead: 'BTC_SKEW_DERIBIT_25D_1M' }, 'thirteen days behind, with the current sibling');
  assert.match(skew.note, /The newest row is 2026-11-08, 13 days ago; for the current reading use BTC_SKEW_DERIBIT_25D_1M\./);
  const longer = await late.getSeries({ asset: 'BTC_SKEW_25D_3M', days: 400 });
  assert.equal(longer.stale.use_instead, null, 'the 90-day tenor has no current sibling, and says so');
  assert.match(longer.note, /no current series replaces it/);
  const { desk: fresh } = deskWith(t, { thalex }, { now: () => at(9, 12) * 1000 });
  assert.equal((await fresh.getSeries({ asset: 'BTC_SKEW_25D_1M', days: 400 })).stale, null, 'a file a day behind is not flagged');
});

test('Thalex skew days rebuilt after the published file reach today, and the note says how they were made', async t => {
  const at = (d, h) => utc(2026, 11, d, h);
  const thalex = async () => ({ source: 'Thalex published skew history cache (thalextech.github.io), later days rebuilt from Thalex public option marks', source_through: at(8, 6), rebuilt_from: at(9, 0), rebuilt_through: at(21, 6), rows: [
    { time: at(8, 5), tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }, { time: at(9, 0), tenor_days: 30, call_iv: 0.38, put_iv: 0.43, rebuilt: true }, { time: at(21, 6), tenor_days: 30, call_iv: 0.40, put_iv: 0.42, rebuilt: true }] });
  const { desk } = deskWith(t, { thalex }, { now: () => at(21, 7) * 1000 });
  const skew = await desk.getSeries({ asset: 'BTC_SKEW_25D_1M', days: 400 });
  assert.deepEqual(skew.rows.map(r => [new Date(r.time * 1000).toISOString().slice(0, 10), r.close]), [['2026-11-08', -5], ['2026-11-21', -2]], 'the rebuilt 23:00 bar of 8 Nov wins that day over the file\'s 05:00 reading; today is the latest hour');
  assert.equal(skew.stale, null, 'current rows: no staleness note');
  assert.match(skew.note, /Days from 2026-11-08 to 2026-11-21 are not in the file and are rebuilt here from Thalex's hourly option marks/);
  assert.match(skew.note, /BTCUSD index standing in for the expiry's forward/);
  const { desk: down } = deskWith(t, { thalex: async () => ({ source: 'Thalex published skew history cache (thalextech.github.io)', source_through: at(8, 6), rebuilt_from: null, rebuilt_through: null, rebuild_error: 'Thalex returned HTTP 503', rows: [{ time: at(8, 5), tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }] }) }, { now: () => at(21, 7) * 1000 });
  assert.match((await down.getSeries({ asset: 'BTC_SKEW_25D_1M', days: 400 })).note, /could not be rebuilt from Thalex's option marks \(Thalex returned HTTP 503\)[\s\S]*for the current reading use BTC_SKEW_DERIBIT_25D_1M/);
});

test('options skew from Thalex\'s published history is a named daily series: call IV minus put IV, the last reading of each UTC day', async t => {
  const at = (d, h) => utc(2026, 11, d, h), asked = [];
  const { desk } = deskWith(t, { thalex: async a => { asked.push(a); return { source: 'Thalex published skew history cache (thalextech.github.io)', source_through: at(8, 22), rows: [
    { time: at(7, 9), tenor_days: 30, call_iv: 0.40, put_iv: 0.45 }, { time: at(7, 23), tenor_days: 30, call_iv: 0.38, put_iv: 0.44 }, { time: at(8, 0), tenor_days: 30, call_iv: 0.37, put_iv: 0.44 },
    { time: at(8, 23), tenor_days: 30, call_iv: 0.375, put_iv: 0.416 }, { time: at(8, 23), tenor_days: 90, call_iv: 0.40, put_iv: 0.43 }] }; } });
  const skew = await desk.getSeries({ asset: 'BTC_SKEW_25D_1M', days: 400 });
  assert.deepEqual(asked, [{ underlying: 'BTC', delta: 25 }]);
  assert.deepEqual(skew.rows.map(r => [r.time, r.close]), [[at(7, 0), -7], [at(8, 0), -4.1]], 'a reading whose bar closes at midnight belongs to the day it covered');
  assert.deepEqual([skew.series_id, skew.units.prices, skew.rows[1].available_at, skew.data.revision.behavior], ['rate:thalex:BTC_SKEW_25D_1M:1d', 'percentage points of implied volatility', at(9, 0), 'unknown']);
  assert.deepEqual((await desk.getSeries({ asset: 'BTC_SKEW_25D_3M', days: 400 })).rows.map(r => r.close), [-3], 'the 90-day tenor is its own series');
  assert.deepEqual(asked.map(a => a.delta), [25, 25]);
  await desk.getSeries({ asset: 'BTC_SKEW_15D_1M', days: 400 });
  assert.equal(asked.at(-1).delta, 15);
  const { desk: bare } = deskWith(t, {});
  await assert.rejects(bare.getSeries({ asset: 'BTC_SKEW_25D_1M' }), /read from thalex, which this desk was started without/);
});

test('funding and the 3-month basis are named daily series built from venue history', async t => {
  const at = (d, h = 0) => utc(2026, 11, d, h), fundingAsked = [], deribitAsked = [];
  // Deribit's daily bars open at 08:00 UTC, so the bar of the 14th closes at 08:00 on the 15th.
  const perp = [14, 15, 16, 17].map(d => ({ time: at(d, 8), close: 100 })), futures = { 'BTC-25DEC26': [14, 15, 16, 17].map(d => ({ time: at(d, 8), close: 101 })), 'BTC-26MAR27': [16, 17].map(d => ({ time: at(d, 8), close: 103 })) };
  const { desk } = deskWith(t, {
    funding: async a => { fundingAsked.push(a); return { source: 'Binance USD-M futures public funding history', observed_at: at(18, 19), history: [{ time: at(16, 0), rate: 0.0001 }, { time: at(16, 8), rate: 0.0002 }, { time: at(16, 16), rate: -0.00005 }, { time: at(17, 0), rate: 0.0001 }, { time: at(18, 0), rate: 0.0009 }] }; },
    deribit: async a => { deribitAsked.push(a.instrument); return { rows: a.instrument === 'BTC-PERPETUAL' ? perp : (futures[a.instrument] ?? []).filter(x => x.time >= a.from && x.time <= a.to) }; } });
  const funding = await desk.getSeries({ asset: 'BTC_FUNDING_BINANCE', days: 400 });
  assert.deepEqual(fundingAsked, [{ venue: 'binance', symbol: 'BTC', days: 400, maxDays: 3650 }]);
  assert.deepEqual(funding.rows.map(r => [r.time, r.close, r.available_at]), [[at(16), 0.025, at(17)], [at(17), 0.01, at(18)]], 'the day\'s payments summed, in percent; the day still running is left out');
  assert.deepEqual([funding.series_id, funding.units.prices], ['rate:funding:BTC_FUNDING_BINANCE:1d', 'percent per day']);
  await desk.getSeries({ asset: 'BTC_FUNDING_BYBIT' });
  assert.equal(fundingAsked.at(-1).venue, 'bybit');
  const basis = await desk.getSeries({ asset: 'BTC_BASIS_3M', days: 400 });
  assert.deepEqual(deribitAsked, ['BTC-PERPETUAL', 'BTC-25DEC26', 'BTC-26MAR27', 'BTC-25JUN27', 'BTC-24SEP27'], 'the perpetual, then each quarterly that could be alive in the span: last Fridays');
  const days = (expiry, d) => (expiry - at(d + 1, 8)) / DAY, annual = (f, n) => (f / 100 - 1) * 365 / n * 100, dec = utc(2026, 12, 25, 8), mar = utc(2027, 3, 26, 8);
  const blended = d => { const a = annual(101, days(dec, d)), b = annual(103, days(mar, d)); return a + (b - a) * (90 - days(dec, d)) / (days(mar, d) - days(dec, d)); };
  assert.deepEqual(basis.rows.map(r => r.time), [at(15), at(16), at(17), at(18)], 'each value is dated on the UTC day its bar closes, never the day it opened');
  assert.ok(Number.isInteger(days(dec, 14)) && days(dec, 14) === 40, 'a close at 08:00 is a whole number of days from an 08:00 expiry');
  for (const [i, want] of [[0, annual(101, days(dec, 14))], [1, annual(101, days(dec, 15))], [2, blended(16)], [3, blended(17)]]) assert.ok(Math.abs(basis.rows[i].close - want) < 1e-3, `day ${i}: ${basis.rows[i].close} is not ${want}`);
  assert.ok(basis.rows[0].close > 9 && basis.rows[2].close < basis.rows[0].close, 'one future alone while it has 30 to 200 days left; read at 90 days once a later one trades');
  assert.deepEqual([basis.series_id, basis.units.prices], ['rate:deribit:BTC_BASIS_3M:1d', 'percent per year']);
});

test('ETF balances, open interest and the gold proxy are named series, each stamped by how its source publishes', async t => {
  const at = (d, h = 0) => utc(2026, 11, d, h), asked = [];
  const { desk } = deskWith(t, {
    bgeometrics: async a => { asked.push(['bgeometrics', a.series]); return { source: 'bitcoin-data.com (BGeometrics)', venue: 'bgeometrics', interval: '1d', unit: a.series === 'etf_btc_total' ? 'BTC' : 'USD', rows: [{ time: at(12), close: 639000 }, { time: at(13), close: 639500 }, { time: at(16), close: 639694.5 }] }; },
    bybit: async a => { asked.push(['bybit', a.category]); return { source: 'Bybit public open interest', venue: 'bybit', interval: '1d', unit: a.category === 'linear' ? 'BTC' : 'USD', rows: [{ time: at(16), close: 70000 }, { time: at(17), close: 70992.349 }] }; },
    binance: async a => { asked.push(['binance', a.symbol]); return { symbol: 'PAXGUSDT', source: 'Binance', rows: [{ time: at(16), open: 3700, high: 3740, low: 3690, close: 3730, volume: 5 }, { time: at(17), open: 3730, high: 3750, low: 3720, close: 3725, volume: 4 }] }; } });
  const etf = await desk.getSeries({ asset: 'BTC_ETF_BALANCE', days: 400 });
  assert.deepEqual([etf.series_id, etf.units.prices], ['rate:bgeometrics:BTC_ETF_BALANCE:1d', 'BTC']);
  assert.deepEqual(etf.rows.map(r => [r.time, r.available_at]), [[at(12), at(16)], [at(13), at(17)], [at(16), at(18, 19)]], 'a day counts three days after it ends; a newer day that the read already holds counts from the read');
  const oi = await desk.getSeries({ asset: 'BTC_OI_FUTURES', days: 400 });
  assert.deepEqual([oi.series_id, oi.units.prices, oi.rows.map(r => r.available_at)], ['rate:bgeometrics:BTC_OI_FUTURES:1d', 'USD', [at(15), at(16), at(18, 19)]], 'two days after the day ends, or the read when that is sooner');
  const linear = await desk.getSeries({ asset: 'BTC_OI_BYBIT_LINEAR', days: 400 }), inverse = await desk.getSeries({ asset: 'BTC_OI_BYBIT_INVERSE', days: 400 });
  assert.deepEqual([linear.series_id, linear.units.prices, inverse.units.prices, linear.rows.at(-1).close], ['rate:bybit:BTC_OI_BYBIT_LINEAR:1d', 'BTC', 'USD', 70992.349]);
  const gold = await desk.getSeries({ asset: 'paxg', days: 400 });
  assert.deepEqual([gold.series_id, gold.series_kind, gold.rows.at(-1).close], ['crypto:binance:PAXGUSDT:1d', 'crypto', 3725]);
  assert.deepEqual(asked, [['bgeometrics', 'etf_btc_total'], ['bgeometrics', 'open_interest_futures'], ['bybit', 'linear'], ['bybit', 'inverse'], ['binance', 'PAXG']]);
  await assert.rejects(desk.getSeries({ asset: 'XAUUSD' }), /GOLD_PAXG is a gold-backed token/, 'asking for spot gold names the proxy');
});

test('a series rebuilt at a request a day is shown live for a few weeks and studied from its stored copy, topped up', async t => {
  let clock = NOW; const calls = [], today = () => Math.floor(clock / 1000 / DAY) * DAY;
  const reader = async a => { calls.push([a.days, a.limit]); return { source: 'Deribit public option trades, rebuilt here', rows: Array.from({ length: a.days }, (_, i) => ({ time: today() - (a.days - i) * DAY, trades: 1000, skew: i % 10 === 3 ? { 25: { skew: -4 } } : { 10: { skew: -8 - (i % 3) }, 25: { skew: -4 } } })) }; };
  const { desk, jobs } = deskWith(t, { deribit_skew: reader }, { now: () => clock });
  const live = await desk.getSeries({ asset: 'BTC_SKEW_DERIBIT_10D_1M', days: 400 });
  assert.deepEqual(calls, [[45, 45]], 'a live read asks for 45 days and may not wait for more');
  assert.deepEqual([live.series_id, live.units.prices, live.rows.length, live.rows.at(-1).time], ['rate:deribit_skew:BTC_SKEW_DERIBIT_10D_1M:1d', 'percentage points of implied volatility', 40, today() - DAY], 'a day with no trades around that delta is left out');
  assert.match(live.note, /backfill_series stores the history/);
  await assert.rejects(desk.load({ asset: 'BTC_SKEW_DERIBIT_10D_1M', days: 1825 }), /no stored history yet[\s\S]*backfill_series \(asset BTC_SKEW_DERIBIT_10D_1M/, 'a study is told how to get the history instead of rebuilding years in a turn');
  await jobs.settled(desk.backfill({ asset: 'BTC_SKEW_DERIBIT_10D_1M', days: 300 }).job.id);
  assert.deepEqual(calls.slice(1), [[2, 45], [300, null]], 'the backfill is prepared to wait');
  const before = calls.length, stored = await desk.load({ asset: 'BTC_SKEW_DERIBIT_10D_1M', days: 1825 });
  assert.deepEqual([stored.stored, stored.series_id, stored.rows.length, calls.length], [true, 'rate:deribit_skew:BTC_SKEW_DERIBIT_10D_1M:1d', 270, before], 'read from the store, with nothing new to fetch');
  assert.equal(stored.rows.at(-1).available_at, today(), 'a day counts from its end');
  clock += 3 * DAY * 1000;
  const later = await desk.load({ asset: 'BTC_SKEW_DERIBIT_10D_1M' });
  assert.deepEqual(calls.at(-1), [5, null], 'three complete days later the study reads those days (and two of overlap) and stores them');
  assert.ok(later.rows.length > stored.rows.length && later.rows.at(-1).time === today() - DAY);
  const { desk: down } = deskWith(t, { deribit_skew: async () => { throw new Error('Deribit is rate limiting this client'); } });
  await assert.rejects(down.getSeries({ asset: 'BTC_SKEW_DERIBIT_5D_1M' }), /rate limiting/);
});
