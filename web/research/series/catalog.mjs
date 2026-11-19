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

const NO_SPOT = metal => `No free source of daily spot ${metal} history was found (2026-11-18: Yahoo has no spot symbol, LBMA and Stooq refuse automated reads). ${metal === 'gold' ? 'GOLD_FUT' : 'SILVER_FUT'} is the COMEX front-month future, which is not spot.`;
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
});

// Other names people use for a catalog series, and the provider symbols themselves.
const ALIASES = { BUND10Y: 'DE10Y', GERMANY10Y: 'DE10Y', GDBR10: 'DE10Y', BUND2Y: 'DE2Y', SCHATZ2Y: 'DE2Y', GERMANY2Y: 'DE2Y', GDBR2: 'DE2Y', DE2S10S: 'DE10Y2Y', '^STOXX50E': 'SX5E', STOXX50E: 'SX5E', EUROSTOXX50: 'SX5E', ESTX50: 'SX5E',
  VSTOXX: 'V2TX', '^V2TX': 'V2TX', V2X: 'V2TX', 'CL=F': 'WTI', USOIL: 'WTI', 'GC=F': 'GOLD_FUT', 'SI=F': 'SILVER_FUT', 'XAU/USD': 'XAUUSD', 'XAG/USD': 'XAGUSD' };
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
  BTC_SUPPLY_3Y_PLUS: 'bitcoin on-chain dormant supply not moved 3 years hodl share', BTC_SUPPLY_5Y_PLUS: 'bitcoin on-chain dormant supply not moved 5 years hodl share', BTC_RVOL_1Y: 'bitcoin realised volatility 1y 365 day' };
/** One search entry per named series: what it is, the words people use for it, and the get_series call that reads it. */
export const catalogSearch = () => Object.entries(CATALOG).map(([asset, e]) => ({ type: 'series', id: asset, title: `${asset}: ${e.name}`,
  detail: e.unavailable ? e.unavailable : `Named series, latest value and history through get_series asset ${asset}; ${e.units}; ${WORDS[asset] ?? ''}`.trim(), action: { tool: 'get_series', args: { asset } } }));
