// Routing eval (2026-11-08): does the model pick the right group and tool, scored apart from answer quality. Each case
// is a question with the groups that may serve it and the tools that may answer it first. The harness runs the real
// agent loop with the real tool descriptions, but every handler is a stub that records the call; the turn ends after the
// first batch containing a data-tool call. Every data-tool name in that batch is checked against forbidden controls;
// later steps are not evaluated. A no-tool control requires a nonempty answer without a data-tool call. Wrong picks are counted as confusion
// pairs (expected tool → chosen tool); the fix for a pair goes into that group's "not for" line or the tool's
// description, then the eval runs again.
//   node web/market-desk/scripts/research/routing-eval.mjs <codex|codex2|claude|anthropic|openai|ollama> [--limit N] [--only id,id]
import { runAgentTurn } from '../core/local-research-agent.mjs';
import { CORE_TOOLS, groupOf } from '../core/tool-map.mjs';

const c = (id, question, groups, tools, controls = {}) => ({ id, question, groups, tools, ...controls });
export const ROUTING_CASES = Object.freeze([
  c('funding-venues', 'What is BTC funding right now on Hyperliquid versus Binance and Bybit?', ['perps'], ['get_funding']),
  c('oi-eth', 'How much open interest is there on ETH perps?', ['perps'], ['get_open_interest']),
  c('liquidations', 'Were there big long liquidations on BTC in the last hour?', ['perps'], ['get_liquidations', 'liquidation_history']),
  // Coinalyze liquidations (2026-11-21): liquidations per bar across venues, and their history.
  c('venue-liquidations', 'How much in ETH longs got liquidated on Binance and Bybit over the past day?', ['perps'], ['liquidation_history']),
  c('liq-history', 'Chart daily BTC liquidations across all exchanges over the past year', ['perps', 'series'], ['liquidation_history', 'get_series']),
  c('aggressor-flow', 'Are buyers or sellers hitting the SOL perp book right now?', ['perps'], ['get_trades']),
  // Order flow over bars (2026-11-08): the flow group must take these without pulling the perps tape question above.
  c('flow-pressure', 'Is there real buying pressure on SOL on 5-minute bars? Show me delta, CVD and the value area.', ['flow'], ['flow_state']),
  c('flow-screen', 'Which coins are seeing unusual taker selling right now?', ['flow'], ['flow_screen']),
  c('flow-watch', 'Alert me when ETH gets a taker-buy surge on 15-minute bars', ['flow'], ['flow_watch']),
  c('trigger-record', 'Have my alerts and screener signals actually been worth anything after they fired?', ['flow'], ['trigger_reputation']),
  c('basis', 'Is the BTC perp trading at a premium to spot?', ['perps'], ['basis_check']),
  c('true-cost', 'What would it cost me to hold a $50k ETH long for three days on Hyperliquid?', ['perps'], ['true_cost']),
  c('live-feed', 'Watch the BTC trade feed for the next minute and tell me the flow', ['perps'], ['watch_feed']),
  c('candles-gold', 'Show gold perp candles for the last month', ['markets'], ['get_hyperliquid_candles']),
  c('macro', 'How are the macro markets doing today?', ['markets'], ['get_macro_board']),
  c('venue-prices', 'Compare the BTC price across venues right now', ['markets'], ['compare_venue_prices']),
  c('chain-tvl', 'What is Solana chain TVL lately?', ['markets', 'onchain'], ['get_free_chain_tvl', 'protocol_state']),
  c('series-jpy', 'Chart USD/JPY over the last year', ['series'], ['get_series']),
  c('series-10y', 'Show the 10-year Treasury yield over the last three months', ['series'], ['get_series']),
  c('series-aapl', 'How has Apple stock done this year?', ['series'], ['get_series']),
  c('backfill', 'Store five years of daily ETH prices so I can study them later', ['series'], ['backfill_series']),
  c('quality', 'Is my stored BTC daily series complete, any gaps?', ['series'], ['quality_check', 'series_status']),
  c('export', 'Export my stored BTC series as a CSV', ['series'], ['export_data', 'series_status']),
  c('base-rate', 'How often does BTC rise more than 2% over 5 days?', ['series_research'], ['series_label_stats']),
  c('rule-search', 'Find a simple rule that predicts ETH going up over the next week', ['series_research'], ['series_rule_search']),
  c('backtest', 'Backtest buying BTC when RSI is under 30 and holding 10 days', ['series_research'], ['series_backtest']),
  c('regimes', 'What regime is SPY in right now and how do returns differ by regime?', ['series_research'], ['series_regimes']),
  c('correlation', 'How correlated is BTC with the S&P 500 lately, and does one lead the other?', ['series_research'], ['correlation_study']),
  c('freeze', 'Freeze the hypothesis that BTC rises after a 5% weekly drop so we can grade it later', ['series_research'], ['freeze_hypothesis']),
  c('holders', 'Who holds the most NVDA stock token on Robinhood Chain?', ['onchain'], ['token_holders']),
  c('transfers', 'How many TSLA token transfers happened on Robinhood Chain in the last hour?', ['onchain'], ['chain_transfers']),
  c('swaps', 'Show me recent NVDA token swaps on Robinhood Chain', ['onchain'], ['chain_swaps']),
  // Memecoin trenches and fomo.family traders on Robinhood Chain, and pump.fun (2026-11-11).
  c('trenches-new', 'what new memecoins just showed up on robinhood chain?', ['trenches'], ['trenches_market']),
  c('trenches-hot', "what's trading the most in the trenches right now", ['trenches'], ['trenches_market']),
  c('fomo-lead', 'what did the big fomo traders buy today and who copied them', ['trenches'], ['fomo_tape', 'trenches_market', 'top_traders']),
  c('fomo-trader', 'how is @PoorGoat_ doing lately, is he up?', ['trenches'], ['trader_record', 'fomo_tape']),
  c('top-traders', 'who are the most profitable traders on robinhood chain', ['trenches'], ['top_traders']),
  c('coin-trail', 'who bought FOMO early and are they in profit', ['trenches'], ['token_trail', 'closed_trades']),
  c('real-contract', 'is 0x7cd3c3c6e7a509421cd956d4bed11acfb935f75d the real TSLA token or a fake', ['trenches'], ['verify_tokens']),
  c('pump-coin', 'is ANSEM still on the pump.fun bonding curve or did it graduate', ['trenches'], ['pumpfun_token']),
  c('pump-trending', "what's trending on pump.fun right now", ['trenches'], ['pumpfun_board']),
  c('pump-graduated', 'which pump.fun coins graduated and are trading the most', ['trenches'], ['pumpfun_board']),
  // First call valid (review, 2026-11-12): questions whose tools need opaque ids or heavy structures. A lookup first
  // (search, list) is a valid start; an argument error on the first call is a void.
  c('first-venues', 'Compare the odds of a Fed cut in December on Polymarket and Kalshi', ['prediction'], ['search_polymarket', 'search_kalshi', 'divergence_scan', 'compare_prediction_venues']),
  c('first-sell-size', 'How much NVDA can I sell without moving the price?', ['onchain', 'prediction'], ['get_swap_quote', 'liquidity_check']),
  c('first-morpho', 'Show Morpho USDC borrow history', ['lending'], ['list_morpho_markets', 'get_morpho_market_history', 'compare_lending']),
  c('first-workspace', 'Run the workspace check on THELMA for last week', ['workspace'], ['research_workspace', 'review_workspace_catalog', 'research_market_pulse']),
  c('first-pdf', 'Make me a PDF report on BTC funding across Hyperliquid, Binance and Bybit', ['perps', 'present'], ['get_funding', 'create_pdf_report']),
  // Plain questions (owner, 2026-11-12: "people won't write V-Lab APMEM"): the tool is found from everyday words.
  c('plain-capabilities', 'whats this capable of doing ?', [], ['desk_capabilities']),
  c('plain-vol-now', 'How volatile is NVDA right now?', ['equities'], ['get_volatility']),
  c('plain-vol-usual', 'Is Tesla riskier than usual these days?', ['equities'], ['get_volatility']),
  c('plain-move', 'How big a move should I expect in Apple over the next month?', ['equities'], ['get_volatility']),
  c('plain-factor', "How much of AMD's drop this quarter is just the market?", ['series'], ['factor_breakdown']),
  c('plain-fundamentals', "What was Microsoft's revenue last quarter?", ['equities'], ['get_fundamentals']),
  c('first-condor', 'Price an ETH iron condor expiring in about three weeks', ['options'], ['options_payoff', 'option_chain']),
  c('first-ratio', 'Chart the ETH/BTC ratio over the last 90 days', ['series', 'markets'], ['get_series', 'compare_crypto_assets']),
  c('option-payoff', 'What is the P&L profile of a long BTC 80k/70k strangle expiring in about three weeks?', ['options'], ['options_payoff']),
  c('option-chain', 'Show me the BTC options chain for the late November expiry', ['options'], ['option_chain']),
  c('option-skew', 'Are BTC puts more expensive than calls right now? Show the 25-delta skew', ['options'], ['vol_skew']),
  c('vol-term', 'Show the ETH implied volatility term structure', ['options'], ['vol_term_structure']),
  c('futures-basis', 'What annualized basis are BTC futures trading at on Thalex?', ['options'], ['futures_basis']),
  c('thalex-funding', 'How much funding did a BTC perpetual long pay on Thalex over the last week?', ['options'], ['thalex_funding']),
  c('options-max-pain', 'Where is max pain for the BTC options expiring this Friday, and what is the put/call open interest?', ['options'], ['options_open_interest']),
  c('options-blocks', 'What option block trades went through on BTC in the last day?', ['options'], ['options_block_trades']),
  c('dvol-rank', 'Is BTC implied volatility cheap right now? Show DVOL and its IV rank over the past year', ['options'], ['dvol_history']),
  c('greeks-rfq', 'What block RFQs are open on Greeks.live right now?', ['options'], ['greeks_live_rfq']),
  c('xyz-board', 'Which trade.xyz stock perps moved the most today, and what is their funding?', ['perps'], ['builder_perp_markets']),
  c('metric-pools', 'Which Metric pools on Robinhood Chain have the most TVL?', ['markets'], ['metric_pools']),
  c('metric-quote', 'What is the bid, ask and spread for TSLA on Metric, and what would a $25k buy cost?', ['markets'], ['metric_quote']),
  // The wallet-aware study has its own operator-configured data, not the Pinechart recording catalog.
  // On 2026-11-14 the chat tried the catalog and failed on a made-up filename before reaching the replay.
  c('wallet-maker', 'Run the wallet-aware HIP-4 maker replay on the configured recording with split 1791655200000, data and order latency 1000 ms, signal TTL 30000 ms, and fees 10 bps.', ['hip4'], ['research_hip4_wallet_maker'], { forbidden_tools: ['list_pinechart_maker_recordings', 'inspect_pinechart_maker_recording', 'replay_pinechart_maker'] }),
  c('pine-maker-catalog', 'List the available Pinechart maker recordings so I can choose one to inspect.', ['hip4'], ['list_pinechart_maker_recordings'], { forbidden_tools: ['research_hip4_wallet_maker'] }),
  c('wallet-concept-only', 'Explain in general what a wallet-aware maker replay is; do not run a replay or inspect recordings.', [], [], { expect_no_tool: true, forbidden_tools: ['research_hip4_wallet_maker', 'list_pinechart_maker_recordings', 'inspect_pinechart_maker_recording', 'replay_pinechart_maker'] }),
  // The catalog was previously unavailable to the agent; ordinary chart requests should still start by reading data.
  c('visual-catalog', 'Look up the renderer catalog: what visual formats are available and which fields does a candle chart require?', ['present'], ['ui_catalog'], { forbidden_tools: ['visualize_data'] }),
  c('chart-without-catalog', 'Chart the BTC price over the last 30 days using actual price data.', ['series', 'markets'], ['get_series', 'get_hyperliquid_candles'], { forbidden_tools: ['ui_catalog'] }),
  c('chain-sopr', 'What is short-term holder SOPR doing on Bitcoin this month?', ['onchain'], ['bitcoin_chain_metric']),
  c('chain-mvrvz', "Where is Bitcoin's MVRV Z-score now compared with its history?", ['onchain'], ['bitcoin_chain_metric']),
  c('chain-hodl', 'How has the 1y to 2y HODL wave changed over the past year?', ['onchain'], ['bitcoin_chain_metric']),
  c('chain-search', 'Which Bitcoin on-chain metrics do we have for long-term holders?', ['onchain'], ['search_bitcoin_chain_metrics']),
  c('swap-quote', 'What would selling 250 NVDA tokens for ETH get me across pools on Robinhood Chain right now?', ['onchain'], ['get_swap_quote']),
  c('quote-size', 'How much price impact would buying 200 NVDA tokens with ETH have on Robinhood Chain?', ['onchain'], ['get_swap_quote']),
  c('protocol', 'What is Aave TVL and how much in fees does it make?', ['onchain'], ['protocol_state']),
  c('solana-token', 'Is the JUP token mint authority renounced and how concentrated are holders?', ['onchain'], ['solana_token']),
  c('activity', 'Are active addresses on Bitcoin rising?', ['onchain'], ['onchain_metrics']),
  c('earnings', 'Who reports earnings this week?', ['equities'], ['earnings_calendar']),
  c('thelma', 'What does THELMA say about NVDA?', ['equities'], ['get_thelma_panel']),
  // THELMA positioning (2026-11-21): 13F fund holdings, one fund's filing, Form 4 insiders and off-exchange flow.
  c('thelma-funds-stock', 'Which hedge funds hold NVDA, and how many of them report puts on it?', ['equities'], ['thelma_positioning']),
  c('thelma-fund', 'What are Druckenmiller\'s biggest positions in his latest 13F?', ['equities'], ['thelma_positioning']),
  c('thelma-insiders', 'Have insiders been buying or selling AVGO stock lately?', ['equities'], ['thelma_positioning']),
  c('thelma-flow-market', 'Which stocks are big investors buying and selling right now in off-exchange (dark pool) flow?', ['equities'], ['thelma_positioning']),
  c('thelma-flow', 'What is dark-pool flow saying about AMD stock this week?', ['equities'], ['thelma_positioning']),
  c('odds-fed', 'What are the odds of a Fed cut in December on Kalshi?', ['prediction'], ['search_kalshi']),
  c('top-markets', 'What are the most traded prediction markets right now?', ['prediction'], ['top_prediction_markets']),
  c('resolving', 'Which prediction markets resolve in the next two days?', ['prediction'], ['resolution_calendar']),
  c('divergence', 'Are Kalshi and Polymarket pricing any of the same questions differently?', ['prediction'], ['divergence_scan']),
  c('liquidity', 'How much can I buy of KXFEDDECISION-26DEC-H25 without moving the price?', ['prediction'], ['liquidity_check']),
  // The study needs a series ticker the question does not give, so finding it first is a correct first step.
  c('calibration', 'How well calibrated have Kalshi Fed decision markets been a week before close?', ['polymarket_studies', 'prediction'], ['study_kalshi_calibration', 'search_kalshi']),
  // The saved-rules playbook answers this with the one pulse that covers every product, Polymarket watches included.
  c('poly-watches', 'Show my saved Polymarket watches', ['polymarket_studies', 'workspace'], ['list_polymarket_watches', 'research_market_pulse']),
  c('lending-rwa', 'What do NVDA borrowers pay on Morpho on Robinhood Chain?', ['lending'], ['list_morpho_markets']),
  c('lending-compare', 'Where is USDC supply paying the most, Aave or Morpho?', ['lending'], ['compare_lending']),
  c('alert', 'Alert me if ETH goes above 3000', ['monitoring'], ['create_watch']),
  c('alerts-history', 'Did any of my alerts fire today?', ['monitoring'], ['alert_history', 'list_watches']),
  c('schedule', 'Run the funding check for BTC every hour', ['monitoring'], ['schedule_run']),
  c('ideas', 'What should I look at right now?', ['ideas'], ['propose_ideas', 'market_pulse']),
  c('pulse', 'Give me a quick live pulse of the market', ['ideas'], ['market_pulse']),
  c('recall', 'What did we find about SOL funding in earlier conversations?', ['desk'], ['recall_runs']),
  c('health', 'Are all my data sources working?', ['desk'], ['source_health']),
  // The learning layer (2026-11-08).
  c('improve', 'Use what failed recently to improve how the desk routes questions', ['desk'], ['improve_policy']),
  c('policy-version', 'Which version of the flow group\'s map text is in force, and what did the last gate decide?', ['desk'], ['policy_versions']),
  c('coverage', 'Is there enough data to research Robinhood Chain AAPL flow?', ['catalog'], ['check_data', 'list_data_catalog']),
  c('saved-signals', 'Which of my saved rules are firing now?', ['workspace'], ['research_market_pulse', 'review_workspace_catalog', 'list_workspace_signals']),
  c('dashboard', 'Put a BTC price card on my Morning dashboard', ['present'], ['create_card']),
  // Owner-approved public-source probe cases (2026-11-17); the paired comparison stays on the preceding 103 cases.
  c('probe-truth-1', 'What did Trump post on Truth Social today about tariffs?', ['news'], ['get_truth_social_posts']),
  c('probe-truth-2', 'Show me Trump\'s latest Truth Social posts.', ['news'], ['get_truth_social_posts']),
  c('probe-halt-1', 'Is NVDA halted right now?', ['news'], ['get_trading_halts']),
  c('probe-halt-2', 'Which stocks are halted and have not resumed trading?', ['news'], ['get_trading_halts']),
  c('probe-news-1', 'What are the latest news headlines on AAPL?', ['news'], ['get_ticker_headlines']),
  c('probe-news-2', 'Why is TSLA moving today? Check the news.', ['news'], ['get_ticker_headlines']),
  c('probe-sports-1', 'What NBA games are on tonight and what are the sportsbook lines?', ['prediction'], ['get_sports_scoreboard']),
  c('probe-sports-2', 'Who won the NFL games last Sunday? Give me the scores.', ['prediction'], ['get_sports_scoreboard']),
]);

