// The series catalog (2026-11-18): every series the desk can read by name, with what a study needs to know about it:
// units, how its values are published (series/point-in-time.mjs applies the rule) and whether the provider restates
// past values. A named series resolves here before any guess, so a registered FRED id is read from FRED and never
// falls through to Yahoo. Readers are passed in; nothing here imports a source.
//
// Each publication rule and revision statement says where it comes from:
//   reported  a provider page says it (the url is given)
//   measured  seen in a read on the date given, with no provider statement behind it
//   assumed   a working assumption, chosen to be late rather than early
// Seconds added as a margin on top of a reported time are part of the rule, not a provider figure.

const CRYPTO = new Set(['BTC', 'ETH', 'SOL', 'XRP', 'DOGE', 'ADA', 'AVAX', 'LINK', 'LTC', 'BCH', 'DOT', 'SUI', 'HYPE', 'TRX', 'ATOM', 'NEAR', 'UNI', 'AAVE']);
const HOUR = 3600;

const BAR = { rule: 'period_end', lag_seconds: 0, basis: 'assumed', statement: 'A bar is public when its period closes; a daily bar counts from the end of its UTC day, which is at or after the session close.' };
const SAME_DAY = (basis, statement) => ({ rule: 'period_end', lag_seconds: 0, basis, statement });
const H15 = { rule: 'next_observation', utc_seconds: 22 * HOUR, basis: 'reported', url: 'https://www.federalreserve.gov/releases/h15/default.htm',
  statement: 'The Federal Reserve posts the H.15 release Monday to Friday at 4:15 pm Eastern with the previous business day; FRED carried 17 Nov 2026 on 18 Nov. Counted from 22:00 UTC on the next observation date.' };
const FRED_REVISED = { behavior: 'revised', basis: 'reported', url: 'https://fred.stlouisfed.org', statement: 'FRED series pages say "All data are subject to revision"; the keyless download returns today\'s values only.' };
const FINAL_ASSUMED = { behavior: 'final', basis: 'assumed', statement: 'Treated as final once published; no revision policy from the provider was read.' };
const UNKNOWN_REVISION = { behavior: 'unknown', basis: 'assumed', statement: 'The provider does not say whether it restates past values.' };
const ADJUSTED = { behavior: 'adjusted', basis: 'assumed', statement: 'Yahoo restates past closes for splits, and a futures symbol is whichever contract is in front, so past values are as restated today.' };
const BITVIEW = {
  publication: { rule: 'period_end', lag_seconds: 2 * HOUR, basis: 'reported', url: 'https://github.com/bitcoinresearchkit/mono/blob/main/docs/CHANGELOG.md', statement: 'Bitview dates are UTC days and a day is final once it is below a six-block reorg window; two hours after the UTC day ends is the margin used here.' },
  revision: { behavior: 'revised', basis: 'reported', url: 'https://github.com/bitcoinresearchkit/mono/blob/main/docs/CHANGELOG.md', statement: 'The Bitcoin Research Kit recomputes history after a reorg and on software upgrades (v0.13.0 corrected early prices).' },
};

/** What is known about a source's series when the catalog has no entry for the symbol. */
const SOURCES = {
  coinbase: { observation: 'bar', publication: BAR, revision: FINAL_ASSUMED },
  binance: { observation: 'bar', publication: BAR, revision: FINAL_ASSUMED },
  hyperliquid: { observation: 'bar', publication: BAR, revision: FINAL_ASSUMED },
  yahoo: { observation: 'bar', publication: BAR, revision: ADJUSTED },
  ecb: { observation: 'point', publication: SAME_DAY('assumed', 'One ECB reference fixing a business day; counted from the end of that UTC day.'), revision: FINAL_ASSUMED },
  fred: { observation: 'point', publication: { rule: 'next_observation', utc_seconds: 24 * HOUR, basis: 'assumed', statement: 'No publication time is recorded for this FRED id; a value counts from the end of the next observation date.' }, revision: FRED_REVISED },
};

const fred = (id, name, units, more = {}) => ({ kind: 'rate', source: 'fred', symbol: id, name, units, observation: 'point', publication: H15, revision: FRED_REVISED, read: (r, a) => r.fred({ id, days: a.days }), ...more });
const yahoo = (symbol, name, units, more = {}) => ({ kind: 'equity', source: 'yahoo', symbol, name, units, observation: 'bar', publication: BAR, revision: ADJUSTED, read: (r, a) => r.yahoo({ symbol, interval: a.interval, days: a.days }), ...more });
const bund = (id, name) => ({ kind: 'rate', source: 'bundesbank', symbol: id, name, units: 'percent per annum', observation: 'point', revision: UNKNOWN_REVISION,
  publication: SAME_DAY('measured', 'The Bundesbank file read on 18 Nov 2026 at 19:00 UTC held that day\'s value ("last update 12:31:26"); no publication time is stated. Counted from the end of the UTC day.'),
  read: (r, a) => r.bundesbank({ id, days: a.days }) });

/** DE10Y minus DE2Y on the dates both have a value. */
async function bundSpread(r, a) {
  const [long, short] = await Promise.all([r.bundesbank({ id: 'DE10Y', days: a.days }), r.bundesbank({ id: 'DE2Y', days: a.days })]), two = new Map(short.rows.map(row => [row.time, row.close]));
  return { ...long, symbol: 'DE10Y2Y', name: 'Germany: 10-year minus two-year yield', unit: 'percentage points', payload_sha256: null,
    rows: long.rows.filter(row => two.has(row.time)).map(row => ({ time: row.time, close: Math.round((row.close - two.get(row.time)) * 1e4) / 1e4 })),
    note: 'Derived here: the Bundesbank 10-year yield minus its two-year yield on each date both have a value.' };
}

// Bitview's age bands at and beyond five years, and the two more that reach back to three.
const FIVE_PLUS = ['5y_to_6y', '6y_to_7y', '7y_to_8y', '8y_to_10y', '10y_to_12y', '12y_to_15y', 'over_15y'];
const OLDER_THAN = { 3: ['3y_to_4y', '4y_to_5y', ...FIVE_PLUS], 5: FIVE_PLUS };
const day = date => Date.parse(`${date}T00:00:00Z`) / 1000;
const bitviewHead = (symbol, name, unit, note) => ({ kind: 'price_series', source: 'Bitview (Bitcoin Research Kit)', venue: 'bitview', symbol, name, interval: '1d', unit, note });

