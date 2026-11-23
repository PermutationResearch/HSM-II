// Pinechart flow facade (2026-11-08). Order-flow state for a symbol, a screen across a universe, and preset flow
// triggers, all computed by Pinechart's own order-flow code (src/orderflow/delta.ts, profile.ts, footprint.ts) loaded
// from the operator's Pinechart project through its tsx, with every engine file fingerprinted, the way the maker
// replay runs. Bars come from the Pinechart core when it is running (its snapshot carries the exact taker split and
// the per-price footprint); otherwise from Binance spot klines, which report the same taker-buy volume per bar, so
// delta and CVD stay exact and only the footprint is unavailable (the profile then spreads each bar over its range,
// as Pinechart itself does for bars without footprint). This module never starts the core.
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { binanceSymbol } from '../../research/sources/binance/binance.mjs';

const ENGINE_FILES = ['src/orderflow/delta.ts', 'src/orderflow/avwap.ts', 'src/orderflow/profile.ts', 'src/orderflow/footprint.ts', 'src/core.ts', 'src/config.ts'];
export const FLOW_INTERVALS = Object.freeze({ '1m': 60, '5m': 300, '15m': 900, '1h': 3600, '4h': 14400, '1d': 86400 });
export const WINDOW = 48, DIVERGENCE = 24, MIN_BARS = WINDOW + 2;
const round = (v, d = 4) => (Number.isFinite(v) ? Math.round(v * 10 ** d) / 10 ** d : null);
const digest = b => createHash('sha256').update(b).digest('hex');

// Preset triggers, frozen as version flow-v1: a reputation key names the version, so changing a threshold starts a new
// record instead of rewriting an old one. Each points one way; a hit is graded on the move over `horizon_bars`.
export const FLOW_TRIGGERS = Object.freeze({
  delta_surge_buy: { label: 'taker-buy surge', metric: 'delta_z', test: m => m.delta_z >= 3 && m.delta_share >= 0.2, direction: 1, rule: 'bar delta z ≥ 3 against the prior 48 bars and taker buys ≥ 60% of the bar' },
  delta_surge_sell: { label: 'taker-sell surge', metric: 'delta_z', test: m => m.delta_z <= -3 && m.delta_share <= -0.2, direction: -1, rule: 'bar delta z ≤ −3 and taker sells ≥ 60% of the bar' },
  volume_spike_buy: { label: 'volume spike with buyers', metric: 'volume_z', test: m => m.volume_z >= 4 && m.delta_share > 0, direction: 1, rule: 'log quote volume z ≥ 4 against the prior 48 bars, net taker buying' },
  volume_spike_sell: { label: 'volume spike with sellers', metric: 'volume_z', test: m => m.volume_z >= 4 && m.delta_share < 0, direction: -1, rule: 'log quote volume z ≥ 4, net taker selling' },
  cvd_divergence_bull: { label: 'bullish CVD divergence', metric: 'cvd_share_24', test: m => m.price_change_24 <= -0.01 && m.cvd_share_24 >= 0.1, direction: 1, rule: 'price down ≥ 1% over 24 bars while net taker buying ≥ 10% of their volume' },
  cvd_divergence_bear: { label: 'bearish CVD divergence', metric: 'cvd_share_24', test: m => m.price_change_24 >= 0.01 && m.cvd_share_24 <= -0.1, direction: -1, rule: 'price up ≥ 1% over 24 bars while net taker selling ≥ 10% of their volume' },
  value_area_break_up: { label: 'close above the value area', metric: 'close_vs_vah', test: m => m.close_vs_vah > 0 && m.prev_close_vs_vah <= 0, direction: 1, rule: 'close above the prior 48 bars\' 70% value area high, the bar before at or below it' },
  value_area_break_down: { label: 'close below the value area', metric: 'close_vs_val', test: m => m.close_vs_val < 0 && m.prev_close_vs_val >= 0, direction: -1, rule: 'close below the prior 48 bars\' value area low, the bar before at or above it' },
});
export const TRIGGER_VERSION = 'flow-v1', HORIZON_BARS = 12, COST_BPS = 10;
export const triggerKey = (name, interval) => `${TRIGGER_VERSION}:${name}:${interval}`;
export function triggerDefinition(name, interval) {
  const t = FLOW_TRIGGERS[name];
  return { version: TRIGGER_VERSION, trigger: name, interval, rule: t.rule, direction: t.direction, window_bars: WINDOW, divergence_bars: DIVERGENCE, horizon_minutes: HORIZON_BARS * FLOW_INTERVALS[interval] / 60, cost_bps: COST_BPS };
}

