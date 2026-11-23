// Paper-trading harness runner: collect -> store (point-in-time) -> signals -> gates -> risk -> paper fills -> receipts.
// No keys, no transactions. Usage:
//   node harness-runner.mjs tick                 one cycle
//   node harness-runner.mjs run [--until ISO]    loop every config.cycle_seconds
//   node harness-runner.mjs report               scorecard from the store
// Options: --store <path> (default: MARKET_DESK_STORE, else ~/.market-desk/harness.sqlite; see desk-home.mjs)
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { deskHome, resolveStorePath } from './desk-home.mjs';
import { DEFAULT_HARNESS_CONFIG } from './harness-config.mjs';
import { openHarnessStore } from './harness-store.mjs';
import { etClock, session } from './harness-market.mjs';
import { collectCatalog, collectQuotes, collectPools, collectStockFlow, collectFutures, collectMomentum, collectThelma, discoverUsdgPool, httpRpc } from './harness-collect.mjs';
import { sundayReopen, afterHoursDropExit, momentumRebalance, entryGates, SIGNAL_REGISTRY } from './harness-signals.mjs';
import { evaluateOrder } from './harness-risk.mjs';
import { createPaperBroker } from './harness-paper.mjs';
import { readPublicResearch } from './research-public.mjs';
import { monitorResearch } from './research-forward.mjs';
import { publishForward } from './research-forward-file.mjs';
import { monitorCatalog } from './research-catalog-forward.mjs';
import { openResearchPitStore } from './research-pit-store.mjs';

const DAY = 86_400;

