// The always-on flow screener (2026-11-08). After every closed bar it screens the most traded Binance USDT pairs (250
// by default) through the Pinechart flow facade and keeps only threshold crossings: a flow-v1 preset that fires on the
// bar that just closed and did not fire on the bar before. Each crossing is recorded in <home>/flow-screener.sqlite,
// counted as a hit of its trigger (graded later on the move that followed, trigger-reputation.mjs), and offered to
// propose_ideas. It runs only while the research workspace runs; a missed bar is a gap in the record, never back-filled.
// The flow tools (flow_state, flow_screen, flow_watch) are defined here too, so the desk exposes them beside the other
// Pinechart jobs.
import { chmodSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { DatabaseSync } from 'node:sqlite';
import { FLOW_INTERVALS, FLOW_TRIGGERS, HORIZON_BARS, COST_BPS, triggerKey, triggerDefinition } from './pinechart-flow.mjs';

export function createFlowScreener({ home, flow, binance, interval = '5m', size = 250, now = () => Date.now(), pollMs = 20_000, settleMs = 8_000 }) {
  if (!FLOW_INTERVALS[interval] || FLOW_INTERVALS[interval] < 300) throw new Error('the screener runs on 5m bars or longer');
  mkdirSync(home, { recursive: true, mode: 0o700 });
  const path = join(home, 'flow-screener.sqlite'), db = new DatabaseSync(path);
  chmodSync(path, 0o600);
  db.exec(`CREATE TABLE IF NOT EXISTS screener_runs (id TEXT PRIMARY KEY, interval TEXT NOT NULL, bar_time INTEGER NOT NULL, started_at INTEGER NOT NULL, finished_at INTEGER, screened INTEGER, ok INTEGER, failed INTEGER, crossings INTEGER, engine TEXT, error TEXT, UNIQUE(interval, bar_time));
    CREATE TABLE IF NOT EXISTS screener_crossings (id TEXT PRIMARY KEY, run_id TEXT NOT NULL, interval TEXT NOT NULL, bar_time INTEGER NOT NULL, symbol TEXT NOT NULL, trigger TEXT NOT NULL, name TEXT NOT NULL,
      direction INTEGER NOT NULL, metric TEXT NOT NULL, value REAL, price REAL, metrics TEXT NOT NULL, hit_id TEXT);
    CREATE INDEX IF NOT EXISTS screener_crossings_by_time ON screener_crossings(bar_time);`);
  const sec = () => Math.floor(now() / 1000), step = FLOW_INTERVALS[interval];
  let reputation = null, universe = { at: 0, symbols: [] }, running = null, timer = null;

  async function symbols() {
    if (now() - universe.at > 3600_000 || !universe.symbols.length) universe = { at: now(), symbols: (await binance.universe({ quote: 'USDT', limit: size })).map(r => r.symbol) };
    return universe.symbols;
  }

  /** Screen the bar that closed last, once per bar. */
  async function runOnce() {
    const barTime = Math.floor(sec() / step) * step - step, id = randomUUID();
    if (db.prepare('SELECT 1 FROM screener_runs WHERE interval=? AND bar_time=?').get(interval, barTime)) return { skipped: 'already screened', bar_time: barTime };
    db.prepare('INSERT INTO screener_runs (id, interval, bar_time, started_at) VALUES (?, ?, ?, ?)').run(id, interval, barTime, sec());
    try {
      const r = await flow.screen({ symbols: await symbols(), interval });
      const fresh = r.crossings.filter(c => c.bar_time === barTime);
      for (const c of fresh) {
        const hit = reputation ? await reputation.recordHit({ trigger: c.trigger, source: 'screener', source_id: id, ref: { binance: c.symbol }, direction: c.direction, horizon_minutes: c.horizon_minutes, cost_bps: c.cost_bps,
          definition: triggerDefinition(c.name, interval), at: barTime + step, value: c.value }).catch(() => null) : null;
        db.prepare('INSERT INTO screener_crossings (id, run_id, interval, bar_time, symbol, trigger, name, direction, metric, value, price, metrics, hit_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
          .run(randomUUID(), id, interval, barTime, c.symbol, c.trigger, c.name, c.direction, c.metric, c.value, c.price, JSON.stringify(c.metrics), hit?.id ?? null);
      }
      db.prepare('UPDATE screener_runs SET finished_at=?, screened=?, ok=?, failed=?, crossings=?, engine=? WHERE id=?').run(sec(), r.screened, r.ok, r.failed.length, fresh.length, r.engine, id);
      return { bar_time: barTime, screened: r.screened, ok: r.ok, failed: r.failed.length, crossings: fresh.length };
    } catch (e) {
      db.prepare('UPDATE screener_runs SET finished_at=?, error=? WHERE id=?').run(sec(), String(e.message || e).slice(0, 200), id);
      return { bar_time: barTime, error: String(e.message || e) };
    }
  }
  const tick = () => { if (running) return running; const due = (sec() % step) * 1000 >= settleMs; if (!due) return null; running = runOnce().finally(() => { running = null; }); return running; };

  const row = c => ({ symbol: c.symbol, interval: c.interval, interval_seconds: FLOW_INTERVALS[c.interval], trigger: c.trigger, name: c.name, label: FLOW_TRIGGERS[c.name]?.label ?? c.name, metric: c.metric, value: c.value, direction: c.direction, bar_time: c.bar_time, price: c.price,
    horizon_minutes: HORIZON_BARS * FLOW_INTERVALS[c.interval] / 60, cost_bps: COST_BPS });
  /** Crossings recorded in the last `hours`, newest first. */
  const crossings = ({ hours = 2, trigger, symbol, limit = 100 } = {}) => db.prepare(`SELECT * FROM screener_crossings WHERE bar_time >= ? ${trigger ? 'AND name=?' : ''} ${symbol ? 'AND symbol=?' : ''} ORDER BY bar_time DESC LIMIT ?`)
    .all(...[sec() - hours * 3600, trigger, symbol, Math.min(limit, 500)].filter(v => v !== undefined)).map(row);
  const lastRun = () => db.prepare('SELECT * FROM screener_runs ORDER BY bar_time DESC LIMIT 1').get() ?? null;
  const summary = () => ({ flow_crossings_1h: db.prepare('SELECT COUNT(*) n FROM screener_crossings WHERE bar_time >= ?').get(sec() - 3600).n, flow_screener_last_bar: lastRun()?.bar_time ?? null });

  async function flowScreen({ mode = 'recent', hours = 2, trigger, symbols: list, universe_size = 50, interval: iv = interval } = {}) {
    if (mode === 'scan') {
      const syms = Array.isArray(list) && list.length ? list.slice(0, 250) : (await binance.universe({ quote: 'USDT', limit: Math.min(Math.max(universe_size, 1), 250) })).map(r => r.symbol);
      const r = await flow.screen({ symbols: syms, interval: iv });
      const out = (trigger ? r.crossings.filter(c => c.name === trigger) : r.crossings).map(c => ({ ...row({ ...c, interval: iv }), reputation: reputation?.lookup(c.trigger) ?? null }));
      return { kind: 'flow_screen', mode, interval: iv, screened: r.screened, ok: r.ok, failed: r.failed.length, engine: r.engine, crossings: out,
        note: `One scan of ${r.screened} pairs on the last closed ${iv} bar; only flow-v1 presets that crossed on that bar are listed. A one-off scan is not recorded as trigger hits; the always-on screener records its own.` };
    }
    const last = lastRun(), rows = crossings({ hours: Math.min(Math.max(hours, 0.25), 72), trigger });
    return { kind: 'flow_screen', mode: 'recent', interval, hours, running: !!timer, last_run: last && { bar_time: last.bar_time, screened: last.screened, ok: last.ok, failed: last.failed, crossings: last.crossings, error: last.error },
      crossings: rows.map(c => ({ ...c, reputation: reputation?.lookup(c.trigger) ?? null })),
      note: `Crossings the always-on screener recorded over the last ${hours} h (${size} most traded Binance USDT pairs, ${interval} bars). Each is a hit of its trigger, graded ${HORIZON_BARS} bars later; the reputation beside it is that trigger's record so far.` };
  }

  const schema = (props, required = []) => ({ type: 'object', properties: props, required, additionalProperties: false });
  const intervals = { type: 'string', enum: Object.keys(FLOW_INTERVALS) }, triggerNames = { type: 'string', enum: Object.keys(FLOW_TRIGGERS) };
  /** Registry tools (read-only): flow_state and flow_screen. */
  const tools = () => [
    { name: 'flow_state', description: 'Order flow for one crypto pair on closed bars, computed by Pinechart\'s delta, profile and footprint code: taker delta and CVD per bar, delta and volume z-scores, net taker share, the 70% value area and point of control, per-price footprint imbalances when the Pinechart core is running, and which flow-v1 presets fire now. Binance symbols (BTC or BTCUSDT).',
      inputSchema: schema({ symbol: { type: 'string', maxLength: 20 }, interval: intervals, bars: { type: 'integer', minimum: 10, maximum: 48 } }, ['symbol']), annotations: { readOnlyHint: true }, handler: a => flow.flowState(a) },
    { name: 'flow_screen', description: `Flow screener across many pairs: recent (default) lists the threshold crossings the always-on screener recorded over the last hours across the ${size} most traded Binance USDT pairs, each with its trigger's forward record; scan screens a list of symbols or the top N pairs now. Presets: ${Object.entries(FLOW_TRIGGERS).map(([k, t]) => `${k} (${t.label})`).join('; ')}.`,
      inputSchema: schema({ mode: { type: 'string', enum: ['recent', 'scan'] }, hours: { type: 'number', minimum: 0.25, maximum: 72 }, trigger: triggerNames, symbols: { type: 'array', items: { type: 'string', maxLength: 20 }, maxItems: 250 }, universe_size: { type: 'integer', minimum: 1, maximum: 250 }, interval: intervals }), annotations: { readOnlyHint: true }, handler: flowScreen },
  ];
  /** Desk tools that need the watch desk: flow_watch. */
  const deskTools = ({ watches }) => [{ name: 'flow_watch', description: 'Watch one pair for a flow-v1 preset (taker surge, volume spike, CVD divergence, value-area break) on closed bars and alert when it starts firing; each alert is graded later in trigger_reputation. Only when the person asks to watch or be alerted.',
    inputSchema: schema({ symbol: { type: 'string', maxLength: 20 }, trigger: triggerNames, interval: { type: 'string', enum: ['5m', '15m', '1h', '4h'] }, name: { type: 'string', maxLength: 80 } }, ['symbol', 'trigger']),
    handler: async ({ symbol, trigger, interval: iv = '5m', name }) => {
      const t = FLOW_TRIGGERS[trigger];
      if (!t) throw new Error(`trigger must be one of ${Object.keys(FLOW_TRIGGERS).join(', ')}`);
      const key = triggerKey(trigger, iv), def = triggerDefinition(trigger, iv);
      return watches.createWatch({ name: name || `${String(symbol).toUpperCase()} ${t.label} (${iv})`, kind: 'flow', every_minutes: Math.max(FLOW_INTERVALS[iv] / 60, 5), condition: { op: '>', value: 0.5 },
        symbol: String(symbol), interval: iv, trigger: key, direction: t.direction, horizon_minutes: def.horizon_minutes, cost_bps: def.cost_bps, definition: def });
    } }];
  /** What the desk core needs from the host: the flow watch kind (graded on its symbol's Binance price, as any watch
   * naming a symbol is), idea candidates and the header count. */
  const deskExtensions = () => ({ probes: { flow: spec => flow.watchValue(spec) },
    ideaScanners: { flowCrossings: a => crossings(a) }, summaries: summary, tools: deskTools });

  return { runOnce, tick, crossings, summary, flowScreen, tools, deskTools, deskExtensions, useReputation: r => { reputation = r; },
    start: () => { if (!timer) { timer = setInterval(() => { tick(); }, pollMs); timer.unref?.(); } }, stop: () => { clearInterval(timer); timer = null; }, close: () => { clearInterval(timer); timer = null; db.close(); } };
}