/** Supply in outputs that last moved at least `years` ago, as a share of circulating supply: a sum of age bands. */
async function oldSupply(r, a, years) {
  const parts = OLDER_THAN[years].map(band => `age_${band}_supply`), got = await r.bitview([...parts, 'circulating_supply'], a.days), rows = [];
  for (const g of got) {
    const held = parts.map(p => g.values[p]), all = g.values.circulating_supply;
    if (held.every(Number.isFinite) && all > 0) rows.push({ time: day(g.date), close: Math.round(held.reduce((s, v) => s + v, 0) / all * 1e6) / 1e4 });
  }
  return { ...bitviewHead(`BTC_SUPPLY_${years}Y_PLUS`, `Bitcoin supply last active ${years}+ years ago`, 'percent of circulating supply', `Derived here: the sum of Bitview's age bands from ${years} years up (${parts.length} bands) divided by circulating supply, per complete UTC day.`), rows };
}

/** Standard deviation of the last 365 daily log returns of Bitview's close, annualized with the square root of 365. */
async function realizedVol(r, a) {
  const window = 365, got = (await r.bitview(['price_close'], a.days + window + 1)).filter(g => g.values.price_close > 0), ret = got.map((g, i) => (i ? Math.log(g.values.price_close / got[i - 1].values.price_close) : null)), rows = [];
  let sum = 0, squares = 0;
  for (let i = 1; i < got.length; i += 1) {
    sum += ret[i]; squares += ret[i] ** 2;
    if (i > window) { sum -= ret[i - window]; squares -= ret[i - window] ** 2; }
    if (i >= window) rows.push({ time: day(got[i].date), close: Math.round(Math.sqrt(Math.max(0, (squares - sum ** 2 / window) / (window - 1)) * 365) * 1e6) / 1e4 });
  }
  return { ...bitviewHead('BTC_RVOL_1Y', 'Bitcoin one-year realized volatility', 'percent, annualized', 'Derived here: the sample standard deviation of the last 365 daily log returns of Bitview\'s closing price, times the square root of 365. Each value uses only days up to its own.'), rows: rows.slice(-a.days) };
}
const bitview = (symbol, name, units, read) => ({ kind: 'rate', source: 'bitview', symbol, name, units, observation: 'point', ...BITVIEW, read });

/** Delta cap: realized cap minus the mean of market cap over every day so far, so each value uses the whole history up to its day. */
async function deltaCap(r, a) {
  const got = (await r.bitview(['market_cap', 'realized_cap'], 7000)).filter(g => g.values.market_cap > 0 && g.values.realized_cap > 0), rows = [];
  let sum = 0;
  got.forEach((g, i) => { sum += g.values.market_cap; rows.push({ time: day(g.date), close: Math.round(g.values.realized_cap - sum / (i + 1)) }); });
  return { ...bitviewHead('BTC_DELTA_CAP', 'Bitcoin delta cap', 'USD', 'Derived here: realized cap minus average cap, where average cap is the mean of Bitview\'s daily market cap from its first priced day (2010-08-16) to the day of the value.'), rows: rows.slice(-a.days) };
}

/** One Bitview daily series under a catalog name. Bitview is daily only, so another interval is refused rather than mislabelled. */
const bitviewOne = (symbol, series, name, units, words) => bitview(symbol, name, units, async (r, a) => {
  if (a.interval && a.interval !== '1d') throw new Error(`${symbol} is a daily series; ${a.interval} bars are not available for it`);
  return { ...bitviewHead(symbol, name, units, `Bitview's ${series}${words ? ` (${words})` : ''}, one value per complete UTC day.`), rows: (await r.bitview([series], a.days)).filter(g => Number.isFinite(g.values[series])).map(g => ({ time: day(g.date), close: g.values[series] })) };
});
/** Price over the median realized price: MVRV with the median cost basis in place of the mean. */
async function medianMvrv(r, a) {
  const got = await r.bitview(['price', 'median_realized_price'], a.days);
  return { ...bitviewHead('BTC_MVRV_MEDIAN', 'Bitcoin MVRV on the median realized price', 'ratio', 'Derived here: Bitview\'s price divided by its median realized price, per complete UTC day.'),
    rows: got.filter(g => Number.isFinite(g.values.price) && g.values.median_realized_price > 0).map(g => ({ time: day(g.date), close: Math.round(g.values.price / g.values.median_realized_price * 1e6) / 1e6 })) };
}
/** MVRV Z-score: market cap minus realized cap, over the standard deviation of market cap from the first priced day to the day of the value (the formula of the Bitview reader's mvrv_z recipe). */
async function mvrvZ(r, a) {
  const got = (await r.bitview(['market_cap', 'realized_cap'], 7000)).filter(g => Number.isFinite(g.values.market_cap) && Number.isFinite(g.values.realized_cap)), rows = [];
  let n = 0, mean = 0, m2 = 0;
  for (const g of got) {
    const x = g.values.market_cap, d = x - mean;
    n += 1; mean += d / n; m2 += d * (x - mean);
    if (n >= 30 && m2 > 0) rows.push({ time: day(g.date), close: Math.round((x - g.values.realized_cap) / Math.sqrt(m2 / n) * 1e6) / 1e6 });
  }
  return { ...bitviewHead('BTC_MVRV_Z', 'Bitcoin MVRV Z-score', 'standard deviations', 'Derived here: market cap minus realized cap, divided by the standard deviation of Bitview\'s daily market cap from its first priced day to the day of the value, so each value uses only days up to its own.'), rows: rows.slice(-a.days) };
}

const isoDay = t => new Date(t * 1000).toISOString().slice(0, 10);
/** What a Thalex skew read says about the days rebuilt after the published file, or why none were. */
const rebuiltNote = got => (got.rebuilt_from ? ` Days from ${isoDay(got.rebuilt_from - 1)} to ${isoDay(got.rebuilt_through - 1)} are not in the file and are rebuilt here from Thalex's hourly option marks: each listed option is placed on its expiry's smile by the Black-76 delta of its own closing mark IV, with the BTCUSD index standing in for the expiry's forward (the historical API gives no forward), the smile is read at the delta between strikes (never beyond them) and the tenor between the expiries on either side in total variance, at the day's last full hour (today's latest). So they can differ from what Thalex later publishes for those days.`
  : got.rebuild_error ? ` The days after the file could not be rebuilt from Thalex's option marks (${got.rebuild_error}).` : '');