/** Load Pinechart's order-flow modules from its project and fingerprint them. */
export async function loadFlowEngine(project) {
  const files = await Promise.all(ENGINE_FILES.map(async path => ({ path, sha256: digest(await readFile(join(project, path))) })));
  const { register } = await import(pathToFileURL(join(project, 'node_modules/tsx/dist/esm/api/index.mjs')).href);
  register();
  const load = p => import(pathToFileURL(join(project, p)).href);
  const [delta, profile, footprint, core] = await Promise.all([load(ENGINE_FILES[0]), load(ENGINE_FILES[2]), load(ENGINE_FILES[3]), load(ENGINE_FILES[4])]);
  const fingerprint = { files, adapter_sha256: digest(await readFile(new URL(import.meta.url))), node: process.version };
  fingerprint.sha256 = digest(JSON.stringify(fingerprint));
  return { delta, profile, footprint, core, fingerprint };
}

const stats = xs => { const v = xs.filter(Number.isFinite); if (v.length < 10) return null; const m = v.reduce((a, b) => a + b, 0) / v.length, sd = Math.sqrt(v.reduce((a, b) => a + (b - m) ** 2, 0) / (v.length - 1)); return sd > 0 ? { m, sd } : null; };

/** Volume profile of bars through Pinechart's buildProfile: point of control and the 70% value area. The fields are
 * named as prices so an answer's numeric references reach them. */
export function profileOf(engine, bars, bin = 0) {
  const hi = Math.max(...bars.map(b => b.high)), lo = Math.min(...bars.map(b => b.low));
  if (!(hi > lo)) return null;
  const step = engine.profile.niceStep((hi - lo) / WINDOW), cells = engine.profile.buildProfile(bars, step, bin);
  const keys = [...cells.keys()].sort((a, b) => a - b), r0 = keys[0], rows = [];
  for (let r = r0; r <= keys.at(-1); r++) { const [buy, sell] = cells.get(r) ?? [0, 0]; rows.push({ idx: r, buy, sell }); }
  const va = engine.footprint.valueArea(rows.map(r => r.buy + r.sell), 0.7), poc = engine.footprint.pocIndex(rows);
  if (!va || poc < 0) return null;
  const buy = rows.reduce((a, r) => a + r.buy, 0), all = rows.reduce((a, r) => a + r.buy + r.sell, 0);
  return { step, poc_price: round((rows[poc].idx + 0.5) * step, 8), value_area_low_price: round(rows[va[0]].idx * step, 8), value_area_high_price: round((rows[va[1]].idx + 1) * step, 8), buy_share: all > 0 ? round(buy / all) : null, exact: bin > 0 && bars.every(b => b.levels?.size) };
}

/** Flow metrics of the last bar of `bars` (closed, ascending), against the WINDOW bars before it. */
export function flowMetrics(engine, bars) {
  if (bars.length < MIN_BARS) return null;
  const quote = engine.delta.flowSeries(bars, 'none', 'quote'), share = engine.delta.flowSeries(bars, 'none', 'percent');
  const n = bars.length, last = bars[n - 1], prior = bars.slice(n - 1 - WINDOW, n - 1);
  const dz = stats(quote.slice(n - 1 - WINDOW, n - 1).map(p => p.delta)), vz = stats(prior.map(b => Math.log(b.pv)));
  const recent = bars.slice(n - DIVERGENCE), pv = recent.reduce((a, b) => a + (b.pv || 0), 0), qd = quote.slice(n - DIVERGENCE).reduce((a, p) => a + p.delta, 0);
  const prof = profileOf(engine, prior), prev = bars[n - 2];
  return { time: last.time, close: last.close, delta: round(quote[n - 1].delta, 2), delta_z: dz ? round((quote[n - 1].delta - dz.m) / dz.sd, 3) : null, delta_share: Number.isFinite(share[n - 1].delta) ? round(share[n - 1].delta / 100) : null,
    volume: round(last.pv, 2), volume_z: vz && last.pv > 0 ? round((Math.log(last.pv) - vz.m) / vz.sd, 3) : null, trades: last.count,
    price_change_24: round(last.close / bars[n - 1 - DIVERGENCE].close - 1, 5), cvd_share_24: pv > 0 ? round(qd / pv) : null,
    close_vs_vah: prof ? round(last.close / prof.value_area_high_price - 1, 5) : null, prev_close_vs_vah: prof ? round(prev.close / prof.value_area_high_price - 1, 5) : null,
    close_vs_val: prof ? round(last.close / prof.value_area_low_price - 1, 5) : null, prev_close_vs_val: prof ? round(prev.close / prof.value_area_low_price - 1, 5) : null };
}

