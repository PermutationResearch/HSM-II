#!/usr/bin/env node
// Capability benchmark for Research Chat: asks a running workspace one realistic, read-only question per tool group
// (and one two-turn follow-up), exactly as the chat page does (POST <workspace>/ask, NDJSON events), then grades each
// turn from its events and its stored trace: tools run and their errors, evidence returned, visuals drawn, the answer,
// the claim check, and time. Each question opens its own conversation, so the turns show in the chat's sidebar.
//
//   BENCH_URL=http://127.0.0.1:4320/<token>/ node scripts/research/capability-bench.mjs [--only id,id] [--provider codex]
//
// Read-only on purpose: no question asks to save, watch, schedule or trade, because the workspace may share the
// owner's real research home. Results: <home>/evals/capability-bench-<time>.json and a summary on stdout.
// This is a smoke benchmark, not the owner's golden suite (eval/), and it writes nothing the critic reads.
import { randomUUID } from 'node:crypto';
import { mkdirSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { RENDERER_CATALOG } from '../../../research/ui/renderer-catalog.mjs';

// `tools`: at least one of these should run. `visual`: the turn should draw a chart or card visual.
export const CASES = [
  { id: 'markets-compare', group: 'markets', question: 'Compare BTC, ETH and SOL performance over the last 30 days.', tools: ['compare_crypto_assets', 'get_coingecko_history', 'research_free_crypto'], visual: true },
  { id: 'markets-venues', group: 'markets', question: 'What is the BTC price on Coinbase, Kraken, Binance and Hyperliquid right now, and the spread between them?', tools: ['compare_venue_prices', 'get_coingecko_quotes'] },
  { id: 'markets-macro', group: 'markets', question: 'Show me the macro board: rates, the dollar, oil and gold.', tools: ['get_macro_board'], visual: true },
  { id: 'markets-depth', group: 'markets', question: 'Show the BTC order book depth on Backpack.', tools: ['get_backpack_depth'], visual: true },
  { id: 'options-chain', group: 'options', question: 'Show the BTC options chain on Deribit for the nearest monthly expiry.', tools: ['option_chain'], visual: true },
  { id: 'options-skew', group: 'options', question: 'What is BTC 25-delta skew across tenors on Deribit right now?', tools: ['vol_skew', 'volatility_explorer'] },
  { id: 'options-term', group: 'options', question: 'Show the ETH implied volatility term structure on Thalex.', tools: ['vol_term_structure', 'volatility_explorer'], visual: true },
  { id: 'options-payoff', group: 'options', question: 'Price a BTC put spread on Deribit: long the 55000 put and short the 50000 put for the Dec 25 expiry, and show the payoff.', tools: ['options_payoff'], visual: true },
  { id: 'options-oi', group: 'options', question: 'Where is BTC options open interest concentrated, and where is max pain?', tools: ['options_open_interest'], visual: true },
  { id: 'options-dvol', group: 'options', question: 'Show BTC DVOL history for the last 90 days.', tools: ['dvol_history', 'options_historical_metrics'], visual: true },
  { id: 'perps-funding', group: 'perps', question: 'Compare BTC funding rates across venues.', tools: ['compare_funding', 'perp_funding_board', 'get_funding'] },
  { id: 'perps-basis', group: 'perps', question: 'What is the BTC basis between spot and perp on Hyperliquid?', tools: ['basis_check', 'futures_basis'] },
  { id: 'perps-liquidations', group: 'perps', question: 'Show recent BTC liquidations.', tools: ['get_liquidations'] },
  { id: 'flow-state', group: 'flow', question: 'What is the order flow state for ETH right now?', tools: ['flow_state', 'flow_screen'] },
  { id: 'series-quality', group: 'series', question: 'Get the daily BTC close for the last year and check the data quality.', tools: ['get_series', 'quality_check', 'get_coingecko_history', 'backfill_series'] },
  { id: 'series-backtest', group: 'series_research', question: 'Backtest buying BTC when it closes below its 200-day moving average and selling when it closes back above, over the last 5 years.', tools: ['series_backtest', 'run_code'], visual: true },
  { id: 'series-correlation', group: 'series_research', question: 'What is the correlation between BTC and the S&P 500 over the last year?', tools: ['correlation_study', 'run_code'] },
  { id: 'onchain-mvrv', group: 'onchain', question: "What is Bitcoin's MVRV Z-score now and how has it moved this year?", tools: ['bitcoin_chain_metric', 'onchain_metrics', 'search_bitcoin_chain_metrics', 'get_free_crypto_metrics'] },
  { id: 'onchain-solana', group: 'onchain', question: 'Look up the BONK token on Solana: price, liquidity and holders.', tools: ['solana_token', 'token_holders'] },
  { id: 'trenches-board', group: 'trenches', question: 'What is on the pump.fun board right now?', tools: ['pumpfun_board'] },
  { id: 'trenches-large', group: 'trenches', question: 'Show the latest large trades in Robinhood Chain stock tokens.', tools: ['large_trades', 'fomo_tape'] },
  { id: 'equities-vol', group: 'equities', question: "What is NVDA's volatility forecast?", tools: ['get_volatility'] },
  { id: 'equities-earnings', group: 'equities', question: "Show this week's earnings calendar.", tools: ['earnings_calendar'] },
  { id: 'thelma-funds', group: 'equities', question: 'Which hedge funds hold NVDA, and how many of them report puts on it?', tools: ['thelma_positioning'], visual: true },
  { id: 'thelma-fund', group: 'equities', question: "What are Druckenmiller's biggest positions in his latest 13F?", tools: ['thelma_positioning'], visual: true },
  { id: 'thelma-insiders', group: 'equities', question: 'Have insiders been buying or selling AVGO stock lately?', tools: ['thelma_positioning'], visual: true },
  { id: 'thelma-flow-market', group: 'equities', question: 'Which stocks are big investors buying and selling right now in off-exchange (dark pool) flow?', tools: ['thelma_positioning'], visual: true },
  { id: 'thelma-flow', group: 'equities', question: 'What is dark-pool flow saying about AMD stock this week?', tools: ['thelma_positioning'], visual: true },
  { id: 'prediction-top', group: 'prediction', question: 'What are the most traded prediction markets right now?', tools: ['top_prediction_markets'] },
  { id: 'prediction-fed', group: 'prediction', question: 'Compare Polymarket and Kalshi odds on the next Fed rate decision.', tools: ['compare_prediction_venues', 'search_polymarket', 'search_kalshi'] },
  { id: 'prediction-sports', group: 'prediction', question: "Show today's NBA scoreboard.", tools: ['get_sports_scoreboard'] },
  { id: 'news-halts', group: 'news', question: 'Are there any trading halts on Nasdaq today?', tools: ['get_trading_halts'] },
  { id: 'news-headlines', group: 'news', question: 'What are the latest headlines for AAPL?', tools: ['get_ticker_headlines'] },
  { id: 'lending-usdc', group: 'lending', question: 'Compare USDC lending rates on Aave and Morpho.', tools: ['compare_lending', 'list_morpho_markets'] },
  { id: 'ideas-pulse', group: 'ideas', question: 'Give me the market pulse.', tools: ['market_pulse', 'research_market_pulse'] },
  { id: 'catalog-sources', group: 'catalog', question: 'What data sources and catalogs can you research with?', tools: ['list_research_sources', 'list_data_catalog', 'desk_capabilities'] },
  { id: 'present-chart', group: 'present', question: 'Chart ETH daily closes for the last 90 days as a line chart.', tools: ['visualize_data', 'get_coingecko_history', 'get_series', 'research_free_crypto'], visual: true },
  { id: 'desk-code', group: 'desk', question: 'Compute the 30-day realized volatility of BTC from daily closes, showing your calculation.', tools: ['run_code', 'get_series', 'get_coingecko_history', 'coinbase_spot_volatility'] },
  { id: 'hip4-datasets', group: 'hip4', question: 'Which Ironflow datasets are available to research?', tools: ['list_ironflow_datasets'] },
  { id: 'workspace-pulse', group: 'workspace', question: 'Show the research workspace market pulse.', tools: ['research_market_pulse', 'workspace_monitor_status', 'market_pulse'] },
  { id: 'followup-1', group: 'memory', question: 'Get SOL daily closes for the last 180 days.', tools: ['get_series', 'get_coingecko_history', 'research_free_crypto', 'backfill_series'], thread: 'followup' },
  { id: 'followup-2', group: 'memory', question: 'Now backtest a 20/50-day moving-average crossover on that.', tools: ['series_backtest', 'run_code'], visual: true, thread: 'followup' },
];

const VISUAL_EVENTS = new Set(['ui_spec', 'visual_data', 'html_render', 'mcp_app', 'asset_comparison', 'book', 'market', 'macro', 'scenario']);
// A result whose kind has a card renderer is drawn by the chat page from the evidence itself (e.g. series_backtest).
// The catalog lists renderers as an array of entries, each naming its kind (2026-11-21: Object.keys gave indexes).
const CARD_KINDS = new Set(RENDERER_CATALOG.renderers.map(r => r.kind));

function home() {
  return process.env.RESEARCH_HOME || process.env.MARKET_DESK_HOME || join(homedir(), '.market-desk');
}

/** Sends one question as the chat page does and collects its event stream. */
async function ask(base, { question, threadId, history, provider, timeoutMs }) {
  const started = Date.now();
  const origin = new URL(base).origin;
  const response = await fetch(new URL('ask', base), {
    method: 'POST',
    headers: { 'content-type': 'application/json', origin },
    body: JSON.stringify({ message_id: randomUUID(), question, history, thread_id: threadId, provider, attachment: null, ui_state: { items: [] } }),
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) return { http: response.status, error: (await response.text()).slice(0, 300), ms: Date.now() - started, events: [] };
  const events = [];
  let firstEventMs = null, buffer = '';
  const decoder = new TextDecoder();
  for await (const chunk of response.body) {
    buffer += decoder.decode(chunk, { stream: true });
    const lines = buffer.split('\n');
    buffer = lines.pop();
    for (const line of lines) {
      if (!line.trim()) continue;
      firstEventMs ??= Date.now() - started;
      try { events.push(JSON.parse(line)); } catch { /* a partial line is skipped */ }
    }
  }
  return { http: 200, ms: Date.now() - started, firstEventMs, events };
}

function traceFor(id) {
  if (!id) return null;
  try {
    const db = new DatabaseSync(join(home(), 'traces.sqlite'), { readOnly: true });
    const row = db.prepare('select tools, phases, calls, lifecycle, outcome, error, stop_reason from turn_traces where id = ?').get(id);
    db.close();
    if (!row) return null;
    const parse = v => { try { return JSON.parse(v); } catch { return null; } };
    return { tools: parse(row.tools) ?? [], phases: parse(row.phases) ?? {}, calls: parse(row.calls) ?? [], lifecycle: parse(row.lifecycle)?.history ?? [], outcome: row.outcome, error: row.error, stop_reason: row.stop_reason };
  } catch (error) {
    return { unreadable: error.message };
  }
}

function grade(testCase, run) {
  const types = run.events.map(e => e.type);
  const traceId = run.events.find(e => e.type === 'trace')?.id ?? null;
  const trace = traceFor(traceId);
  const toolRuns = trace?.tools ?? run.events.filter(e => e.type === 'evidence').map(e => ({ name: e.name, error: false }));
  const toolNames = [...new Set(toolRuns.map(t => t.name))];
  const toolErrors = toolRuns.filter(t => t.error).map(t => `${t.name}: ${String(t.error_text ?? 'error').slice(0, 120)}`);
  const answer = run.events.findLast(e => e.type === 'answer')?.text ?? '';
  const errors = run.events.filter(e => e.type === 'error').map(e => String(e.text).slice(0, 200));
  const visuals = run.events.filter(e => VISUAL_EVENTS.has(e.type) || (e.type === 'evidence' && (e.data?.presentation_hints || CARD_KINDS.has(e.data?.kind)))).length;
  const expectedTool = !testCase.tools || testCase.tools.some(t => toolNames.includes(t));
  const claims = run.events.find(e => e.type === 'phase' && e.name === 'check')?.claims ?? null;
  const problems = [];
  if (run.http !== 200) problems.push(`HTTP ${run.http}: ${run.error}`);
  // A tool error the model recovered from (it still answered) is a cost, not a failure.
  if (errors.length) problems.push(...errors.map(e => `${answer.trim() ? 'recovered from' : 'error'}: ${e}`));
  if (!answer.trim()) problems.push('no answer');
  if (!expectedTool) problems.push(`expected one of ${testCase.tools.join(', ')}; ran ${toolNames.join(', ') || 'no tools'}`);
  if (testCase.visual && !visuals) problems.push('no visual');
  // Tool errors also arrive as error events, reported above.

  if (/unverified figure|A statement was removed/.test(answer)) problems.push('answer has unverified figures');
  const verdict = run.http !== 200 || !answer.trim() || trace?.outcome === 'error' ? 'fail' : problems.length ? 'partial' : 'pass';
  return {
    id: testCase.id, group: testCase.group, question: testCase.question, verdict, problems,
    tools: toolNames, tool_errors: toolErrors, visuals, answer_chars: answer.length, answer_head: answer.slice(0, 240),
    claims, ms: run.ms, first_event_ms: run.firstEventMs, model_calls: trace?.calls?.length ?? null,
    model_ms: trace?.phases?.model ?? null, fetch_ms: trace?.phases?.fetch ?? null,
    trace_id: traceId, outcome: trace?.outcome ?? null, event_types: [...new Set(types)],
  };
}

async function main() {
  const base = process.env.BENCH_URL;
  if (!base) { console.error('Set BENCH_URL to the workspace address, e.g. http://127.0.0.1:4320/<token>/'); process.exit(1); }
  const argv = process.argv.slice(2);
  const only = argv.includes('--only') ? new Set(argv[argv.indexOf('--only') + 1].split(',')) : null;
  const provider = argv.includes('--provider') ? argv[argv.indexOf('--provider') + 1] : 'codex';
  const timeoutMs = Number(process.env.BENCH_TIMEOUT_MS ?? 240_000);
  const threads = new Map(), histories = new Map(), results = [];
  const started = new Date();
  for (const testCase of CASES.filter(c => !only || only.has(c.id))) {
    const key = testCase.thread ?? testCase.id;
    const threadId = threads.get(key) ?? randomUUID();
    threads.set(key, threadId);
    const history = histories.get(key) ?? [];
    let run;
    try {
      run = await ask(base, { question: testCase.question, threadId, history, provider, timeoutMs });
    } catch (error) {
      run = { http: 0, error: error.message, ms: timeoutMs, events: [] };
    }
    const result = grade(testCase, run);
    results.push(result);
    const answer = run.events.findLast(e => e.type === 'answer')?.text;
    if (answer) histories.set(key, [...history, { role: 'user', content: testCase.question }, { role: 'assistant', content: answer }]);
    console.log(`${result.verdict.padEnd(7)} ${result.id.padEnd(20)} ${String(Math.round(result.ms / 1000)).padStart(4)} s  tools: ${result.tools.join(', ') || '-'}${result.problems.length ? `\n         ${result.problems.join('\n         ')}` : ''}`);
  }
  const summary = {
    started_at: started.toISOString(), finished_at: new Date().toISOString(), base_origin: new URL(base).origin, provider,
    counts: Object.fromEntries(['pass', 'partial', 'fail'].map(v => [v, results.filter(r => r.verdict === v).length])),
    median_ms: results.map(r => r.ms).sort((a, b) => a - b)[Math.floor(results.length / 2)] ?? null,
    results,
  };
  const dir = join(home(), 'evals');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const file = join(dir, `capability-bench-${started.toISOString().replace(/[:.]/g, '-')}.json`);
  writeFileSync(file, JSON.stringify(summary, null, 2), { mode: 0o600 });
  console.log(`\n${summary.counts.pass} pass · ${summary.counts.partial} partial · ${summary.counts.fail} fail · median ${Math.round((summary.median_ms ?? 0) / 1000)} s\n${file}`);
}

if (import.meta.url === `file://${process.argv[1]}`) await main();
