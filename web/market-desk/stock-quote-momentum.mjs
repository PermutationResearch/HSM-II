// Momentum and volatility from Robinhood underlying quote midpoints. These are
// quote moves, not on-chain trade returns; the screener labels the source on
// every cell. Same discipline as stock-intraday.mjs: a move needs a base point
// inside its window, volatility needs consecutive minutes, and a stale anchor
// yields nothing rather than an old number dressed as current.
// Volatility needs the same 16 consecutive minutes (15 returns) as the trade path in stock-intraday.mjs, because it
// feeds a dollar ceiling. A window's base may sit at most QUOTE_BASE_TOLERANCE past the window, and the true span
// used is reported in quote_span_<window>_seconds so a "5m" move over 6 minutes is not presented as exactly five.
export const QUOTE_FRESH_SECONDS = 150, QUOTE_VOL_MINUTES = 16, QUOTE_VOL_MIN_MINUTES = 16, QUOTE_BASE_TOLERANCE = 60;
const WINDOWS = [['quote_move_5m_pct', 300, 'quote_span_5m_seconds'], ['quote_move_15m_pct', 900, 'quote_span_15m_seconds'], ['quote_move_60m_pct', 3600, 'quote_span_60m_seconds']];
export function quoteMomentum(points = [], now = Math.floor(Date.now() / 1000)) {
  const out = { quote_status: 'unavailable', quote_points: 0, quote_since: null, quote_asof: null, quote_coverage_minutes: 0,
    quote_move_5m_pct: null, quote_move_15m_pct: null, quote_move_60m_pct: null,
    quote_span_5m_seconds: null, quote_span_15m_seconds: null, quote_span_60m_seconds: null, quote_volatility_1m_pct: null, quote_flat_seconds: null,
    quote_note: 'No Robinhood quote history yet; it builds while this server runs.' };
  const clean = (Array.isArray(points) ? points : []).filter(p => Array.isArray(p) && Number.isFinite(p[0]) && Number.isFinite(p[1]) && p[1] > 0).sort((a, b) => a[0] - b[0]);
  if (!clean.length) return out;
  const anchor = clean.at(-1);
  out.quote_points = clean.length; out.quote_since = clean[0][0]; out.quote_asof = anchor[0];
  if (now - anchor[0] > QUOTE_FRESH_SECONDS) { out.quote_status = 'stale'; out.quote_note = `Latest Robinhood quote is ${Math.round((now - anchor[0]) / 60)} min old.`; return out; }
  for (const [key, window, spanKey] of WINDOWS) {
    let base = null;
    for (let i = clean.length - 1; i >= 0; i--) if (clean[i][0] <= anchor[0] - window) { base = clean[i]; break; }
    if (base && anchor[0] - base[0] <= window + QUOTE_BASE_TOLERANCE) { out[key] = (anchor[1] / base[1] - 1) * 100; out[spanKey] = anchor[0] - base[0]; }
  }
  const minutes = new Map();
  for (const [ts, mid] of clean) minutes.set(Math.floor(ts / 60), mid);
  const anchorMinute = Math.floor(anchor[0] / 60), run = [];
  for (let m = anchorMinute; m > anchorMinute - QUOTE_VOL_MINUTES && minutes.has(m); m--) run.unshift(minutes.get(m));
  out.quote_coverage_minutes = run.length;
  if (run.length >= QUOTE_VOL_MIN_MINUTES) {
    const returns = run.slice(1).map((mid, i) => Math.log(mid / run[i]));
    const mean = returns.reduce((a, b) => a + b, 0) / returns.length;
    const deviation = Math.sqrt(returns.reduce((a, r) => a + (r - mean) ** 2, 0) / (returns.length - 1)) * 100;
    // Sixteen identical minutes is a closed or idle market, not a measured volatility of zero.
    out.quote_volatility_1m_pct = deviation > 0 ? deviation : null;
  }
  // How long the midpoint has been unchanged: a closed market shows as a long flat run, not as momentum.
  if (clean.length >= 2) { let i = clean.length - 1; while (i > 0 && clean[i - 1][1] === anchor[1]) i--; out.quote_flat_seconds = anchor[0] - clean[i][0]; }
  const ready = WINDOWS.some(([key]) => out[key] !== null) || out.quote_volatility_1m_pct !== null;
  out.quote_status = ready ? 'ready' : 'warming';
  out.quote_note = ready ? `Robinhood quote midpoints, ${clean.length} points since collection began; moves compare the latest quote with the last quote at or before each window.`
    : `Collecting Robinhood quotes: ${clean.length} points so far; a 5-minute move needs a quote at least five minutes old.`;
  return out;
}