/** Which presets fire on the last bar, and which crossed (fire now, not on the bar before). */
export function evaluateTriggers(engine, bars) {
  const now = flowMetrics(engine, bars), before = flowMetrics(engine, bars.slice(0, -1));
  if (!now) return null;
  const out = {};
  for (const [name, t] of Object.entries(FLOW_TRIGGERS)) { const fires = !!t.test(now), was = before ? !!t.test(before) : null; out[name] = { fires, crossing: fires && was === false, value: now[t.metric], direction: t.direction }; }
  return { metrics: now, triggers: out };
}

/** Footprint of one bar through Pinechart's rebin, point of control, diagonal imbalances and stacked runs. */
export function footprintOf(engine, fpBar, bin) {
  if (!fpBar?.levels?.size || !(bin > 0)) return null;
  const idx = [...fpBar.levels.keys()], span = Math.max(...idx) - Math.min(...idx) + 1, factor = engine.footprint.rowFactor(1, Math.ceil(span / 30));
  const rows = engine.footprint.rebin(fpBar, factor), flags = engine.footprint.imbalances(rows, 3), poc = engine.footprint.pocIndex(rows), px = i => round(rows[i].idx * bin * factor, 8);
  const runs = side => engine.footprint.stacked(flags, side, 3).map(([a, b]) => ({ from: px(a), to: round((rows[b].idx + 1) * bin * factor, 8) }));
  return { time: fpBar.time, row_size: round(bin * factor, 8), rows: rows.length, poc_price: poc >= 0 ? round((rows[poc].idx + 0.5) * bin * factor, 8) : null, buy_imbalances: flags.filter(f => f.buy).length, sell_imbalances: flags.filter(f => f.sell).length, stacked_buy: runs('buy'), stacked_sell: runs('sell') };
}

/** One snapshot from the running Pinechart core: candles and, when it keeps them, footprint bars. */
export function fromCore(engine, symbol, intervalSeconds, { timeoutMs = 9000, footprintWaitMs = 3000 } = {}) {
  return new Promise(resolve => {
    let candles = null, fp = null, done = false, wait = null;
    const finish = v => { if (done) return; done = true; clearTimeout(timer); clearTimeout(wait); client.close(); resolve(v); };
    const client = new engine.core.CoreClient({
      onSnapshot: b => { candles = b; if (fp) finish({ candles, fp }); else wait = setTimeout(() => finish({ candles, fp: null }), footprintWaitMs); },
      onFootprint: f => { fp = f; if (candles) finish({ candles, fp }); }, onBar() {}, onLevel() {},
      onStatus: (s, detail) => { if (s === 'down') finish({ error: detail || 'the Pinechart core is not running' }); },
    });
    const timer = setTimeout(() => finish(candles ? { candles, fp } : { error: 'the Pinechart core did not answer' }), timeoutMs);
    client.subscribe(symbol, intervalSeconds);
  });
}

