// Axis scales for drawn visuals (2026-11-21, owner on a price-vs-liquidity scatter: raw ticks such as 67,756,786 and a
// negative tick for liquidity, only the two x ends, no axis names or units). Ticks fall on 1-2-5 steps, never cross zero
// for a measure that has none below it, and start at zero when zero is near the data. Labels are compact (20M, $1.5M,
// 40%) and carry the unit the field's name and values say. Pure: shared by the client renderer and shape-visual.

/** A readable axis name from a field key: lead.price → "Lead price", expected_return_pct → "Expected return %". */
export function fieldLabel(key) {
  const text = String(key ?? '').replace(/([a-z])([A-Z])/g, '$1 $2').replace(/[._]+/g, ' ').replace(/\bpct\b/gi, '%').replace(/\busd\b/gi, 'USD').replace(/\s+%/g, ' %').trim();
  return text ? text[0].toUpperCase() + text.slice(1) : '';
}

const PROBABILITY = /(^|[._])(prob|probability|implied_probability|chance)([._]|$)/i;
const PRICE = /(^|[._])(price|prices|midpoint|mid|bid|ask|last|last_price|yes_bid|yes_ask|no_bid|no_ask|yes_price|no_price)([._]|$)/i;
// A 0–1 price is a probability only on an outcome market: the field sits under an outcome (lead.price, yes_bid) or the
// rows name an outcome or a question. A penny stock's price stays a number.
const OUTCOME_FIELD = /(^|[._])(lead|yes|no|outcome|outcomes)([._]|$)/i, OUTCOME_ROW = /^(outcome|outcomes|question|lead|yes_bid|yes_ask|midpoint)$/i;
const USD = /(^|[._])(usd|liquidity|tvl|notional|market_cap|mcap|dollars?|open_interest_usd)([._]|$)/i;
const PERCENT = /(^|[._])(pct|percent)$/i;

/**
 * How an axis reads a field: { label, format } with format 'probability' (0–1 shown as %), 'percent' (already in
 * percent), 'usd' or 'number'. values are the plotted numbers; rows (optional) are the records, for outcome cues.
 */
export function axisFormat(key, values = [], rows = []) {
  const k = String(key ?? ''), finite = values.filter(Number.isFinite), unit = finite.length && finite.every(v => v >= 0 && v <= 1);
  const outcomeRows = rows.slice(0, 20).some(r => r && typeof r === 'object' && Object.keys(r).some(c => OUTCOME_ROW.test(c)));
  if (PERCENT.test(k)) return 'percent';
  if (unit && (PROBABILITY.test(k) || (PRICE.test(k) && (OUTCOME_FIELD.test(k) || outcomeRows)))) return 'probability';
  if (USD.test(k)) return 'usd';
  return 'number';
}
export function axisFor(key, values = [], rows = []) {
  const k = String(key ?? ''), format = axisFormat(k, values, rows), label = /^[xyz]$/i.test(k) ? '' : fieldLabel(k).slice(0, 60);
  return { ...(label ? { label } : {}), format };
}

const round = v => Number.parseFloat(v.toPrecision(12));
/**
 * Round ticks spanning [min, max] on a 1-2-5 step, at most maxTicks of them. All values at or above zero never get a
 * negative tick, and the axis starts at zero when the smallest value is at most half the largest. Returns
 * { lo, hi, step, ticks } or null when there is nothing finite to scale.
 */
export function niceTicks(min, max, { maxTicks = 6 } = {}) {
  if (!Number.isFinite(min) || !Number.isFinite(max)) return null;
  let lo = Math.min(min, max), hi = Math.max(min, max);
  if (lo >= 0 && lo <= hi / 2) lo = 0;
  if (hi <= 0 && hi >= lo / 2) hi = 0;
  if (lo === hi) { const pad = Math.abs(hi) * 0.1 || 1; lo -= pad; hi += pad; if (min >= 0 && lo < 0) lo = 0; }
  const raw = (hi - lo) / Math.max(1, maxTicks - 1);
  let exp = Math.floor(Math.log10(raw)), m = [1, 2, 5, 10].find(c => c * 10 ** exp >= raw * (1 - 1e-9)) ?? 10;
  for (;;) {
    const step = round(m * 10 ** exp), first = Math.floor(lo / step + 1e-9), last = Math.ceil(hi / step - 1e-9), count = last - first + 1;
    if (count <= maxTicks) { const ticks = Array.from({ length: count }, (_, i) => round((first + i) * step)); return { lo: ticks[0], hi: ticks.at(-1), step, ticks }; }
    if (m === 1) m = 2; else if (m === 2) m = 5; else { m = 1; exp += 1; }
  }
}

const strip = s => (s.includes('.') ? s.replace(/\.?0+$/, '') : s);
/** Tick labels for one axis: one compact unit (k, M, B) for every tick, with only the decimals the step needs. */
export function tickLabels(ticks, step, format = 'number') {
  const scale = format === 'probability' ? 100 : 1, vs = ticks.map(v => v * scale), st = Math.abs(step * scale) || 1;
  const top = Math.max(...vs.map(Math.abs)), [div, suffix] = top >= 1e9 ? [1e9, 'B'] : top >= 1e6 ? [1e6, 'M'] : top >= 1e4 ? [1e3, 'k'] : [1, ''];
  const digits = Math.min(6, Math.max(0, Math.ceil(-Math.log10(st / div) - 1e-9)));
  return vs.map(v => {
    const n = Math.abs(v) < st / 1e6 ? 0 : v / div, body = strip(Math.abs(n).toFixed(digits)), sign = n < 0 ? '-' : '';
    const whole = suffix ? body + (body === '0' ? '' : suffix) : Number(body).toLocaleString('en-US', { maximumFractionDigits: digits });
    return format === 'usd' ? `${sign}$${whole}` : format === 'probability' || format === 'percent' ? `${sign}${whole}%` : `${sign}${whole}`;
  });
}

/** One value in full for inspection: 0.4123 as 41.23% for a probability, $3,400,000 for dollars. */
export function formatValue(v, format = 'number') {
  if (!Number.isFinite(v)) return '—';
  const n = (x, d) => x.toLocaleString('en-US', { maximumFractionDigits: d });
  if (format === 'probability') return `${n(v * 100, 2)}%`;
  if (format === 'percent') return `${n(v, 4)}%`;
  if (format === 'usd') return `${v < 0 ? '-' : ''}$${n(Math.abs(v), Math.abs(v) >= 100 ? 0 : 4)}`;
  return n(v, 8);
}

/** A short label for a mark: at most max characters, cut at a word where one is near, with an ellipsis. */
export function shortLabel(text, max = 24) {
  const t = String(text ?? '').replace(/\s+/g, ' ').trim();
  if (t.length <= max) return t;
  const cut = t.slice(0, max - 1), space = cut.lastIndexOf(' ');
  return `${(space >= max * 0.6 ? cut.slice(0, space) : cut).replace(/[\s,;:·–-]+$/, '')}…`;
}
