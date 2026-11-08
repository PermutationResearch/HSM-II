// Desk extensions (2026-11-08): the research tools that keep state in the workspace home (background jobs, stored
// series, hypotheses, and later watches, ideas and memory), assembled once per server. The server adds `tools()` to
// each turn beside researchTools(); everything here writes under `home` only.
import { createJobRunner } from './job-runner.mjs';
import { createSeriesDesk } from './series-desk.mjs';
import { createSeriesResearch } from './series-research.mjs';
import { createCoinbase } from './coinbase.mjs';
import { createBinance } from './binance.mjs';
import { createFrankfurter } from './frankfurter.mjs';
import { createFred, FRED_NAMES } from './fred.mjs';
import { createYahooChart } from './yahoo-chart.mjs';
import { createHyperliquidCandles } from './hyperliquid-candles.mjs';

export function createDeskExtensions({ home, fetchImpl = fetch, now = () => Date.now() }) {
  const jobs = createJobRunner({ home, now });
  const coinbase = createCoinbase({ fetchImpl, now }), binance = createBinance({ fetchImpl, now }), ecb = createFrankfurter({ fetchImpl, now }), fred = createFred({ fetchImpl, now }), yahoo = createYahooChart({ fetchImpl, now }), hyperliquid = createHyperliquidCandles({ fetchImpl, now });
  const series = createSeriesDesk({ home, jobs, now, fredIds: Object.keys(FRED_NAMES),
    readers: { coinbase: a => coinbase.candles(a), binance: a => binance.klines(a), ecb: a => ecb.rates(a), fred: a => fred.series(a), yahoo: a => yahoo.chart(a), hyperliquid: a => hyperliquid(a) } });
  const research = createSeriesResearch({ load: a => series.load(a), db: series.db, now });
  return { jobs, series, research, tools: () => [...series.tools(), ...research.tools(), ...jobs.tools()], close: () => { series.close(); jobs.close(); } };
}