export function createPinechartFlow({ project, binance, now = () => Date.now(), useCore = true }) {
  let engine = null;
  const getEngine = async () => (engine ??= await loadFlowEngine(project).catch(e => { engine = null; throw new Error(`Pinechart's order-flow code could not be loaded from ${project}: ${e.message}`); }));

  /** Closed bars for a symbol: the core's when it answers, else Binance klines. */
  async function bars({ symbol, interval, limit = 100, core = useCore }) {
    const eng = await getEngine(), s = binanceSymbol(symbol), sec = FLOW_INTERVALS[interval];
    if (!sec) throw new Error(`interval must be one of ${Object.keys(FLOW_INTERVALS).join(', ')}`);
    let coreNote = null;
    if (core) {
      const r = await fromCore(eng, s, sec);
      if (r.candles?.length) return { engine: eng, symbol: s, interval, source: 'pinechart_core', bars: r.candles.filter(b => b.time + sec <= now() / 1000).slice(-limit), footprint: r.fp };
      coreNote = r.error;
    }
    const k = await binance.flowBars({ symbol: s, interval, limit });
    return { engine: eng, symbol: s, interval, source: 'binance_klines', bars: k.bars, footprint: null, core_note: coreNote };
  }

  async function flowState({ symbol, interval = '5m', bars: show = 48 } = {}) {
    const b = await bars({ symbol, interval, limit: 120 }), eng = b.engine;
    if (b.bars.length < MIN_BARS) throw new Error(`${b.symbol} has only ${b.bars.length} closed ${interval} bars; ${MIN_BARS} are needed`);
    const ev = evaluateTriggers(eng, b.bars), levels = new Map((b.footprint?.bars ?? []).map(x => [x.time, x.levels]));
    const window = b.bars.slice(-WINDOW).map(x => ({ ...x, levels: levels.get(x.time) }));
    const series = eng.delta.flowSeries(window, 'none', 'quote'), n = Math.min(Math.max(show, 10), WINDOW);
    const fpLast = b.footprint ? footprintOf(eng, b.footprint.bars.find(x => x.time === b.bars.at(-1).time), b.footprint.bin) : null;
    return { kind: 'flow_state', symbol: b.symbol, interval, source: b.source, engine: eng.fingerprint.sha256, observed_at: Math.floor(now() / 1000), metrics: ev.metrics,
      triggers: Object.entries(ev.triggers).map(([name, t]) => ({ name, label: FLOW_TRIGGERS[name].label, ...t, key: triggerKey(name, interval) })),
      cvd_net_quote: round(series.slice(-n).reduce((a, p) => a + p.delta, 0), 2),
      profile: profileOf(eng, window, b.footprint?.bin ?? 0),
      footprint: fpLast ?? { available: false, reason: b.source === 'pinechart_core' ? 'the core sent no footprint for this bar; it backfills a symbol\'s trades the first time the symbol is opened, so asking again a few seconds later usually has it' : `no Pinechart core (${b.core_note ?? 'not asked'}); start it with npm run core in the Pinechart project for per-price footprint` },
      rows: series.slice(-n).map((p, i) => { const bar = window[window.length - n + i]; return { time: p.time, close: bar.close, delta: round(p.delta, 2), cvd: round(p.cvd, 2), volume: round(bar.pv, 2), trades: bar.count }; }),
      note: `Computed by Pinechart's delta, profile and footprint code (engine ${eng.fingerprint.sha256.slice(0, 12)}) on closed ${interval} bars from ${b.source === 'pinechart_core' ? 'the Pinechart core' : 'Binance spot klines (exact taker split; profile spread over each bar\'s range)'}. Delta and CVD are in quote currency; CVD starts at the first bar shown. Triggers are flow-v1 presets; trigger_reputation shows how each has done.` };
  }

  /** Screen symbols once: only presets that crossed on the last closed bar. */
  async function screen({ symbols, interval = '5m', concurrency = 6, onSymbol } = {}) {
    const eng = await getEngine(), crossings = [], failed = [], list = [];
    for (const raw of new Set(symbols)) { try { const s = binanceSymbol(raw); if (!list.includes(s)) list.push(s); } catch (e) { failed.push({ symbol: String(raw).slice(0, 20), error: e.message }); } }
    const invalid = failed.length;
    let next = 0, ok = 0;
    const worker = async () => { while (next < list.length) { const s = list[next++];
      try { const k = await binance.flowBars({ symbol: s, interval, limit: 100 }), ev = k.bars.length >= MIN_BARS + 1 ? evaluateTriggers(eng, k.bars) : null;
        if (!ev) { failed.push({ symbol: s, error: 'not enough closed bars' }); continue; }
        ok++;
        for (const [name, t] of Object.entries(ev.triggers)) if (t.crossing) crossings.push({ symbol: s, interval, interval_seconds: FLOW_INTERVALS[interval], trigger: triggerKey(name, interval), name, label: FLOW_TRIGGERS[name].label, metric: FLOW_TRIGGERS[name].metric, value: t.value, direction: t.direction, bar_time: ev.metrics.time, price: ev.metrics.close, metrics: ev.metrics, horizon_minutes: HORIZON_BARS * FLOW_INTERVALS[interval] / 60, cost_bps: COST_BPS });
        onSymbol?.(s);
      } catch (e) { failed.push({ symbol: s, error: String(e.message || e).slice(0, 120) }); } } };
    await Promise.all(Array.from({ length: Math.min(concurrency, list.length) }, worker));
    return { interval, engine: eng.fingerprint.sha256, screened: list.length + invalid, ok, failed, crossings };
  }

  /** The value a flow watch reads: 1 when its preset fires on the latest closed bar, else 0. */
  async function watchValue({ symbol, interval, trigger }) {
    const name = String(trigger).split(':')[1] ?? trigger;
    if (!FLOW_TRIGGERS[name]) throw new Error(`trigger must be one of ${Object.keys(FLOW_TRIGGERS).join(', ')}`);
    const b = await bars({ symbol, interval, limit: 100, core: false }), ev = evaluateTriggers(b.engine, b.bars);
    if (!ev) throw new Error('not enough closed bars');
    return ev.triggers[name].fires ? 1 : 0;
  }
  return { flowState, screen, watchValue, bars, engine: getEngine };
}
