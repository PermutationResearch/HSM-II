// Desk extensions (2026-11-08): the research tools that keep state in the workspace home (jobs, stored series,
// hypotheses, watches and schedules, ideas, pins, source health) plus run_code, the launcher and load_playbook,
// assembled once per server. The server adds `tools()` to each turn beside researchTools() and passes its own tool
// list in (`hostTools`) so schedules, run_code and idea scans can call read-only research tools; everything here
// writes under `home` only. A host adds its own capabilities through `extensions`: watch probes for its own kinds
// (with the price each is graded on), idea scanners, desk summaries, and tools that need the watch desk or the trigger
// record; nothing here imports the host.
import { createJobRunner } from './job-runner.mjs';
import { createSeriesDesk } from '../series/series-desk.mjs';
import { createSeriesResearch } from '../series/series-research.mjs';
import { scoreRule } from '../series/series-compute.mjs';
import { createWatchDesk } from './watch-desk.mjs';
import { createIdeaDesk } from './idea-desk.mjs';
import { createMemoryDesk } from './memory-desk.mjs';
import { createCodeRunner } from './code-runner.mjs';
import { createSourceHealth } from './source-health.mjs';
import { createLauncher } from './launcher.mjs';
import { createEvidenceStore } from './evidence-store.mjs';
import { createHandoffs } from './handoff.mjs';
import { createTriggerReputation } from './trigger-reputation.mjs';
import { labelStats, ruleSearch, backtest, regimes } from '../series/series-compute.mjs';
import { PLAYBOOKS, playbookMessage } from './playbooks.mjs';
import { GROUPS } from './tool-map.mjs';
import { createCoinbase } from '../sources/coinbase/coinbase.mjs';
import { createBinance, binanceSymbol } from '../sources/binance/binance.mjs';
import { createFrankfurter } from '../sources/frankfurter/frankfurter.mjs';
import { createFred, FRED_NAMES } from '../sources/fred/fred.mjs';
import { createYahooChart } from '../sources/yahoo-chart/yahoo-chart.mjs';
import { createHyperliquidCandles } from '../sources/hyperliquid-candles/hyperliquid-candles.mjs';
import { createHyperliquidPerps } from '../sources/hyperliquid-perps/hyperliquid-perps.mjs';
import { createBackpackPerps } from '../sources/backpack-perps/backpack-perps.mjs';
import { createOkxLiquidations } from '../sources/okx-liquidations/okx-liquidations.mjs';
import { createKalshi } from '../sources/kalshi/kalshi.mjs';
import { createMarketData } from '../sources/market-data/market-data.mjs';
import { createAave } from '../sources/aave/aave.mjs';
import { createMorpho } from '../sources/morpho/morpho.mjs';
import { createPolymarketGamma } from '../sources/polymarket-gamma/polymarket-gamma.mjs';
import { createRobinhoodChain } from '../sources/robinhood-chain/robinhood-chain.mjs';
import { createDeskMcp } from '../sources/desk-mcp/desk-mcp.mjs';
import { createSolanaToken } from '../sources/solana-token/solana-token.mjs';
import { createDexscreener } from '../sources/dexscreener/dexscreener.mjs';
import { createDefillamaProtocols } from '../sources/defillama-protocols/defillama-protocols.mjs';
import { createNasdaqCalendar } from '../sources/nasdaq-calendar/nasdaq-calendar.mjs';
import { createThelma } from '../sources/thelma/thelma.mjs';
import { createCoinalyze } from '../sources/coinalyze/coinalyze.mjs';
import { createBundesbank } from '../sources/bundesbank/bundesbank.mjs';
import { createStoxx } from '../sources/stoxx/stoxx.mjs';
import { createBitview } from '../sources/bitview/bitview.mjs';
import { createThalex } from '../sources/thalex/thalex.mjs';
import { createDeribit } from '../sources/deribit/deribit.mjs';
import { createBgeometrics } from '../sources/bgeometrics/bgeometrics.mjs';
import { createCexFunding } from '../sources/cex-funding/cex-funding.mjs';
import { createTftcEtfFlows } from '../sources/tftc-etf-flows/tftc-etf-flows.mjs';