/** Call IV minus put IV at one delta and tenor, from Thalex's published history and, after it, rebuilt from Thalex's hourly option marks: the last reading of each UTC day. */
function thalexSkew(delta, tenor, label) {
  const symbol = `BTC_SKEW_${delta}D_${label}`, name = `Bitcoin ${delta}-delta skew at ${tenor} days: call IV minus put IV (Thalex)`, units = 'percentage points of implied volatility';
  // Thalex publishes this file days late (on 2026-11-21 it ran to 2026-11-08); the reader rebuilds the days after it from
  // Thalex's own hourly marks. If that rebuild fails the rows stop at the file, and a 30-day series names the current
  // Deribit one rebuilt from trades, which a read of a stale file points to; the 90-day tenor has no such sibling.
  const fresher = tenor === 30 ? `BTC_SKEW_DERIBIT_${delta}D_1M` : null;
  return { kind: 'rate', source: 'thalex', symbol, name, units, observation: 'point', revision: UNKNOWN_REVISION, derived: 'call IV minus put IV, the last reading of each UTC day', fresher,
    publication: SAME_DAY('assumed', 'An implied volatility is observable in the market when its hourly bar closes; counted from the end of its UTC day. Thalex publishes the history file later; the days after it are rebuilt here from Thalex\'s hourly option marks.'),
    read: async (r, a) => {
      const got = await r.thalex({ underlying: 'BTC', delta }), last = new Map();
      // A bar that closes at midnight belongs to the day it covered.
      for (const x of got.rows) if (x.tenor_days === tenor) last.set(Math.floor((x.time - 1) / 86400) * 86400, Math.round((x.call_iv - x.put_iv) * 1e6) / 1e4);
      return { kind: 'price_series', source: got.source, venue: 'thalex', symbol, name, interval: '1d', unit: units, rows: [...last].sort((x, y) => x[0] - y[0]).map(([time, close]) => ({ time, close })).slice(-a.days),
        note: `Derived here: ${delta}-delta call IV minus put IV at the ${tenor}-day tenor, the last reading of each UTC day. Thalex publishes deltas 15, 25 and 35 only, and the file ${got.source_through ? `ran to ${isoDay(got.source_through)} when read` : 'does not say how far it runs'}.${rebuiltNote(got)}` };
    } };
}

/** Call IV minus put IV at one delta and 30 days, rebuilt from Deribit's closing option trades. A live read holds a few weeks; the history is stored by a backfill. */
function deribitSkew(delta) {
  const symbol = `BTC_SKEW_DERIBIT_${delta}D_1M`, name = `Bitcoin ${delta}-delta skew at 30 days: call IV minus put IV (Deribit, rebuilt from trades)`, units = 'percentage points of implied volatility', LIVE_DAYS = 45;
  return { kind: 'rate', source: 'deribit_skew', symbol, name, units, observation: 'point', revision: FINAL_ASSUMED, stored_history: true, derived: 'each UTC day\'s closing option trades placed on their smiles by Black-76 delta, read at the delta and at 30 days',
    publication: SAME_DAY('assumed', 'A day\'s value uses trades up to the end of that UTC day and counts from then.'),
    read: async (r, a) => {
      const got = await r.deribit_skew({ days: a.patient ? a.days : Math.min(a.days, LIVE_DAYS), limit: a.patient ? null : LIVE_DAYS });
      return { kind: 'price_series', source: got.source, venue: 'deribit_skew', symbol, name, interval: '1d', unit: units, rows: got.rows.filter(x => x.skew[delta]).map(x => ({ time: x.time, close: x.skew[delta].skew })),
        note: `Derived here from Deribit's public option trades: the last trades of each UTC day (up to 2,000) are placed on their expiry's smile by the Black-76 delta their own implied volatility gives, the smile is read at ${delta} delta between traded contracts (never beyond them), and 30 days is read between the expiries on either side in total variance. A day with no trades around that delta is left out, which is common before 2021. It costs about a request a day, so a live read holds the last ${LIVE_DAYS} days; backfill_series stores the history from 2019 and studies then read the stored copy.` };
    } };
}

// The US spot bitcoin ETFs summed for volume. A fund that listed later joins from its first day; a new fund has to be added here.
const ETF_FUNDS = ['IBIT', 'FBTC', 'ARKB', 'BITB', 'GBTC', 'BTC', 'HODL', 'BRRR', 'EZBC', 'BTCO', 'BTCW'];
// The day the spot ETFs listed. GBTC traded for years before it as a trust, and that trading is not ETF volume.
const ETF_LISTED = day('2024-01-11');
/** Dollar volume of the listed funds, summed per UTC date: shares traded times the close. Any fund failing fails the read, so the total is never short without saying so. */
async function etfVolume(r, a) {
  const funds = await Promise.all(ETF_FUNDS.map(symbol => r.yahoo({ symbol, interval: '1d', days: a.days }))), total = new Map();
  for (const fund of funds) for (const x of fund.rows) if (Number.isFinite(x.volume) && Number.isFinite(x.close)) { const t = Math.floor(x.time / 86400) * 86400; if (t >= ETF_LISTED) total.set(t, (total.get(t) ?? 0) + x.volume * x.close); }
  return { kind: 'price_series', source: 'Yahoo Finance chart (unofficial public endpoint), summed here', venue: 'yahoo', symbol: 'BTC_ETF_VOLUME', name: 'US spot bitcoin ETF dollar volume', interval: '1d', unit: 'USD traded per day',
    rows: [...total].sort((x, y) => x[0] - y[0]).map(([time, close]) => ({ time, close: Math.round(close) })), note: `Derived here: shares traded times the close, summed over ${ETF_FUNDS.join(', ')}. From 2024-01-11, the day the spot ETFs listed. Secondary-market trading only, not creations or redemptions.` };
}
/** Chaikin accumulation/distribution line: the running sum of ((close - low) - (high - close)) / (high - low) x volume. Its level depends on the first bar read; its changes do not. */
async function adLine(r, a) {
  const got = await r.coinbase({ product: 'BTC-USD', interval: '1d', days: a.days }), rows = [];
  let line = 0;
  for (const x of got.rows) { if ([x.high, x.low, x.close, x.volume].every(Number.isFinite) && x.high > x.low) line += ((x.close - x.low) - (x.high - x.close)) / (x.high - x.low) * x.volume; rows.push({ time: x.time, close: Math.round(line * 100) / 100 }); }
  return { ...got, symbol: 'BTC_AD_LINE', name: 'Bitcoin accumulation/distribution line (Coinbase BTC-USD)', unit: 'BTC, cumulative from the first bar read', rows,
    note: 'Derived here: the Chaikin accumulation/distribution line over Coinbase BTC-USD daily bars. The level depends on where the read starts, so compare changes (z-score, SMA difference, percentile), not levels.' };
}
const COINMETRICS = { observation: 'point',
  publication: { rule: 'period_end', lag_seconds: 4 * HOUR, basis: 'measured', url: 'https://community-api.coinmetrics.io', statement: 'The free tier stamped the 16 Nov 2026 values as published at 02:37 UTC on 17 Nov; four hours after the UTC day ends is the margin used here.' },
  revision: { behavior: 'revised', basis: 'measured', url: 'https://community-api.coinmetrics.io', statement: 'Exchange figures follow the addresses currently attributed to exchanges, so history is restated as labels change (the 2011 rows carried a 2026 status time); the point-in-time versions need a paid plan.' } };