export function createHarness({ config = DEFAULT_HARNESS_CONFIG, store, fetchImpl = (...a) => fetch(...a), rpc,
  now = () => Date.now() / 1000, log = (...a) => console.log(...a), paceMs = 1200, sleep, researchReportPath = null, researchCatalogPath = null, researchArchive = null } = {}) {
  rpc ??= httpRpc(config.rpc_url, fetchImpl);
  const broker = createPaperBroker(store, { startingCash: config.starting_cash_usd });
  let catalog = null, catalogAt = -Infinity;

  const pools = () => {
    const configured = new Set(config.pools.map(p => p.symbol));
    return [...config.pools, ...store.getState('discovered_pools', []).filter(p => !configured.has(p.symbol))];
  };
  const health = (name, error, at) => {
    const h = store.getState('health', {});
    h[name] = error ? { ok: false, at, error: String(error.message ?? error).slice(0, 300) } : { ok: true, at };
    store.setState('health', h);
    if (error) log(`[harness] ${name} failed: ${h[name].error}`);
  };
  async function step(name, at, fn) {
    try { const r = await fn(); health(name, null, at); return r; } catch (failure) { health(name, failure, at); return null; }
  }
  function recordResearchObservations(observations, at) {
    store.record(observations);
    if (researchArchive) {
      try { const result = researchArchive.record(observations); health('research_archive', result.rejected ? new Error(`${result.rejected} observations lacked valid timing or data`) : null, at); }
      catch (failure) { health('research_archive', failure, at); }
    }
  }

  async function collect(at) {
    const clock = etClock(at);
    if (!catalog || at - catalogAt > 240) {
      const c = await step('catalog', at, () => collectCatalog({ fetchImpl, now, source: config.sources.assets }));
      if (c) { catalog = c; catalogAt = at; }
    }
    // Daily refresh first: pools it discovers must get quotes and pool state in this same cycle.
    const cfgM = config.signals.momentum_6_1;
    if (clock.dow >= 1 && clock.dow <= 5 && clock.minutes >= cfgM.rebalance_after_min - 5 && store.getState('last_daily_date') !== clock.date && catalog) {
      const universe = [...new Set([...catalog.values()].map(i => i.symbol))].filter(s => !cfgM.exclude_symbols.includes(s));
      log(`[harness] daily refresh: momentum for ${universe.length} symbols, Thelma, pool discovery`);
      const mom = await step('momentum', at, () => collectMomentum({ fetchImpl, now, symbols: universe, base: config.sources.yahoo_chart, paceMs, sleep }));
      if (mom) { store.record(mom.observations); if (mom.failed.length) log(`[harness] momentum unavailable for ${mom.failed.length}: ${mom.failed.slice(0, 6).join('; ')}`); }
      const th = await step('thelma', at, () => collectThelma({ fetchImpl, now, source: config.sources.thelma_targets }));
      if (th) store.record(th);
      // Discovery must see the momentum rows fetched during this refresh, i.e. as of now, not the tick start.
      await step('pool_discovery', at, () => discoverPools(now()));
      store.prune(['quote', 'pool', 'stock_flow_15m'], at - config.retention_days * DAY);
      store.setState('last_daily_date', clock.date);
      if (!catalog || now() - catalogAt > 240) {
        const c = await step('catalog', at, () => collectCatalog({ fetchImpl, now, source: config.sources.assets }));
        if (c) { catalog = c; catalogAt = now(); }
      }
    }
    const held = [...broker.positions().keys()];
    const symbols = [...new Set([...pools().map(p => p.symbol), ...held])];
    if (catalog) {
      const quotes = await step('quotes', at, () => collectQuotes({ fetchImpl, now, catalog, symbols }));
      if (quotes) recordResearchObservations(quotes, at);
    }
    const poolObs = await step('pools', at, () => collectPools({ rpc, pools: pools(), now }));
    if (poolObs) recordResearchObservations(poolObs, at);
    if (config.sources.stock_flow) {
      const flow = await step('stock_flow', at, () => collectStockFlow({ fetchImpl, now, source: config.sources.stock_flow, pools: pools() }));
      if (flow?.length) recordResearchObservations(flow, at);
    }

    const futuresWindow = (clock.dow === 5 && clock.minutes >= 15 * 60 + 30 && clock.minutes <= 20 * 60 + 30)
      || (clock.dow === 0 && clock.minutes >= 17 * 60 + 30 && clock.minutes <= 21 * 60);
    const lastFut = store.getState('last_futures_at', 0);
    if ((futuresWindow && at - lastFut >= 300) || at - lastFut >= DAY) {
      const symbols = [...new Set(Object.values(config.futures_map))];
      const fut = await step('futures', at, () => collectFutures({ fetchImpl, now, symbols, base: config.sources.yahoo_chart }));
      if (fut) { store.record(fut); store.setState('last_futures_at', at); }
    }
  }

  /**
   * Finds USDG pools for top-quintile momentum names without one (GeckoTerminal, reserve-ranked). A name is marked
   * tried only on a definite answer (liquid pool, illiquid pool, or none); rate-limited lookups retry next refresh.
   */
  async function discoverPools(at) {
    const cfgM = config.signals.momentum_6_1;
    const wait = sleep ?? (ms => new Promise(r => setTimeout(r, ms)));
    const ranked = store.keys('momentum', at, at - 5 * DAY).map(k => store.asOf('momentum', k, at)).filter(o => o?.fresh)
      .sort((a, b) => b.value.m6_1_pct - a.value.m6_1_pct);
    const top = ranked.slice(0, Math.ceil(ranked.length * cfgM.universe_quantile)).map(o => o.key);
    const known = new Set(pools().map(p => p.symbol));
    const found = store.getState('discovered_pools', []), tried = store.getState('discovery_tried', {});
    let rateLimited = 0, illiquid = [];
    for (const symbol of top.filter(s => !known.has(s) && !(tried[s]?.at > at - 7 * DAY)).slice(0, cfgM.discover_pools_max)) {
      const issuer = [...catalog.values()].find(i => i.symbol === symbol);
      if (!issuer) continue;
      let pool, error = null;
      for (let attempt = 0; attempt < 2; attempt++) {
        try { pool = await discoverUsdgPool({ fetchImpl, token: issuer.address }); error = null; break; }
        catch (failure) { error = failure; if (!/HTTP 429/.test(failure.message) || attempt) break; if (paceMs) await wait(60_000); }
      }
      if (error) {
        log(`[harness] discovery ${symbol}: ${error.message}`);
        if (/HTTP 429/.test(error.message) && ++rateLimited >= 3) { log('[harness] discovery paused after 3 rate-limited lookups; rest retried next refresh'); break; }
      } else {
        rateLimited = 0;
        if (pool && pool.reserve_usd >= cfgM.min_pool_reserve_usd) found.push({ symbol, ...pool, source: 'geckoterminal', discovered_at: at });
        else if (pool) illiquid.push(`${symbol} $${Math.round(pool.reserve_usd)}`);
        tried[symbol] = { at, result: pool ? (pool.reserve_usd >= cfgM.min_pool_reserve_usd ? 'liquid' : 'illiquid') : 'none' };
      }
      if (paceMs) await wait(Math.max(paceMs, 5000));
    }
    if (illiquid.length) log(`[harness] discovery: USDG pools below $${cfgM.min_pool_reserve_usd} reserve not registered: ${illiquid.join(', ')}`);
    store.setState('discovered_pools', found); store.setState('discovery_tried', tried);
    return found.length;
  }

  function note(at, n) {
    const key = `note:${n.signal}:${n.symbol}:${n.status}`;
    if (at - store.getState(key, -Infinity) < 900) return;
    store.setState(key, at);
    store.decide({ at, signal: n.signal, key: n.symbol, action: 'none', status: n.status, reasons: n.reasons, inputs: n.inputs ?? [], detail: n.detail ?? {} });
  }

  async function tick() {
    // Collect first, then decide as of the moment collection finished: decisions see this cycle's data and
    // nothing fetched later.
    await collect(now());
    const at = now(), clock = etClock(at);
    const positions = broker.positions();
    let view = broker.portfolio(at, clock.date);
    const ctx = { store, at, config, positions, pools: pools() };
    const sr = sundayReopen(ctx), ah = afterHoursDropExit(ctx);
    // The monthly rebalance waits for today's refresh (momentum + pool discovery) so it never consumes the month
    // on yesterday's snapshot or before candidate pools are known.
    const refreshedToday = store.getState('last_daily_date') === clock.date;
    const mo = refreshedToday ? momentumRebalance({ ...ctx, lastRebalanceMonth: store.getState('momentum_last_rebalance_month') })
      : { proposals: [], notes: [], rebalanced: false };
    const proposals = [...sr.proposals, ...ah.proposals, ...mo.proposals];
    const seenSell = new Set();
    const ordered = [...proposals.filter(p => p.side === 'sell' && !seenSell.has(p.symbol) && seenSell.add(p.symbol)), ...proposals.filter(p => p.side === 'buy')];
    const results = [];
    let momentumFilled = 0;
    for (const p of ordered) {
      if (p.side === 'buy' && p.signal === 'momentum_6_1' && momentumFilled >= (mo.slots ?? 0)) continue; // slots full; lower-ranked candidates unused
      let inputs = [...(p.inputs ?? [])], reasons = [p.reason];
      if (p.side === 'buy') {
        const gates = entryGates({ store, at, config, symbol: p.symbol, weekend: Boolean(p.weekend) });
        inputs = [...inputs, ...gates.inputs]; reasons = [...reasons, ...gates.notes];
        if (gates.vetoes.length) {
          store.decide({ at, signal: p.signal, key: p.symbol, action: p.side, status: 'vetoed', reasons: [...reasons, ...gates.vetoes], inputs, detail: p.detail ?? {} });
          results.push({ ...p, status: 'vetoed', reasons: gates.vetoes }); continue;
        }
      }
      const pool = store.asOf('pool', p.symbol, at);
      if (pool) inputs.push(pool.id);
      const approval = evaluateOrder({ proposal: p, portfolio: view, pool, limits: config.limits, at });
      if (approval.status !== 'approved') {
        store.decide({ at, signal: p.signal, key: p.symbol, action: p.side, status: 'rejected', reasons: [...reasons, ...approval.reasons], inputs, detail: p.detail ?? {} });
        results.push({ ...p, status: 'rejected', reasons: approval.reasons }); continue;
      }
      const decisionId = store.decide({ at, signal: p.signal, key: p.symbol, action: p.side, status: 'approved', reasons: [...reasons, ...approval.reasons], inputs,
        detail: { ...(p.detail ?? {}), preview: approval.preview } });
      try {
        const fill = broker.fill({ at, decisionId, proposal: p, approval, pool, quote: store.asOf('quote', p.symbol, at) });
        results.push({ ...p, status: 'filled', fill });
        if (p.side === 'buy' && p.signal === 'momentum_6_1') momentumFilled++;
        log(`[harness] PAPER ${p.side.toUpperCase()} ${p.symbol} $${fill.usd.toFixed(0)} @ ${fill.avg_price.toFixed(2)} (impact ${fill.impact_bps.toFixed(0)} bps) — ${p.reason}`);
      } catch (failure) {
        store.decide({ at, signal: p.signal, key: p.symbol, action: p.side, status: 'fill_failed', reasons: [failure.message], inputs, detail: {} });
        results.push({ ...p, status: 'fill_failed', reasons: [failure.message] });
      }
      view = broker.portfolio(at, clock.date);
    }
    if (mo.rebalanced) store.setState('momentum_last_rebalance_month', clock.month);
    for (const n of [...sr.notes, ...ah.notes, ...mo.notes]) note(at, n);
    if (at - store.getState('last_snapshot_at', -Infinity) >= 300 || results.some(r => r.status === 'filled')) {
      broker.snapshot(at, view); store.setState('last_snapshot_at', at);
    }
    if (researchReportPath) {
      try {
        const report = readPublicResearch(researchReportPath, { now: at });
        const candidates = report.catalog?.length ? report.catalog : report.selection ? [report.selection] : [];
        const forward = candidates.map(selection => monitorResearch(store, { ...report, selection }, at)).filter(Boolean);
        if (forward.length) publishForward(researchReportPath, forward);
      } catch (failure) { log(`[harness] research monitor failed: ${failure.message}`); }
    }
    if (researchCatalogPath) {
      try { monitorCatalog(store, researchCatalogPath, at); }
      catch (failure) { log(`[harness] catalog monitor failed: ${failure.message}`); }
    }
    return { at, session: session(at), equity: view.equity, cash: view.cash, positions: view.positions.size, results };
  }

  function report(at = now()) {
    const view = broker.portfolio(at, etClock(at).date), start = broker.startingCash();
    const decisions = store.decisions(0), counts = {};
    for (const d of decisions) { const k = `${d.signal}/${d.status}`; counts[k] = (counts[k] ?? 0) + 1; }
    const freshness = {};
    for (const kind of ['quote', 'pool', 'futures', 'momentum', 'thelma']) {
      const keys = store.keys(kind, at, at - 10 * DAY);
      const rows = keys.map(k => store.asOf(kind, k, at)).filter(Boolean);
      freshness[kind] = { keys: keys.length, fresh: rows.filter(r => r.fresh).length, newest_age_s: rows.length ? Math.round(Math.min(...rows.map(r => r.age_s))) : null };
    }
    return { at, session: session(at), starting_cash: start, equity: view.equity, cash: view.cash,
      return_pct: (view.equity / start - 1) * 100, drawdown_pct: (view.equity / view.peak_equity - 1) * 100,
      positions: [...view.positions.values()].map(p => ({ symbol: p.symbol, signal: p.signal, qty: p.qty, cost_usd: p.cost_usd, value: p.value, mark: p.mark })),
      pnl_by_signal: broker.pnlBySignal(view), decision_counts: counts, fills: broker.fills(), data_freshness: freshness,
      health: store.getState('health', {}), signal_registry: SIGNAL_REGISTRY };
  }

  return { tick, report, broker, pools };
}