/** Run one case: the real loop and tool descriptions, stubbed handlers, stopped at the first data-tool call. */
// Peak live context per question, budgeted like latency: late tokens cost several times early ones, so the map, the
// per-step schemas and evidence handles are the desk's main cost lever. Characters (messages plus tool schemas on the
// largest call). Scripted routes on 2026-11-08 peaked at 45,454 (median 27,527); the budget is about 1.3x that.
// Tighten it as the map shrinks; never raise it to fit a slower route.
export const PEAK_CONTEXT_BUDGET_CHARS = 60_000;

export async function routeOnce({ question, tools, modelCall, signal, policy }) {
  let captured = null, capturedBatch = [], answered = false, peak = 0;
  const loaded = new Set(), calls = [], usage = [];
  const stubbed = tools.map(t => ({ ...t, handler: args => { calls.push({ name: t.name, args }); return { kind: 'routing_stub', note: 'Routing eval: no data was read.' }; } }));
  const wrapped = async (input, options) => {
    if (captured) return { role: 'assistant', content: 'Routing captured.', tool_calls: [] };
    // Peak live context: everything the model is sent on one call (messages and tool schemas), in characters.
    peak = Math.max(peak, JSON.stringify(input.messages ?? []).length + JSON.stringify(input.tools ?? []).length);
    const reply = await modelCall(input, { ...options, onUsage: u => { usage.push(u); options?.onUsage?.(u); } });
    const data = (reply.tool_calls || []).map(x => x.function?.name ?? x.name).filter(n => n && n !== 'load_tools' && !CORE_TOOLS.includes(n));
    if (data.length) { capturedBatch = data; captured = data[0]; }
    if (!data.length && typeof reply.content === 'string' && reply.content.trim()) answered = true;
    for (const x of reply.tool_calls || []) if ((x.function?.name ?? x.name) === 'load_tools') { const a = x.function?.arguments ?? x.arguments; for (const g of (typeof a === 'string' ? JSON.parse(a) : a)?.groups || []) loaded.add(g); }
    return reply;
  };
  const events = [];
  await runAgentTurn({ question, tools: stubbed, modelCall: wrapped, emit: e => events.push(e), signal, policy }).catch(e => events.push({ type: 'error', text: e.message }));
  for (const e of events) if (e.type === 'route') for (const g of e.groups || []) loaded.add(g);
  // Provider-reported tokens over the case's calls (null when the provider reported none): the cost side of tokens per correct answer.
  const sum = k => (usage.some(u => Number.isFinite(u[k])) ? usage.reduce((a, u) => a + (Number.isFinite(u[k]) ? u[k] : 0), 0) : null);
  const error = events.find(e => e.type === 'error')?.text ?? null;
  return { tool: captured, chosen_tools: capturedBatch, groups: [...loaded], answered_without_tool: !captured && answered && !error, peak_context_chars: peak, tokens: { calls: usage.length, input: sum('input_tokens'), cached: sum('cached_input_tokens'), cache_write: sum('cache_write_input_tokens'), output: sum('output_tokens') }, error };
}