const coinmetrics = (symbol, metric, name, units) => ({ kind: 'rate', source: 'coinmetrics', symbol, name, units, ...COINMETRICS, read: async (r, a) => {
  const got = await r.coinmetrics({ asset: 'btc', metrics: [metric], limit: Math.min(Math.max(a.days, 1), 5000) });
  return { kind: 'price_series', source: 'Coin Metrics Community API', venue: 'coinmetrics', symbol, name, interval: '1d', unit: units, rows: got.rows.map(x => ({ time: Math.floor(Date.parse(x.time) / 1000), close: x.values[metric] })).filter(x => Number.isFinite(x.close)).sort((x, y) => x.time - y.time),
    note: `Coin Metrics ${metric}, free tier: restated as exchange address labels change, so not what was known on the day. Community data is licensed for non-commercial use.` }; } });

/** The day's funding on one venue's Bitcoin perpetual: the sum of that UTC day's payments, in percent. Positive when longs paid shorts. */
const perpFunding = (symbol, venue, label) => { const name = `Bitcoin perpetual funding rate, ${label}`, units = 'percent per day';
  return { kind: 'rate', source: 'funding', symbol, name, units, observation: 'point', revision: FINAL_ASSUMED, derived: 'sum of the UTC day\'s funding payments',
    publication: SAME_DAY('assumed', 'A funding payment is public when it is made; a day\'s total counts from the end of its UTC day.'),
    read: async (r, a) => { const got = await r.funding({ venue, symbol: 'BTC', days: a.days, maxDays: 3650 }), total = new Map();
      for (const x of got.history) { const t = Math.floor(x.time / 86400) * 86400; total.set(t, (total.get(t) ?? 0) + x.rate * 100); }
      // The UTC day still running has not had all its payments, so it is left out.
      const today = Math.floor(got.observed_at / 86400) * 86400;
      return { kind: 'price_series', source: got.source, venue: 'funding', symbol, name, interval: '1d', unit: units, rows: [...total].filter(([t]) => t < today).sort((x, y) => x[0] - y[0]).map(([time, close]) => ({ time, close: Math.round(close * 1e6) / 1e6 })),
        note: `Derived here: the sum of each UTC day's realized funding payments on ${label}, in percent of position value. Positive when longs paid shorts. One venue, not a market-wide rate.` }; } };
};

// Deribit's quarterly futures expire at 08:00 UTC on the last Friday of March, June, September and December.
const MONTH = ['JAN', 'FEB', 'MAR', 'APR', 'MAY', 'JUN', 'JUL', 'AUG', 'SEP', 'OCT', 'NOV', 'DEC'];
function quarterlies(from, to) {
  const out = [];
  for (let year = new Date(from * 1000).getUTCFullYear(); year <= new Date(to * 1000).getUTCFullYear() + 1; year += 1) for (const month of [2, 5, 8, 11]) {
    const day = new Date(Date.UTC(year, month + 1, 0)); day.setUTCDate(day.getUTCDate() - (day.getUTCDay() + 2) % 7);
    const expiry = day.getTime() / 1000 + 8 * HOUR;
    if (expiry > from && expiry < to + 400 * 86400) out.push({ instrument: `BTC-${day.getUTCDate()}${MONTH[month]}${String(year).slice(2)}`, expiry });
  }
  return out;
}
/**
 * Annualized basis at a constant 90 days: each quarterly future's close over the perpetual's close of the same daily bar,
 * annualized by its days to expiry, then read at 90 days between the future just inside and the one just beyond.
 * Deribit's daily bar runs 08:00 to 08:00 UTC, so a value is dated on the UTC day its bar closes and never earlier.
 */
async function basis3m(r, a) {
  const perp = await r.deribit({ instrument: 'BTC-PERPETUAL', days: a.days }), spot = new Map(perp.rows.map(x => [x.time, x.close]));
  if (!spot.size) throw new Error('Deribit returned no perpetual closes for the basis');
  const first = Math.min(...spot.keys()), last = Math.max(...spot.keys()), curve = new Map();
  for (const q of quarterlies(first, last)) {
    const got = await r.deribit({ instrument: q.instrument, from: first, to: Math.min(q.expiry, last + 86400) });
    // After expiry Deribit repeats the last price, so a bar counts only while the future is alive at that day's close.
    for (const x of got.rows) { const close = x.time + 86400, s = spot.get(x.time); if (!s || close >= q.expiry) continue; const days = (q.expiry - close) / 86400, date = Math.floor(close / 86400) * 86400; if (days >= 7) (curve.get(date) ?? curve.set(date, []).get(date)).push({ days, rate: (x.close / s - 1) * 365 / days * 100 }); }
  }
  const rows = [];
  for (const [time, points] of [...curve].sort((x, y) => x[0] - y[0])) {
    const inside = points.filter(p => p.days <= 90).sort((x, y) => y.days - x.days)[0], beyond = points.filter(p => p.days > 90).sort((x, y) => x.days - y.days)[0];
    const value = inside && beyond ? inside.rate + (beyond.rate - inside.rate) * (90 - inside.days) / (beyond.days - inside.days) : beyond && beyond.days <= 200 ? beyond.rate : inside && inside.days >= 30 ? inside.rate : null;
    if (value !== null) rows.push({ time, close: Math.round(value * 1e4) / 1e4 });
  }
  return { kind: 'price_series', source: 'Deribit public chart data, combined here', venue: 'deribit', symbol: 'BTC_BASIS_3M', name: 'Bitcoin futures 3-month annualized basis (Deribit)', interval: '1d', unit: 'percent per year', rows,
    note: 'Derived here: each Deribit quarterly future\'s daily close over the perpetual\'s close, annualized by days to expiry (simple, 365 days), read at 90 days between the future just inside and the one just beyond; one future alone is used when it expires in 30 to 200 days. Deribit\'s daily bar closes at 08:00 UTC and each value is dated on the UTC day of that close. One venue; the perpetual stands in for spot.' };
}