function printReport(r) {
  const usd = v => (v == null ? 'n/a' : `$${v.toFixed(2)}`);
  console.log(`Paper harness report — ${new Date(r.at * 1000).toISOString()} (${r.session})`);
  console.log(`Equity ${usd(r.equity)} from ${usd(r.starting_cash)} (${r.return_pct.toFixed(2)}%), cash ${usd(r.cash)}, drawdown ${r.drawdown_pct.toFixed(2)}%`);
  console.log('Open positions:'); if (!r.positions.length) console.log('  none');
  for (const p of r.positions) console.log(`  ${p.symbol} [${p.signal}] qty ${p.qty.toFixed(4)} cost ${usd(p.cost_usd)} value ${usd(p.value)} (mark: ${p.mark?.source})`);
  console.log('P&L by signal:'); if (!Object.keys(r.pnl_by_signal).length) console.log('  no fills yet');
  for (const [s, v] of Object.entries(r.pnl_by_signal)) console.log(`  ${s}: realized ${usd(v.realized_usd)}, unrealized ${usd(v.unrealized_usd)}, closed ${v.closed_trades} (wins ${v.wins}), fees ${usd(v.fees_usd)} — ${SIGNAL_REGISTRY[s]?.status ?? ''}`);
  console.log('Decisions:'); for (const [k, v] of Object.entries(r.decision_counts)) console.log(`  ${k}: ${v}`);
  console.log('Data freshness:'); for (const [k, v] of Object.entries(r.data_freshness)) console.log(`  ${k}: ${v.fresh}/${v.keys} fresh, newest ${v.newest_age_s ?? 'n/a'} s old`);
  const bad = Object.entries(r.health).filter(([, h]) => !h.ok);
  console.log(`Collector health: ${bad.length ? bad.map(([k, h]) => `${k} FAILED (${h.error})`).join('; ') : 'all ok on last attempt'}`);
}