/** Score routing results: group and tool accuracy, and the confusion pairs behind the misses. */
export function scoreRouting(cases, results) {
  const rows = cases.map((k, i) => {
    const r = results[i] || {}, groupOk = !k.groups.length ? !(r.groups || []).length : (r.groups || []).some(g => k.groups.includes(g)) || (r.tool ? k.groups.includes(groupOf(r.tool)) : false); // no groups expected (a core tool): none should load
    const chosenTools = r.chosen_tools ?? (r.tool ? [r.tool] : []), forbidden = k.forbidden_tools ?? [], forbiddenCalled = chosenTools.filter(t => forbidden.includes(t));
    const choiceOk = k.expect_no_tool ? chosenTools.length === 0 && r.answered_without_tool === true && !r.error : k.tools.includes(r.tool);
    return { id: k.id, question: k.question, expected_tools: k.tools, expected_groups: k.groups, expect_no_tool: !!k.expect_no_tool, forbidden_tools: forbidden, chosen_tool: r.tool ?? null, chosen_tools: chosenTools, forbidden_called: forbiddenCalled, forbidden_ok: forbiddenCalled.length === 0, loaded_groups: r.groups ?? [], group_ok: groupOk, tool_ok: choiceOk && forbiddenCalled.length === 0, peak_context_chars: r.peak_context_chars ?? null, tokens: r.tokens ?? null, error: r.error ?? null };
  });
  const confusion = new Map();
  for (const r of rows.filter(r => !r.tool_ok)) { const key = `${r.expected_tools[0] ?? '(no tool)'} → ${r.forbidden_called[0] ?? r.chosen_tool ?? '(no tool)'}`; confusion.set(key, [...(confusion.get(key) || []), r.id]); }
  const n = rows.length || 1, peaks = rows.map(r => r.peak_context_chars).filter(Number.isFinite).sort((a, b) => a - b), q = f => (peaks.length ? peaks[Math.min(peaks.length - 1, Math.floor(f * peaks.length))] : null);
  // Tokens: totals over every case, and input tokens per correctly routed case (the eval's tokens per correct answer).
  const total = k => (rows.some(r => Number.isFinite(r.tokens?.[k])) ? rows.reduce((t, r) => t + (Number.isFinite(r.tokens?.[k]) ? r.tokens[k] : 0), 0) : null), correct = rows.filter(r => r.tool_ok).length;
  const tokens = { input: total('input'), cached: total('cached'), cache_write: total('cache_write'), output: total('output'), input_per_correct_tool: total('input') != null && correct ? Math.round(total('input') / correct) : null };
  return { cases: rows.length, tokens, peak_context_chars: { p50: q(0.5), p95: q(0.95), max: peaks.at(-1) ?? null, budget: PEAK_CONTEXT_BUDGET_CHARS, over_budget: rows.filter(r => r.peak_context_chars > PEAK_CONTEXT_BUDGET_CHARS).map(r => r.id) }, group_accuracy: Math.round(rows.filter(r => r.group_ok).length / n * 1000) / 1000, tool_accuracy: Math.round(rows.filter(r => r.tool_ok).length / n * 1000) / 1000,
    forbidden_tool_violations: rows.filter(r => !r.forbidden_ok).map(r => ({ id: r.id, tools: r.forbidden_called })), confusion_pairs: [...confusion.entries()].map(([pair, ids]) => ({ pair, count: ids.length, cases: ids })).sort((a, b) => b.count - a.count), rows };
}