const LATE = (days, seen) => ({ rule: 'period_end', lag_seconds: days * 86400, basis: 'measured', url: 'https://bitcoin-data.com', statement: `${seen} No publication time is stated; a value counts from ${days} days after its UTC day ends.` });
const bgeometrics = (symbol, series, name, units, publication, note) => ({ kind: 'rate', source: 'bgeometrics', symbol, name, units, observation: 'point', publication, revision: UNKNOWN_REVISION,
  read: async (r, a) => ({ ...(await r.bgeometrics({ series, days: a.days })), symbol, name, note }) });
const bybitOi = (symbol, category, name, units) => ({ kind: 'rate', source: 'bybit', symbol, name, units, observation: 'point', revision: FINAL_ASSUMED,
  publication: SAME_DAY('assumed', 'Bybit stamps each daily reading at 00:00 UTC; counted from the end of that UTC day, which is late by up to a day.'),
  read: async (r, a) => ({ ...(await r.bybit({ category, days: a.days })), symbol, name, note: `Bybit's open interest in its ${category === 'linear' ? 'USDT-margined BTCUSDT' : 'coin-margined BTCUSD'} perpetual, one reading a day. One venue, not the market.` }) });

/** Liquidations per UTC day from Coinalyze (2026-11-21): longs or shorts liquidated on the Binance, Bybit and OKX BTC perpetuals, in USD. Coinalyze has no Hyperliquid liquidations. */
const LIQ_VENUES = 'binance,bybit,okx';
const btcLiquidations = (symbol, side, name) => ({ kind: 'rate', source: 'coinalyze', symbol, name, units: 'USD per day', observation: 'point', revision: UNKNOWN_REVISION,
  publication: { rule: 'period_end', lag_seconds: HOUR, basis: 'assumed', url: 'https://api.coinalyze.net/v1/doc/', statement: 'Coinalyze states no publication delay for its daily bars; a day counts from one hour after its UTC day ends.' },
  read: async (r, a) => { const got = await r.coinalyze({ coin: 'BTC', venue: LIQ_VENUES, interval: 'daily', hours: Math.max(a.days, 1) * 24 }), today = Math.floor(got.observed_at / 86400) * 86400;
    if (got.covered === false) throw new Error(got.note);
    return { kind: 'price_series', source: 'Coinalyze', venue: 'coinalyze', symbol, name, interval: '1d', unit: 'USD', rows: (got.rows ?? []).filter(x => x.time < today && Number.isFinite(x[side])).map(x => ({ time: x.time, close: x[side] })),
      note: `${side === 'long_usd' ? 'Longs' : 'Shorts'} liquidated per UTC day on the BTC perpetuals of ${got.venue}, summed, in USD, from Coinalyze (at most two markets a venue, USDT-margined first); the day still running is left out. Not the whole market; Hyperliquid is not included (Coinalyze publishes no liquidations for it). Data: Coinalyze (coinalyze.net).` }; } });

const NO_SPOT = metal => `No free source of daily spot ${metal} history was found (2026-11-18: Yahoo has no spot symbol, LBMA and Stooq refuse automated reads). ${metal === 'gold' ? 'GOLD_FUT' : 'SILVER_FUT'} is the COMEX front-month future, which is not spot.${metal === 'gold' ? ' GOLD_PAXG is a gold-backed token that trades every day and tracks spot with a small basis.' : ''}`;
const MONTHLY = (observed, url) => ({ rule: 'period_end', lag_seconds: 31 * 86400, basis: 'assumed', url, statement: `Release dates vary by month and are not recorded here (${observed}); a value counts from 31 days after its month ends.` });