async function main(argv) {
  const [command = 'report', ...rest] = argv;
  const opt = name => { const i = rest.indexOf(`--${name}`); return i >= 0 ? rest[i + 1] : null; };
  let storePath;
  try { storePath = resolveStorePath({ explicit: opt('store'), root: dirname(fileURLToPath(import.meta.url)) }); }
  catch (failure) { console.error(`[harness] ${failure.message}`); process.exitCode = 2; return; }
  const store = openHarnessStore(storePath);
  const archivePath = process.env.MARKET_DESK_PIT_DB;
  if (archivePath && resolve(archivePath) === resolve(storePath)) { console.error('[harness] Research archive must use a separate path.'); store.close(); process.exitCode = 2; return; }
  const researchArchive = archivePath && ['tick', 'run'].includes(command) ? openResearchPitStore(resolve(archivePath)) : null;
  const researchReportPath = process.env.MARKET_DESK_PUBLIC_RESEARCH || new URL("./runtime/research-public.json", import.meta.url);
  const config = { ...DEFAULT_HARNESS_CONFIG, sources: { ...DEFAULT_HARNESS_CONFIG.sources,
    stock_flow: process.env.MARKET_DESK_STOCK_FLOW_URL ?? 'http://127.0.0.1:8123/api/stocks/flow?hours=1' } };
  const harness = createHarness({ store, researchReportPath, researchCatalogPath: join(deskHome(), 'research.sqlite'), researchArchive, config });
  const stop = () => { researchArchive?.close(); store.close(); process.exit(0); };
  process.on('SIGINT', stop); process.on('SIGTERM', stop);
  if (command === 'tick') console.log(JSON.stringify(await harness.tick(), null, 1));
  else if (command === 'run') {
    const until = opt('until') ? Date.parse(opt('until')) / 1000 : Infinity;
    console.log(`[harness] paper trading loop started; store ${storePath}; no keys, no transactions`);
    while (Date.now() / 1000 < until) {
      const started = Date.now();
      try { const r = await harness.tick(); if (r.results.length) console.log(JSON.stringify(r.results.map(x => ({ symbol: x.symbol, side: x.side, signal: x.signal, status: x.status })))); }
      catch (failure) { console.log(`[harness] tick failed: ${failure.stack ?? failure.message}`); }
      await new Promise(r => setTimeout(r, Math.max(1000, DEFAULT_HARNESS_CONFIG.cycle_seconds * 1000 - (Date.now() - started))));
    }
  } else if (command === 'report') printReport(harness.report());
  else { console.error(`unknown command ${command}`); process.exitCode = 2; }
  researchArchive?.close(); store.close();
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) await main(process.argv.slice(2));
