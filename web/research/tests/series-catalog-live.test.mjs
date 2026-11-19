// Live reads of every catalog series from its real source: shape, units and dates. Skipped unless
// RESEARCH_LIVE_SERIES=1, because it needs the network and the providers' goodwill:
//   RESEARCH_LIVE_SERIES=1 node --test web/research/tests/series-catalog-live.test.mjs
// It writes only to a temporary home. Each series is one test, so one provider being down fails one line.
import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createSeriesDesk } from '../series/series-desk.mjs';
import { CATALOG } from '../series/catalog.mjs';
import { createJobRunner } from '../core/job-runner.mjs';
import { createFred, FRED_NAMES } from '../sources/fred/fred.mjs';
import { createYahooChart } from '../sources/yahoo-chart/yahoo-chart.mjs';
import { createBundesbank } from '../sources/bundesbank/bundesbank.mjs';
import { createStoxx } from '../sources/stoxx/stoxx.mjs';
import { createBitview } from '../sources/bitview/bitview.mjs';
import { createCoinbase } from '../sources/coinbase/coinbase.mjs';
import { createMarketData } from '../sources/market-data/market-data.mjs';
import { createTftcEtfFlows } from '../sources/tftc-etf-flows/tftc-etf-flows.mjs';
import { createThalex } from '../sources/thalex/thalex.mjs';
import { createCexFunding } from '../sources/cex-funding/cex-funding.mjs';
import { createDeribit } from '../sources/deribit/deribit.mjs';
import { createBgeometrics } from '../sources/bgeometrics/bgeometrics.mjs';
import { createBinance } from '../sources/binance/binance.mjs';

const live = process.env.RESEARCH_LIVE_SERIES === '1', DAY = 86400;
// A plausible range for each series' latest value, wide enough to hold for years and narrow enough to catch a wrong unit.
const RANGE = { DGS10: [0, 20], DGS2: [-1, 20], DGS5: [-1, 20], DGS30: [0, 20], DGS3MO: [-1, 20], T10Y2Y: [-5, 5], DFF: [-1, 25], VIXCLS: [5, 150], DTWEXBGS: [50, 250], DCOILWTICO: [-50, 400], CPIAUCSL: [100, 1000], UNRATE: [0, 30],
  DE10Y: [-2, 15], DE2Y: [-2, 15], DE10Y2Y: [-5, 5], SX5E: [1000, 20000], V2TX: [5, 150], WTI: [-50, 400], GOLD_FUT: [300, 20000], SILVER_FUT: [3, 500], BTC_SUPPLY_3Y_PLUS: [5, 95], BTC_SUPPLY_5Y_PLUS: [5, 95], BTC_RVOL_1Y: [5, 300],
  BTC_DELTA_CAP: [1e10, 1e13], BTC_ETF_VOLUME: [1e7, 1e11], BTC_ETF_NET_FLOW: [-2e10, 2e10], BTC_EXCHANGE_INFLOW: [0, 1e6], BTC_EXCHANGE_OUTFLOW: [0, 1e6], BTC_EXCHANGE_BALANCE: [1e5, 5e6], BTC_AD_LINE: [-1e8, 1e8],
  BTC_CLOSE: [1000, 1e7], BTC_MARKET_CAP: [1e10, 1e14], BTC_MVRV: [0.3, 10], BTC_STH_MVRV: [0.3, 5], BTC_LTH_MVRV: [0.3, 50], BTC_MVRV_MEDIAN: [0.2, 20], BTC_MVRV_Z: [-3, 20], BTC_SKEW_15D_1M: [-60, 60], BTC_SKEW_25D_1M: [-60, 60], BTC_SKEW_35D_1M: [-60, 60], BTC_SKEW_25D_3M: [-60, 60], BTC_FUNDING_BINANCE: [-1, 1], BTC_FUNDING_BYBIT: [-1, 1], BTC_BASIS_3M: [-60, 150], BTC_ETF_BALANCE: [1e5, 5e6], BTC_OI_FUTURES: [1e9, 5e11], BTC_OI_BYBIT_LINEAR: [1e3, 1e6], BTC_OI_BYBIT_INVERSE: [1e7, 1e11], GOLD_PAXG: [500, 20000],
  ...Object.fromEntries([5, 10, 15, 20, 25, 35].map(delta => [`BTC_SKEW_DERIBIT_${delta}D_1M`, [-80, 80]])) };