export const CATALOG = Object.freeze({
  DGS10: fred('DGS10', '10-year Treasury yield', 'percent per annum'),
  DGS2: fred('DGS2', '2-year Treasury yield', 'percent per annum'),
  DGS5: fred('DGS5', '5-year Treasury yield', 'percent per annum'),
  DGS30: fred('DGS30', '30-year Treasury yield', 'percent per annum'),
  DGS3MO: fred('DGS3MO', '3-month Treasury yield', 'percent per annum'),
  T10Y2Y: fred('T10Y2Y', '10-year minus 2-year Treasury yield', 'percentage points'),
  DFF: fred('DFF', 'Effective federal funds rate', 'percent per annum', { publication: { rule: 'next_weekday', utc_seconds: 22 * HOUR, basis: 'reported', url: 'https://www.newyorkfed.org/markets/reference-rates/additional-information-about-reference-rates',
    statement: 'The New York Fed publishes the rate for the prior business day at about 9:00 am Eastern; FRED carried 17 Nov 2026 on 18 Nov. Counted from 22:00 UTC on the next weekday; a US holiday can make that a day early.' } }),
  VIXCLS: fred('VIXCLS', 'CBOE VIX close', 'index points', { publication: { rule: 'next_observation', utc_seconds: 16 * HOUR, basis: 'measured', url: 'https://fred.stlouisfed.org/series/VIXCLS',
    statement: 'FRED\'s page showed the 17 Nov 2026 close as updated on 18 Nov at 8:38 am Central; no rule is stated. Counted from 16:00 UTC on the next observation date.' } }),
  DTWEXBGS: fred('DTWEXBGS', 'Broad trade-weighted US dollar index', 'index, January 2006 = 100', { publication: { rule: 'weekly_release', weekday: 1, utc_seconds: 22 * HOUR, basis: 'reported', url: 'https://www.federalreserve.gov/releases/h10/default.htm',
    statement: 'The weekly H.10 release comes out on Mondays at 4:15 pm Eastern with the previous week\'s daily values. Counted from 22:00 UTC on the Monday after the observation.' } }),
  DCOILWTICO: fred('DCOILWTICO', 'WTI crude oil spot price, Cushing', 'USD per barrel', { publication: { rule: 'next_observation', utc_seconds: 22 * HOUR, basis: 'measured', url: 'https://fred.stlouisfed.org/series/DCOILWTICO',
    statement: 'FRED\'s page showed the 17 Nov 2026 price as updated on 18 Nov at 12:18 pm Central; the EIA says spot prices are released daily and gives no time. Counted from 22:00 UTC on the next observation date.' } }),
  CPIAUCSL: fred('CPIAUCSL', 'CPI, all urban consumers, seasonally adjusted', 'index, 1982-1984 = 100', { frequency: 'monthly', publication: MONTHLY('October 2026 was on FRED on 10 Nov 2026', 'https://fred.stlouisfed.org/series/CPIAUCSL'),
    revision: { behavior: 'revised', basis: 'reported', url: 'https://www.bls.gov/cpi/seasonal-adjustment/home.htm', statement: 'The BLS recalculates five years of seasonally adjusted CPI each February; the keyless download returns today\'s values only.' } }),
  UNRATE: fred('UNRATE', 'Unemployment rate, seasonally adjusted', 'percent', { frequency: 'monthly', publication: MONTHLY('October 2026 was on FRED on 6 Nov 2026', 'https://fred.stlouisfed.org/series/UNRATE'),
    revision: { behavior: 'revised', basis: 'reported', url: 'https://www.bls.gov/cps/seasonal-adjustment-methodology.htm', statement: 'The BLS revises five years of seasonally adjusted estimates each January; the keyless download returns today\'s values only.' } }),
  DE10Y: bund('DE10Y', 'Germany: yield of the current 10-year Federal bond'),
  DE2Y: bund('DE2Y', 'Germany: yield of the current two-year Federal Treasury notes'),
  DE10Y2Y: { ...bund('DE10Y2Y', 'Germany: 10-year minus two-year yield'), units: 'percentage points', derived: 'DE10Y - DE2Y', read: bundSpread },
  SX5E: yahoo('^STOXX50E', 'EURO STOXX 50 price index', 'index points (EUR)'),
  V2TX: { kind: 'rate', source: 'stoxx', symbol: 'V2TX', name: 'VSTOXX (EURO STOXX 50 volatility index)', units: 'index points', observation: 'point', revision: UNKNOWN_REVISION,
    publication: SAME_DAY('measured', 'STOXX\'s history file read on 18 Nov 2026 at 19:00 UTC held that day\'s closing value; no update time is stated. Counted from the end of the UTC day.'), read: (r, a) => r.stoxx({ symbol: 'V2TX', days: a.days }) },
  WTI: yahoo('CL=F', 'WTI crude oil front-month future (NYMEX CL)', 'USD per barrel'),
  GOLD_FUT: yahoo('GC=F', 'Gold front-month future (COMEX GC), not spot', 'USD per troy ounce'),
  SILVER_FUT: yahoo('SI=F', 'Silver front-month future (COMEX SI), not spot', 'USD per troy ounce'),
  XAUUSD: { kind: 'fx', source: 'none', symbol: 'XAUUSD', name: 'Spot gold', unavailable: NO_SPOT('gold') },
  XAGUSD: { kind: 'fx', source: 'none', symbol: 'XAGUSD', name: 'Spot silver', unavailable: NO_SPOT('silver') },
  BTC_SUPPLY_3Y_PLUS: bitview('BTC_SUPPLY_3Y_PLUS', 'Bitcoin supply last active 3+ years ago', 'percent of circulating supply', (r, a) => oldSupply(r, a, 3)),
  BTC_SUPPLY_5Y_PLUS: bitview('BTC_SUPPLY_5Y_PLUS', 'Bitcoin supply last active 5+ years ago', 'percent of circulating supply', (r, a) => oldSupply(r, a, 5)),
  BTC_RVOL_1Y: bitview('BTC_RVOL_1Y', 'Bitcoin one-year realized volatility', 'percent, annualized', realizedVol),
  BTC_DELTA_CAP: bitview('BTC_DELTA_CAP', 'Bitcoin delta cap', 'USD', deltaCap),
  // A price, so its kind is crypto: the finder can trade it, over more years than the Coinbase reader returns.
  BTC_CLOSE: { ...bitviewOne('BTC_CLOSE', 'price_close', 'Bitcoin daily closing price, UTC days, from 2010', 'USD'), kind: 'crypto' },
  BTC_MARKET_CAP: bitviewOne('BTC_MARKET_CAP', 'market_cap', 'Bitcoin market capitalization', 'USD'),
  BTC_MVRV: bitviewOne('BTC_MVRV', 'mvrv', 'Bitcoin MVRV (market value over realized value)', 'ratio'),
  BTC_STH_MVRV: bitviewOne('BTC_STH_MVRV', 'sth_mvrv', 'Bitcoin short-term holder MVRV', 'ratio', 'its short-term holder cohort'),
  BTC_LTH_MVRV: bitviewOne('BTC_LTH_MVRV', 'lth_mvrv', 'Bitcoin long-term holder MVRV', 'ratio', 'its long-term holder cohort'),
  BTC_MVRV_MEDIAN: bitview('BTC_MVRV_MEDIAN', 'Bitcoin MVRV on the median realized price', 'ratio', medianMvrv),
  BTC_MVRV_Z: bitview('BTC_MVRV_Z', 'Bitcoin MVRV Z-score', 'standard deviations', mvrvZ),
  ...Object.fromEntries([5, 10, 15, 20, 25, 35].map(delta => [`BTC_SKEW_DERIBIT_${delta}D_1M`, deribitSkew(delta)])),
  BTC_SKEW_15D_1M: thalexSkew(15, 30, '1M'), BTC_SKEW_25D_1M: thalexSkew(25, 30, '1M'), BTC_SKEW_35D_1M: thalexSkew(35, 30, '1M'), BTC_SKEW_25D_3M: thalexSkew(25, 90, '3M'),
  BTC_ETF_VOLUME: { kind: 'rate', source: 'yahoo', symbol: 'BTC_ETF_VOLUME', name: 'US spot bitcoin ETF dollar volume', units: 'USD traded per day', observation: 'bar', publication: BAR, revision: UNKNOWN_REVISION, derived: `sum over ${ETF_FUNDS.length} funds of shares traded x close`, read: etfVolume },
  BTC_ETF_NET_FLOW: { kind: 'rate', source: 'tftc', symbol: 'BTC_ETF_NET_FLOW', name: 'US spot bitcoin ETF net flow', units: 'USD per day', observation: 'point',
    publication: { rule: 'next_weekday', utc_seconds: 14 * HOUR, basis: 'reported', url: 'https://www.tftc.io/bitcoin-etf-flows/methodology', statement: 'ETF flows are reported the business day after their session and the tracker syncs at 02:00 and 10:00 UTC; counted from 14:00 UTC on the next weekday. A US holiday can make that a day early.' },
    revision: { behavior: 'revised', basis: 'reported', url: 'https://www.tftc.io/bitcoin-etf-flows/methodology', statement: 'The tracker says the latest session can change and that it picks up revisions only for recent sessions.' }, read: (r, a) => r.tftc({ days: a.days }) },
  BTC_ETF_BALANCE: bgeometrics('BTC_ETF_BALANCE', 'etf_btc_total', 'BTC held by the US spot bitcoin ETFs', 'BTC', LATE(3, 'The file read on 19 Nov 2026 held 16 Nov as its newest day.'), 'One total across the US spot bitcoin ETFs from bitcoin-data.com, trading days only, from 2024-01-11; which funds it counts is not stated.'),
  BTC_OI_FUTURES: bgeometrics('BTC_OI_FUTURES', 'open_interest_futures', 'Bitcoin futures open interest, 14 venues', 'USD', LATE(2, 'The file read on 19 Nov 2026 held 17 Nov as its newest day.'), 'Total futures open interest in USD across the venues bitcoin-data.com lists (Binance, Bybit, OKX, Bitget, Deribit, BitMEX and eight more), from 2022-11-19.'),
  BTC_OI_BYBIT_LINEAR: bybitOi('BTC_OI_BYBIT_LINEAR', 'linear', 'Bitcoin open interest, Bybit USDT-margined perpetual', 'BTC'),
  BTC_OI_BYBIT_INVERSE: bybitOi('BTC_OI_BYBIT_INVERSE', 'inverse', 'Bitcoin open interest, Bybit coin-margined perpetual', 'USD'),
  GOLD_PAXG: { kind: 'crypto', source: 'binance', symbol: 'PAXGUSDT', name: 'Gold proxy: PAX Gold token (Binance PAXGUSDT), from 2020-08', units: 'USDT per token (one troy ounce of gold)', observation: 'bar', publication: BAR, revision: FINAL_ASSUMED,
    read: (r, a) => r.binance({ symbol: 'PAXG', interval: a.interval, days: a.days }) },
  BTC_BASIS_3M: { kind: 'rate', source: 'deribit', symbol: 'BTC_BASIS_3M', name: 'Bitcoin futures 3-month annualized basis (Deribit)', units: 'percent per year', observation: 'point', revision: FINAL_ASSUMED, derived: 'quarterly futures over the perpetual, annualized and read at 90 days',
    publication: SAME_DAY('measured', 'Deribit\'s daily bar closes at 08:00 UTC (read on 19 Nov 2026); a value is dated on the UTC day of that close and counted from the end of that day.'), read: basis3m },
  BTC_LIQ_LONG: btcLiquidations('BTC_LIQ_LONG', 'long_usd', 'Bitcoin longs liquidated per day, Binance + Bybit + OKX perpetuals'), BTC_LIQ_SHORT: btcLiquidations('BTC_LIQ_SHORT', 'short_usd', 'Bitcoin shorts liquidated per day, Binance + Bybit + OKX perpetuals'),
  BTC_FUNDING_BINANCE: perpFunding('BTC_FUNDING_BINANCE', 'binance', 'Binance BTCUSDT'), BTC_FUNDING_BYBIT: perpFunding('BTC_FUNDING_BYBIT', 'bybit', 'Bybit BTCUSDT'),
  BTC_EXCHANGE_INFLOW: coinmetrics('BTC_EXCHANGE_INFLOW', 'FlowInExNtv', 'Bitcoin sent to exchanges', 'BTC per day'),
  BTC_EXCHANGE_OUTFLOW: coinmetrics('BTC_EXCHANGE_OUTFLOW', 'FlowOutExNtv', 'Bitcoin withdrawn from exchanges', 'BTC per day'),
  BTC_EXCHANGE_BALANCE: coinmetrics('BTC_EXCHANGE_BALANCE', 'SplyExNtv', 'Bitcoin held on exchanges', 'BTC'),
  BTC_AD_LINE: { kind: 'rate', source: 'coinbase', symbol: 'BTC_AD_LINE', name: 'Bitcoin accumulation/distribution line (Coinbase BTC-USD)', units: 'BTC, cumulative from the first bar read', observation: 'bar', publication: BAR, revision: FINAL_ASSUMED, derived: 'Chaikin accumulation/distribution over daily bars', read: adLine },
});