// Desk tools that only read. Everything else here writes to the home or starts work, so schedules and run_code
// cannot call it.
const DESK_READS = new Set(['get_series', 'series_status', 'quality_check', 'series_label_stats', 'series_score_rule', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'list_hypotheses',
  'job_status', 'list_watches', 'watch_status', 'list_ideas', 'market_pulse', 'recall_runs', 'list_pins', 'read_pin', 'desk_state', 'launcher_search', 'load_playbook', 'source_health', 'zoom_evidence', 'handoff_packet', 'trigger_reputation']);

// Kline interval (minutes) used to measure a horizon's base rate: the largest that divides the horizon.
const BASE_INTERVALS = [[1440, '1d'], [240, '4h'], [60, '1h'], [15, '15m'], [5, '5m'], [1, '1m']];
const binanceOf = asset => { try { return binanceSymbol(String(asset ?? '').replace(/-USDC?$/i, '')); } catch { return null; } };

export function createDeskExtensions({ home, hostTools = () => [], cards = () => null, fetchImpl = fetch, now = () => Date.now(), extensions = {}, hedgeRead = null, yahoo = createYahooChart({fetchImpl,now}) }) {
  const r = { fetchImpl, now };
  const coinbase = createCoinbase(r), binance = createBinance(r), ecb = createFrankfurter(r), fred = createFred(r), hyperliquid = createHyperliquidCandles(r);
  const hlPerps = createHyperliquidPerps(r), backpack = createBackpackPerps(r), okx = createOkxLiquidations(r), kalshi = createKalshi(r), marketData = createMarketData(), aave = createAave(r), morpho = createMorpho(r), gamma = createPolymarketGamma(r);
  const rhChain = createRobinhoodChain(r), desk = createDeskMcp({ fetchImpl }), solana = createSolanaToken(r), dex = createDexscreener(r), llama = createDefillamaProtocols(r), nasdaq = createNasdaqCalendar(r), thelma = createThelma(r), coinalyze = createCoinalyze(r), bundesbank = createBundesbank(r), stoxx = createStoxx(r), bitview = createBitview(r);

  const jobs = createJobRunner({ home, now });
  const evidence = createEvidenceStore({ home, now });
  const deribit = createDeribit(r);   // one instance: it remembers each day's skew, so six deltas share one set of reads
  const bgeometrics = createBgeometrics(r);   // one instance: it keeps each file for an hour (10 requests an hour, keyless)
  const series = createSeriesDesk({ home, jobs, now, hedgeRead, fredIds: Object.keys(FRED_NAMES),
    readers: { coinbase: a => coinbase.candles(a), binance: a => binance.klines(a), ecb: a => ecb.rates(a), fred: a => fred.series(a), yahoo: a => yahoo.chart(a), hyperliquid: a => hyperliquid(a),
      bundesbank: a => bundesbank.series(a), stoxx: a => stoxx.series(a), bitview: (names, days) => bitview.daily(names, days), thalex: a => createThalex(r).skewHistory(a), funding: a => createCexFunding(r).funding(a), deribit: a => deribit.dailyCloses(a), deribit_skew: a => deribit.optionSkew(a), bybit: a => createCexFunding(r).openInterest(a), bgeometrics: a => bgeometrics.daily(a), tftc: a => createTftcEtfFlows(r).flows(a), coinmetrics: a => marketData.coinMetrics(a), coinalyze: a => coinalyze.liquidations(a) } });
  const research = createSeriesResearch({ load: a => series.load(a), db: series.db, now });

  let own = [];
  const allTools = () => [...hostTools(), ...own];
  const readOnlyTools = () => [...hostTools().filter(t => t.annotations?.readOnlyHint === true).map(t => t.name), ...own.filter(t => DESK_READS.has(t.name)).map(t => t.name)];
  async function runTool(name, args, signal) {
    const tool = allTools().find(t => t.name === name);
    if (!tool) throw new Error(`Unknown research tool ${name}`);
    return tool.handler(args ?? {}, { signal });
  }

  // One number per kind: what a watch measures and an idea is tracked against.
  async function price({ asset, series_kind = 'crypto' }) {
    const a = String(asset ?? '').trim();
    if (series_kind === 'perp') return (await hlPerps.openInterest({ coin: a })).mark_price;
    if (series_kind === 'equity') return (await yahoo.chart({ symbol: a, days: 7 })).last_price;
    if (series_kind === 'fx') return (await ecb.rates({ pair: a, days: 10 })).rows.at(-1)?.close;
    if (series_kind === 'rate') return (await fred.series({ id: a, days: 30 })).rows.at(-1)?.close;
    return (await coinbase.ticker({ product: a })).price;
  }
  const midpoint = book => (Number.isFinite(book?.midpoint) ? book.midpoint : null);
  const probes = {
    price,
    funding: async ({ coin }) => { const f = await hlPerps.funding({ coin, days: 1 }); return Number.isFinite(f.current?.rate) ? f.current.rate * 8760 : null; },
    kalshi: async ({ ticker }) => midpoint(await kalshi.book({ ticker })),
    polymarket: async ({ token_id }) => midpoint(await marketData.polymarketBook({ token_id })),
    divergence: async ({ ticker, token_id }) => { const [k, p] = await Promise.all([kalshi.book({ ticker }), marketData.polymarketBook({ token_id })]); return midpoint(k) !== null && midpoint(p) !== null ? (midpoint(k) - midpoint(p)) * 100 : null; },
    rule: async ({ asset, series_kind, rule }) => { const s = await series.load({ asset, kind: series_kind, days: 400 }); return scoreRule(s.rows, { rule }).firing_now ? 1 : 0; },
  };
  // What a watch alert is graded on: a Binance price where the watched thing has one (crypto, perps, funding, a crypto
  // rule, any spec naming a symbol), else a live re-reading of the watch's own measurement within tolerance.
  const refOf = w => {
    const own = extensions.refOf?.(w);
    if (own !== undefined) return own;
    const sym = w.spec.symbol ? binanceOf(w.spec.symbol) : ['price', 'rule'].includes(w.kind) && ['crypto', 'perp', undefined].includes(w.spec.series_kind) ? binanceOf(w.spec.asset) : w.kind === 'funding' ? binanceOf(w.spec.coin) : null;
    return sym ? { binance: sym } : { probe: { kind: w.kind, spec: w.spec } };
  };
  const allProbes = { ...probes, price: ({ asset, series_kind }) => price({ asset, series_kind }), ...(extensions.probes ?? {}) };
  const histories = new Map();
  const reputation = createTriggerReputation({ home, now,
    priceAt: (ref, at) => binance.priceAt({ symbol: ref.binance, at }),
    live: async ref => (ref.probe && allProbes[ref.probe.kind] ? allProbes[ref.probe.kind](ref.probe.spec) : null),
    history: async (ref, minutes) => {
      if (!ref.binance) return null;
      const [step, interval] = BASE_INTERVALS.find(([m]) => minutes % m === 0) ?? [1, '1m'], key = `${ref.binance}:${minutes}`, hit = histories.get(key);
      if (hit && now() - hit.at < 6 * 3600_000) return hit.closes;
      const every = minutes / step, s = await binance.klines({ symbol: ref.binance, interval, days: Math.min(Math.ceil(every * step * 300 / 1440), 365) });
      const closes = s.rows.map(r => r.close).filter((_, i, a) => (a.length - 1 - i) % every === 0);
      histories.set(key, { at: now(), closes });
      return closes;
    } });
  const watches = createWatchDesk({ home, jobs, probes: allProbes, runTool, readOnlyTools, now, reputation, refOf });
  // A decision is graded on the Binance minute close at its review date where the asset has one, else live in tolerance.
  const priceAt = async ({ asset, series_kind }, at) => { const sym = ['crypto', 'perp'].includes(series_kind) ? binanceOf(asset) : null; return sym ? binance.priceAt({ symbol: sym, at }) : null; };
  const ideas = createIdeaDesk({ home, now, research, price, priceAt,
    scanners: { ...(extensions.ideaScanners ?? {}), predictedFundings: () => hlPerps.predictedAll(), contexts: () => hlPerps.contexts(), lending: () => runTool('compare_lending', { asset: 'USDC', chains: ['ethereum', 'base', 'arbitrum'] }), divergence: () => runTool('divergence_scan', { limit: 25 }), topPrediction: () => runTool('top_prediction_markets', { venue: 'polymarket', limit: 3 }) },
    summaries: () => ({ ...watches.summary() }), reputation: name => reputation.lookup(name) });
  const summaries = () => {
    const c = cards()?.list?.({}) ?? null, running = jobs.list({ limit: 50 }).filter(j => j.status === 'running' || j.status === 'queued');
    return { series: series.status().series.length, jobs_running: running.length, jobs: running.slice(0, 5).map(j => j.label), ...watches.summary(), ...ideas.summary(), ...(extensions.summaries?.() ?? {}), hypotheses: research.list().hypotheses.length, cards: c ? c.cards.length : null, dashboards: c ? c.dashboards.length : null };
  };
  const memory = createMemoryDesk({ home, now, summaries, evidence });
  const code = createCodeRunner({ runTool, readOnlyTools, now, evidence });
  const NVDA = '0xd0601ce157db5bdc3162bbac2a2c8af5320d9eec', USDC_SOL = 'EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v';
  const health = createSourceHealth({ home, now, probes: {
    hyperliquid: () => hlPerps.openInterest({ coin: 'BTC' }), backpack: () => backpack.openInterest({ symbol: 'BTC' }), okx: () => okx.liquidations({ underlying: 'BTC', limit: 5 }), coinbase: () => coinbase.ticker({ product: 'BTC-USD' }),
    binance: () => binance.bookTicker({ symbol: 'BTCUSDT' }), ecb: () => ecb.rates({ pair: 'USD/JPY', days: 10 }), fred: () => fred.series({ id: 'DGS10', days: 14 }), yahoo: () => yahoo.chart({ symbol: 'SPY', days: 7 }),
    kalshi: () => kalshi.closing({ hours: 2, limit: 1 }), polymarket: () => gamma.top({ limit: 1 }), aave: () => aave.reserves({ chains: ['ethereum'], asset: 'USDC' }), morpho: () => morpho.markets({ chain: 'robinhood', limit: 1 }),
    robinhood_rpc: () => rhChain.meta(NVDA), desk_collector: () => desk.callTool('get_chain_status', {}), solana: () => solana.token({ mint: USDC_SOL }), dexscreener: () => dex.pairs({ token: USDC_SOL, chain: 'solana', limit: 1 }),
    defillama: () => llama.protocol({ name: 'aave' }), nasdaq: () => nasdaq.earnings({ days: 4, limit: 1 }), thelma: () => thelma.panel({ limit: 1 }), coinmetrics: () => marketData.coinMetrics({ asset: 'btc', metrics: ['AdrActCnt'], limit: 2 }) } });

  const launcher = createLauncher({ tools: allTools, collections: () => {
    const items = [], c = cards()?.list?.({});
    for (const p of PLAYBOOKS) {
      items.push({ type: 'playbook', id: p.id, title: p.title, detail: p.description.slice(0, 200), action: { tool: 'load_playbook', args: { id: p.id } } });
      for (const c of p.commands) items.push({ type: 'command', id: `${p.id}:${c.name}`, title: `${p.title}: ${c.name}`, detail: c.description, action: { tool: 'load_playbook', args: { id: p.id } } });
    }
    if (c) { for (const d of c.dashboards) items.push({ type: 'dashboard', id: d.name, title: d.name, detail: `${d.cards} cards`, action: { tool: 'list_cards', args: { dashboard: d.name } } }); for (const k of c.cards) items.push({ type: 'card', id: k.id, title: k.title, detail: `${k.source} card${k.dashboard ? ` on ${k.dashboard}` : ''}`, action: { card_id: k.id } }); }
    items.push(...series.catalogSearch());
    for (const s of series.status().series) items.push({ type: 'series', id: s.series_id, title: `${s.symbol} ${s.interval}`, detail: `${s.rows} stored rows from ${s.source}`, action: { tool: 'get_series', args: { series_id: s.series_id } } });
    for (const w of watches.listWatches().watches) items.push({ type: 'watch', id: w.id, title: w.name, detail: `${w.kind} watch, last ${w.last_value ?? '—'}`, action: { tool: 'watch_status', args: { id: w.id } } });
    for (const i of ideas.openIdeas()) items.push({ type: 'idea', id: i.id, title: i.title, detail: 'saved idea', action: { tool: 'decay_check', args: { id: i.id } } });
    for (const h of research.list().hypotheses) items.push({ type: 'hypothesis', id: h.id, title: h.statement, detail: h.rule, action: { tool: 'grade_hypothesis', args: { id: h.id } } });
    for (const p of memory.listPins().pins) items.push({ type: 'pin', id: p.id, title: p.title, detail: `${p.tool} pinned`, action: { tool: 'read_pin', args: { id: p.id } } });
    return items;
  } });
  const playbookTool = { name: 'load_playbook', description: 'Load one of the desk\'s playbooks by id (its steps, how to answer, and the tool groups it uses), or list them without an id. Use when a question matches a playbook that was not picked up automatically.',
    inputSchema: { type: 'object', properties: { id: { type: 'string', enum: PLAYBOOKS.map(p => p.id) } }, additionalProperties: false },
    handler: ({ id } = {}) => { if (!id) return { kind: 'playbooks', playbooks: PLAYBOOKS.map(p => ({ id: p.id, title: p.title, description: p.description, groups: p.groups, commands: p.commands.map(c => c.name) })) }; const p = PLAYBOOKS.find(x => x.id === id); return { kind: 'playbook', id: p.id, title: p.title, groups: p.groups, group_titles: p.groups.map(g => GROUPS.find(x => x.id === g)?.title).filter(Boolean), guidance: playbookMessage(p), note: 'Call load_tools with these groups if their tools are not shown yet.' }; } };

  const hosted = extensions.tools?.({ watches, reputation }) ?? [];
  const base = (turn = {}) => [...series.tools(), ...research.tools(), ...jobs.tools(), ...watches.tools(), ...reputation.tools(), ...hosted, ...ideas.tools(), ...memory.tools(turn), ...health.tools(), ...launcher.tools(), ...evidence.tools(), playbookTool];
  const handoffs = createHandoffs({ home, evidence, now, desk: { watches, research, memory, jobs, compute: { labelStats, ruleSearch, backtest, regimes } } });
  own = [...base(), ...handoffs.tools(), ...code.tools()];
  // Per turn: run_code reports each inner call into the turn's progress rows as it happens (emit), so a computed
  // result never arrives from nowhere.
  // Per turn: the question and a judge gate recall.
  const tools = ({ emit, question, judge, threadId } = {}) => (emit || question || threadId ? [...base({ question, judge }), ...handoffs.tools({ threadId }), ...code.tools({ emit })] : own);
  return { jobs, series, research, watches, reputation, ideas, memory, code, health, launcher, evidence, handoffs, runTool, readOnlyTools, summaries, tools, start: () => watches.start(),
    close: () => { watches.close(); reputation.close(); ideas.close(); memory.close(); health.close(); evidence.close(); handoffs.close(); series.close(); jobs.close(); } };
}