// How old the newest value may be: daily series allow a long weekend, the weekly release two weeks, monthly ones three months.
const MAX_AGE_DAYS = { DTWEXBGS: 16, CPIAUCSL: 100, UNRATE: 100, BTC_SKEW_15D_1M: 45, BTC_SKEW_25D_1M: 45, BTC_SKEW_35D_1M: 45, BTC_SKEW_25D_3M: 45 };   // Thalex publishes its skew history file after the fact

const home = live ? mkdtempSync(join(tmpdir(), 'series-live-')) : null, jobs = live ? createJobRunner({ home }) : null;
const deribitReader = createDeribit();   // one instance, so the six skew series share each day's trades
const bgeometricsFiles = createBgeometrics();   // one instance for the run: the provider allows 10 keyless requests an hour
const fred = createFred(), yahoo = createYahooChart(), bundesbank = createBundesbank(), stoxx = createStoxx(), bitview = createBitview();
const desk = live ? createSeriesDesk({ home, jobs, fredIds: Object.keys(FRED_NAMES), readers: { fred: a => fred.series(a), yahoo: a => yahoo.chart(a), bundesbank: a => bundesbank.series(a), stoxx: a => stoxx.series(a), bitview: (names, days) => bitview.daily(names, days),
  thalex: a => createThalex().skewHistory(a), funding: a => createCexFunding().funding(a), deribit: a => deribitReader.dailyCloses(a), deribit_skew: a => deribitReader.optionSkew(a), bybit: a => createCexFunding().openInterest(a), bgeometrics: a => bgeometricsFiles.daily(a), binance: a => createBinance().klines(a), coinbase: a => createCoinbase().candles(a), coinmetrics: a => createMarketData().coinMetrics(a), tftc: a => createTftcEtfFlows().flows(a) } }) : null;
test.after(() => { if (live) { desk.close(); jobs.close(); rmSync(home, { recursive: true, force: true }); } });

for (const [asset, entry] of Object.entries(CATALOG)) {
  test(`${asset} reads live: rows in order, values in range, fresh, stamped`, { skip: !live || !!entry.unavailable }, async () => {
    const r = await desk.getSeries({ asset, days: 400 }), now = Math.floor(Date.now() / 1000), monthly = entry.frequency === 'monthly';
    assert.equal(r.series_kind, entry.kind);
    assert.ok(r.rows.length >= (monthly ? 10 : entry.stored_history ? 25 : 200), `${r.rows.length} rows in 400 days`);   // a live read of a stored-history series holds a few weeks
    assert.ok(r.rows.every((row, i) => Number.isFinite(row.close) && Number.isFinite(row.time) && (!i || row.time > r.rows[i - 1].time)), 'finite values, strictly increasing times');
    const last = r.rows.at(-1), [low, high] = RANGE[asset];
    assert.ok(last.close >= low && last.close <= high, `latest ${last.close} is outside ${low}..${high} for ${entry.units}`);
    assert.ok(now - last.time <= (MAX_AGE_DAYS[asset] ?? 6) * DAY, `latest row is ${Math.round((now - last.time) / DAY)} days old`);
    assert.ok(r.rows[0].time >= now - 402 * DAY, 'no rows older than the span asked for');
    assert.equal(r.units.prices, entry.units);
    assert.ok(r.rows.every((row, i) => row.available_at >= row.time && (!i || row.available_at >= r.rows[i - 1].available_at)), 'each value is public at or after its date, in order');
    assert.match(r.data.content_hash, /^[0-9a-f]{64}$/);
    console.log(`${asset}: ${r.rows.length} rows ${new Date(r.rows[0].time * 1000).toISOString().slice(0, 10)}..${new Date(last.time * 1000).toISOString().slice(0, 10)} last ${last.close} ${entry.units}; public ${new Date(last.available_at * 1000).toISOString().slice(0, 16)}Z; ${r.data.revision.behavior}; point-in-time ${r.data.point_in_time.status}; held back ${r.data.not_yet_public ?? 0}`);
  });
}