// Other names people use for a catalog series, and the provider symbols themselves.
const ALIASES = { BUND10Y: 'DE10Y', GERMANY10Y: 'DE10Y', GDBR10: 'DE10Y', BUND2Y: 'DE2Y', SCHATZ2Y: 'DE2Y', GERMANY2Y: 'DE2Y', GDBR2: 'DE2Y', DE2S10S: 'DE10Y2Y', '^STOXX50E': 'SX5E', STOXX50E: 'SX5E', EUROSTOXX50: 'SX5E', ESTX50: 'SX5E',
  VSTOXX: 'V2TX', '^V2TX': 'V2TX', V2X: 'V2TX', 'CL=F': 'WTI', USOIL: 'WTI', MVRV: 'BTC_MVRV', 'STH-MVRV': 'BTC_STH_MVRV', 'LTH-MVRV': 'BTC_LTH_MVRV', 'MVRV-Z': 'BTC_MVRV_Z', MVRVZ: 'BTC_MVRV_Z', PAXG: 'GOLD_PAXG', PAXGUSDT: 'GOLD_PAXG', 'GC=F': 'GOLD_FUT', 'SI=F': 'SILVER_FUT', 'XAU/USD': 'XAUUSD', 'XAG/USD': 'XAGUSD' };
const key = asset => String(asset ?? '').trim().toUpperCase();
const BY_SOURCE = new Map(Object.values(CATALOG).map(entry => [`${entry.source}:${entry.symbol}`, entry]));

/** The catalog entry an asset name means, or null. A kind that contradicts the entry means the caller wants something else. */
export function lookup(asset, kind) {
  const name = key(asset), entry = CATALOG[name] ?? CATALOG[ALIASES[name]] ?? null;
  return entry && (!kind || kind === entry.kind) ? entry : null;
}

/** Which kind an asset name most likely is, when the caller did not say. A catalog or registered FRED id is never guessed as an equity. */
export function guessKind(asset, fredIds = []) {
  const a = key(asset), entry = lookup(a);
  if (entry) return entry.kind;
  if (fredIds.includes(a)) return 'rate';
  if (/^[A-Z]{3}[/-]?[A-Z]{3}$/.test(a) && !CRYPTO.has(a.slice(0, 3))) return 'fx';
  if (CRYPTO.has(a) || /^[A-Z0-9]{2,10}-USD[CT]?$/.test(a)) return 'crypto';
  return 'equity';
}