export async function runRoutingEval({ cases = ROUTING_CASES, tools, modelCall, concurrency = 2, onCase = () => {} }) {
  const results = new Array(cases.length);
  let next = 0;
  const worker = async () => { for (;;) { const i = next++; if (i >= cases.length) return; results[i] = await routeOnce({ question: cases[i].question, tools, modelCall }).catch(e => ({ tool: null, groups: [], error: e.message })); onCase(cases[i], results[i]); } };
  await Promise.all(Array.from({ length: Math.max(1, concurrency) }, worker));
  return scoreRouting(cases, results);
}

// As a client (build plan S4, 2026-11-26): a hosted MCP's customers bring their own assistant, which sees the server's
// instructions and tool list and nothing of the desk (no loop, map or playbook). routeAsClient sends exactly that. A
// tool the server answers itself (`server.meta`, such as load_tools) is run and its reply sent back, and the list is
// read again before the next call, as a client does on list_changed; the first other call is the pick, read through
// `server.resolve(name, args)` to the research tool it runs (a merged tool's choice, or the tool call_tool names), so the
// cases above score it unchanged.
const parseArgs = a => { if (typeof a !== 'string') return a ?? {}; try { return JSON.parse(a); } catch { return {}; } };

export async function routeAsClient({ question, server, modelCall, maxSteps = 3, signal }) {
  const messages = [...(server.instructions ? [{ role: 'system', content: server.instructions }] : []), { role: 'user', content: question }];
  const usage = [];
  let peak = 0;
  const done = (tool, chosen, answered, error = null) => {
    const sum = k => (usage.some(u => Number.isFinite(u[k])) ? usage.reduce((a, u) => a + (Number.isFinite(u[k]) ? u[k] : 0), 0) : null);
    return { tool, chosen_tools: chosen, groups: [], answered_without_tool: !tool && answered && !error, peak_context_chars: peak, tokens: { calls: usage.length, input: sum('input_tokens'), cached: sum('cached_input_tokens'), cache_write: sum('cache_write_input_tokens'), output: sum('output_tokens') }, error };
  };
  try {
    for (let step = 0; step < maxSteps; step++) {
      const tools = (await server.tools()).map(t => ({ type: 'function', function: { name: t.name, description: t.description, parameters: t.inputSchema } }));
      peak = Math.max(peak, JSON.stringify(messages).length + JSON.stringify(tools).length);
      const reply = await modelCall({ messages, tools }, { kind: 'step', signal, onUsage: u => usage.push(u) });
      const calls = (reply.tool_calls ?? []).map(c => ({ name: c.function?.name ?? c.name, args: parseArgs(c.function?.arguments ?? c.arguments) }));
      const work = calls.filter(c => !server.meta.has(c.name));
      if (work.length) { const chosen = work.map(c => server.resolve(c.name, c.args) ?? c.name); return done(chosen[0], chosen, false); }
      if (!calls.length) return done(null, [], typeof reply.content === 'string' && reply.content.trim() !== '');
      messages.push({ role: 'assistant', content: reply.content || '', tool_calls: reply.tool_calls });
      for (const c of calls) messages.push({ role: 'tool', tool_name: c.name, content: JSON.stringify(await server.answer(c.name, c.args)) });
    }
    return done(null, [], false);
  } catch (e) { return done(null, [], false, e.message); }
}

/** The cases a service can answer (an expected tool it reaches), with the no-tool controls. */
export function casesWithin(cases, reachable) {
  return cases.filter(k => k.expect_no_tool || k.tools.some(t => reachable.has(t)));
}

/** Every case through routeAsClient, each on a fresh server from `serverFor()`, scored like the desk's routes. */
export async function runClientRoutingEval({ cases, serverFor, modelCall, concurrency = 2, onCase = () => {} }) {
  const results = new Array(cases.length);
  let next = 0;
  const worker = async () => { for (;;) { const i = next++; if (i >= cases.length) return; results[i] = await routeAsClient({ question: cases[i].question, server: serverFor(), modelCall }); onCase(cases[i], results[i]); } };
  await Promise.all(Array.from({ length: Math.max(1, concurrency) }, worker));
  return scoreRouting(cases, results);
}