/** Units, publication and revision for a series the desk read: the catalog entry for the source's symbol, else the source's defaults. */
export function describe({ source, symbol, currency = null, unit = null }) {
  const entry = BY_SOURCE.get(`${source}:${symbol}`), base = entry ?? SOURCES[source] ?? { observation: 'bar', publication: BAR, revision: UNKNOWN_REVISION };
  return { units: entry?.units ?? unit ?? currency ?? 'provider units; see source', frequency: entry?.frequency ?? null, observation: base.observation, publication: base.publication, revision: base.revision, derived: entry?.derived ?? null };
}

/** Whether a study on this series is point-in-time, in one word and one sentence. `capturedFrom` is the first time a stored row was recorded as seen. */
export function pointInTime(meta, { capturedFrom = null } = {}) {
  const date = t => new Date(t * 1000).toISOString().slice(0, 10);
  switch (meta.revision.behavior) {
    case 'final': return { status: 'yes', note: 'Each value is used only from the time it was public, and the provider does not restate past values.' };
    case 'adjusted': return { status: 'timing_only', note: 'Each value is used only from the time it was public, but the provider restates past values, so they are as restated today.' };
    case 'revised': return capturedFrom
      ? { status: 'from_capture', note: `First-published values are kept for rows first stored from ${date(capturedFrom)}; older rows hold the values as published when they were stored.` }
      : { status: 'no', note: 'Timing rules are applied, but the provider revises past values and this read holds today\'s values, not what was first published.' };
    default: return { status: 'unknown', note: 'Each value is used only from the time it was public; whether the provider restates past values is not known.' };
  }
}

/** The catalog as a short list, for the model and the person. */
export const catalogList = () => Object.entries(CATALOG).map(([asset, e]) => ({ asset, name: e.name, kind: e.kind, units: e.units ?? null, ...(e.unavailable ? { unavailable: true } : { source: e.source }) }));

// Words people use for a series that its name does not hold, so the desk's search finds it.
const WORDS = { DE10Y: 'German Bund 10y government bond yield', DE2Y: 'German Schatz 2y 2-year government bond yield', DE10Y2Y: 'German Bund curve slope 10y 2y 2-year government bond yield spread', SX5E: 'Euro Stoxx 50 eurozone equity index level',
  V2TX: 'VSTOXX implied volatility index level', WTI: 'crude oil price barrel', GOLD_FUT: 'gold price ounce', SILVER_FUT: 'silver price ounce', XAUUSD: 'spot gold price XAU', XAGUSD: 'spot silver price XAG',
  BTC_DELTA_CAP: 'bitcoin on-chain realized cap minus average cap valuation', BTC_ETF_VOLUME: 'bitcoin spot ETF trading volume IBIT FBTC aggregate', BTC_ETF_NET_FLOW: 'bitcoin spot ETF net flows inflows outflows IBIT aggregate',
  BTC_EXCHANGE_INFLOW: 'bitcoin on-chain exchange inflow deposits', BTC_EXCHANGE_OUTFLOW: 'bitcoin on-chain exchange outflow withdrawals', BTC_EXCHANGE_BALANCE: 'bitcoin on-chain exchange balance reserve supply on exchanges', BTC_AD_LINE: 'bitcoin spot accumulation distribution line Chaikin volume',
  BTC_SUPPLY_3Y_PLUS: 'bitcoin on-chain dormant supply not moved 3 years hodl share', BTC_SUPPLY_5Y_PLUS: 'bitcoin on-chain dormant supply not moved 5 years hodl share', BTC_RVOL_1Y: 'bitcoin realised volatility 1y 365 day', BTC_CLOSE: 'bitcoin price long history ten years daily close backtest', BTC_MARKET_CAP: 'bitcoin market cap capitalization value',
  BTC_MVRV: 'bitcoin on-chain MVRV ratio valuation', BTC_STH_MVRV: 'bitcoin on-chain short-term holder STH MVRV cost basis', BTC_LTH_MVRV: 'bitcoin on-chain long-term holder LTH MVRV cost basis',
  BTC_MVRV_MEDIAN: 'bitcoin on-chain MVRV median realized price', BTC_MVRV_Z: 'bitcoin on-chain MVRV Z-score zscore valuation',
  BTC_BASIS_3M: 'bitcoin futures basis 3 month annualized premium contango term structure carry', BTC_ETF_BALANCE: 'bitcoin spot ETF balances holdings total BTC held IBIT', BTC_OI_FUTURES: 'bitcoin futures open interest OI aggregate all exchanges',
  BTC_OI_BYBIT_LINEAR: 'bitcoin perp open interest OI cash-margined stablecoin USDT Bybit', BTC_OI_BYBIT_INVERSE: 'bitcoin perp open interest OI crypto-margined coin-margined inverse Bybit', GOLD_PAXG: 'gold spot proxy XAU PAXG token price daily',
  BTC_LIQ_LONG: 'bitcoin long liquidations liquidated longs daily history Binance Bybit OKX', BTC_LIQ_SHORT: 'bitcoin short liquidations liquidated shorts squeeze daily history Binance Bybit OKX',
  BTC_FUNDING_BINANCE: 'bitcoin perp perpetual funding rate history Binance carry', BTC_FUNDING_BYBIT: 'bitcoin perp perpetual funding rate history Bybit carry',
  ...Object.fromEntries(['BTC_SKEW_15D_1M', 'BTC_SKEW_25D_1M', 'BTC_SKEW_35D_1M', 'BTC_SKEW_25D_3M'].map(k => [k, 'bitcoin options skew risk reversal call put implied volatility delta history'])),
  ...Object.fromEntries([5, 10, 15, 20, 25, 35].map(delta => [`BTC_SKEW_DERIBIT_${delta}D_1M`, `bitcoin options skew ${delta} delta call put C/P risk reversal implied volatility long history since 2019`])) };
/** One search entry per named series: what it is, the words people use for it, and the get_series call that reads it. */
export const catalogSearch = () => Object.entries(CATALOG).map(([asset, e]) => ({ type: 'series', id: asset, title: `${asset}: ${e.name}`,
  detail: e.unavailable ? e.unavailable : `Named series, latest value and history through get_series asset ${asset}; ${e.units}; ${WORDS[asset] ?? ''}`.trim(), action: { tool: 'get_series', args: { asset } } }));
