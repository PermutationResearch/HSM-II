// Tool map (2026-11-08): the research chat's tools in a few groups, so the model reads a short map (L0) and loads only
// the groups a question needs (L1 lines plus their schemas) instead of carrying every tool schema on every step.
//
// Structure is generated: which tools a group holds and the counts come from this registry and the live tool list,
// and a test checks every tool sits in exactly one group. Semantics are authored: each group's "ask for", "not for"
// (with which group wins), key tools, gate and returns are written here and kept honest by the golden questions.
//
// The map decides which schemas the model is shown, not what it may call: permission stays with the agent's own rules.

// Authored semantics per group. Tools a single data source backs are not listed here: they come from that source's
// manifest (sources/<id>/manifest.json, built into sources/index.mjs) and join their group below.
const AUTHORED = Object.freeze([
  { id: 'catalog', title: 'Data catalog and coverage',
    ask: 'what data exists, configured HIP-4 wallet maker markets, history coverage, label base rates',
    not: 'live prices (markets); series studies (series_research reads its own data); on-chain activity (onchain); THELMA (equities)', key: ['list_hip4_wallet_maker_markets', 'list_data_catalog', 'check_data'], gate: 'check coverage before a study on recorded desk data', returns: 'coverage verdicts',
    tools: ['list_hip4_wallet_maker_markets', 'list_data_catalog', 'check_data', 'list_research_sources', 'search_connector_catalog', 'get_research_label_stats', 'alphalab_reference_capabilities', 'alphalab_reference_metrics', 'alphalab_reference_catalog'] },
  { id: 'markets', title: 'Live market data',
    ask: 'current or historical prices, candles, books, macro board, crypto comparisons, chain TVL, the daily forecast, BTC across venues, Metric pools and quotes',
    not: 'prediction-market odds (prediction), lending rates (lending), a swap\'s output or price impact at a size (onchain)', key: ['get_macro_board', 'get_hyperliquid_candles', 'compare_crypto_assets'], gate: 'none', returns: 'cards and cited figures',
    tools: ['compare_crypto_assets', 'research_free_crypto', 'compare_venue_prices'] },
  { id: 'options', title: 'Options, volatility and futures basis',
    ask: 'BTC/ETH options (Deribit/Thalex): payoff, chain, greeks, skew, term structure, P&L, hedge/follower, backtests, simulation, valuation, risk grid, OI, max pain, blocks, DVOL, RFQs; apps, basis/funding',
    not: 'perp flow or funding across venues (perps)', key: ['options_payoff', 'option_chain', 'volatility_explorer', 'vol_skew'], gate: 'BTC and ETH only', returns: 'option cards',
    tools: [] },
  { id: 'perps', title: 'Perpetuals flow',
    ask: 'perp trades and aggressor flow, funding across venues, open interest, liquidations, a live trade feed, perp-vs-spot basis, the cost of a position, the trade.xyz (HIP-3) market board',
    not: 'candles or price history (markets, series); delta or CVD over bars (flow); Thalex (options)', key: ['get_funding', 'get_open_interest', 'basis_check'], gate: 'one venue per call', returns: 'flow, funding, OI, basis, costs',
    tools: ['basis_check', 'true_cost', 'compare_funding'] },
  { id: 'flow', title: 'Order flow',
    ask: 'delta, CVD, value area, footprint over bars; screening for surges; alerts; whether my past alerts and screener signals paid off after firing',
    not: 'recent fills or a live feed (perps)', key: ['flow_state', 'flow_screen', 'trigger_reputation'], gate: 'watch only when asked', returns: 'flow state, crossings, records',
    tools: ['flow_state', 'flow_screen', 'flow_watch', 'trigger_reputation'] },
  { id: 'series', title: 'Series and history store',
    ask: 'a price or rate series (crypto, FX, yields, macro, equities), its factor breakdown; storing one, status, quality, CSV/JSON export',
    not: 'live books or venue snapshots (markets)', key: ['get_series', 'backfill_series', 'quality_check'], gate: 'backfill and export write files', returns: 'rows, store status, quality, exports',
    tools: ['get_series', 'backfill_series', 'series_status', 'quality_check', 'export_data', 'factor_breakdown'] },
  { id: 'series_research', title: 'Series studies and hypotheses',
    ask: 'base rates, scoring or searching a rule, a backtest, regimes or correlation on any series (crypto, FX, rates, equities, perps); freezing a hypothesis and grading it later',
    not: 'Robinhood Chain store studies (studies)', key: ['series_score_rule', 'series_backtest', 'freeze_hypothesis'], gate: 'needs 120+ rows; read holdout, not train', returns: 'scores, backtests, grades',
    tools: ['series_label_stats', 'series_score_rule', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'freeze_hypothesis', 'grade_hypothesis', 'list_hypotheses', 'packet_job'] },
  { id: 'onchain', title: 'On-chain and DeFi',
    ask: 'Robinhood Chain token transfers, swaps and largest holders, a swap quote or price impact at a size, a DeFi protocol\'s TVL and fees, coin on-chain activity, a Solana token\'s authorities, holders and pairs',
    not: 'prices and candles (markets, series), lending rates (lending), memecoins (trenches)', key: ['protocol_state', 'chain_swaps', 'solana_token'], gate: 'holders are a window view, not a full list', returns: 'transfers, swaps, holders, protocol state',
    tools: ['onchain_metrics'] },
  { id: 'trenches', title: 'Memecoin trenches',
    ask: 'Robinhood Chain memecoins and fomo.family traders: what trades or is new, what leads bought and who followed, a coin\'s traders and PnL, top traders, a trader by @handle, round trips, big trades, is a contract real; pump.fun coins',
    not: 'Robinhood Chain transfers, holders or raw swaps (onchain)', key: ['fomo_tape', 'trenches_market', 'pumpfun_token'], gate: 'PnL is matched trades only', returns: 'tokens, traders, trails, pump.fun coins',
    tools: [] },
  { id: 'equities', title: 'Equities',
    ask: 'earnings, fundamentals, dividends, volatility, THELMA targets, 13F holders, insiders, dark-pool flow, Toraniko factors',
    not: 'stock prices (series)', key: ['earnings_calendar', 'get_thelma_panel'], gate: 'state snapshot age', returns: 'equity research',
    tools: ['get_volatility', 'get_fundamentals', 'toraniko_snapshot', 'toraniko_factor_history', 'toraniko_replay', 'toraniko_stock_history_candidate', 'toraniko_archived_price_vintages'] },
  { id: 'prediction', title: 'Prediction-market prices',
    ask: 'odds, books and history on Polymarket or Kalshi, the most traded, what resolves soon, cross-venue gaps, how much size a book absorbs, one paired market, sports scores, schedules and sportsbook lines',
    not: 'saved watches or threshold studies (polymarket_studies)', key: ['search_polymarket', 'search_kalshi', 'top_prediction_markets'], gate: 'pair venues only after reading both rules', returns: 'market cards, books, history',
    tools: ['research_polymarket_history', 'compare_prediction_venues', 'resolution_calendar', 'divergence_scan', 'liquidity_check'] },
  { id: 'news', title: 'News, posts and halts',
    ask: 'ticker headlines, Trump\'s Truth Social posts, current trading halts',
    not: 'prices (series), fundamentals (equities), sports (prediction)', key: ['get_ticker_headlines', 'get_truth_social_posts', 'get_trading_halts'], gate: 'public feeds may lag', returns: 'linked headlines, posts, halt status',
    tools: [] },
  { id: 'polymarket_studies', title: 'Prediction watches and studies',
    ask: 'saved Polymarket watches and rules, their samples and outcomes, threshold studies and sweeps, and Kalshi calibration studies of a series',
    not: 'current odds (prediction)', key: ['list_polymarket_watches', 'review_polymarket_rules', 'study_polymarket_threshold'], gate: 'saving needs an explicit request', returns: 'watch states, studies, receipts',
    tools: ['discover_polymarket_watch', 'research_polymarket_watch', 'start_polymarket_watch', 'list_polymarket_watches', 'list_polymarket_watch_samples', 'review_polymarket_watch', 'list_polymarket_watch_outcomes', 'retire_polymarket_watch', 'save_polymarket_threshold_study', 'replay_polymarket_threshold_study', 'resweep_polymarket_study', 'save_polymarket_threshold_sweep', 'sweep_polymarket_thresholds', 'study_polymarket_threshold', 'review_polymarket_rules', 'save_polymarket_forest_rule', 'study_kalshi_calibration'] },
  { id: 'lending', title: 'Lending rates',
    ask: 'borrow and supply APY, utilization and size of Morpho markets (Robinhood Chain stock tokens or other chains), and one asset compared across Aave and Morpho',
    not: 'token prices (markets); a protocol\'s TVL or total borrowed (onchain)', key: ['list_morpho_markets', 'compare_lending'], gate: 'thin or fully borrowed markets have curve-set rates', returns: 'rates and history',
    tools: ['compare_lending'] },
  { id: 'monitoring', title: 'Watches, alerts and jobs',
    ask: 'watching a price, funding, a prediction price, a cross-venue gap or a rule with alerts; alert history; recurring runs; job status',
    not: 'saved Polymarket rule watches (polymarket_studies); flow triggers (flow)', key: ['create_watch', 'list_watches', 'alert_history'], gate: 'creating or stopping only when asked', returns: 'watches, alerts, jobs',
    tools: ['create_watch', 'list_watches', 'watch_status', 'alert_history', 'stop_watch', 'schedule_run', 'stop_schedule', 'job_status', 'cancel_job'] },
  { id: 'ideas', title: 'Ideas and pulse',
    ask: 'what to look at now, research ideas from live data, saving, tracking or re-checking an idea, a live cross-venue market pulse',
    not: 'the saved-signal pulse (workspace)', key: ['propose_ideas', 'market_pulse', 'decay_check'], gate: 'candidates are not advice; saving only when asked', returns: 'candidates, idea cards, verdicts',
    tools: ['propose_ideas', 'idea_card', 'track_idea', 'decay_check', 'list_ideas', 'close_idea', 'market_pulse'] },
  { id: 'desk', title: 'Desk memory and tools',
    ask: 'earlier runs in other conversations, pins, what the desk holds, finding things, playbooks, source health, code across tools, policy versions, improving the desk',
    not: 'this conversation\'s history (core memory tools)', key: ['recall_runs', 'desk_state', 'run_code'], gate: 'run_code when one tool cannot answer', returns: 'runs, pins, hits, code results',
    tools: ['recall_runs', 'pin_evidence', 'list_pins', 'read_pin', 'unpin', 'desk_state', 'launcher_search', 'load_playbook', 'source_health', 'run_code', 'handoff_packet', 'policy_versions', 'improve_policy', 'policy_review', 'rollback_policy', 'judge_decisions', 'asset_memory', 'policy_report', 'run_policy_report', 'dream_now', 'dream_log'] },
  { id: 'workspace', title: 'Saved rules and monitoring',
    ask: 'which rules and signals are saved, whether they fire, their forward results, the monitor',
    not: 'a new rule (studies); saved Polymarket watches (polymarket_studies); alert or screener records (flow)', key: ['research_market_pulse', 'review_workspace_catalog', 'workspace_monitor_status'], gate: 'saving or retiring needs an explicit request', returns: 'signal states, observations, receipts',
    tools: ['workspace_monitor_status', 'research_market_pulse', 'research_workspace', 'open_research_workspace', 'list_research_observations', 'inspect_research_observation', 'save_workspace_signal', 'save_workspace_rule', 'preview_workspace_refreeze', 'refreeze_workspace_signal', 'get_workspace_signal', 'list_workspace_signals', 'set_workspace_signal_retired', 'review_workspace_catalog', 'save_research_signal', 'list_research_catalog', 'set_research_signal_retired', 'review_research_catalog'] },
  { id: 'studies', title: 'Rule research',
    ask: 'testing, scoring or optimizing a rule, sensitivity, comparing two explicit rules',
    not: 'a rule or backtest on a price series such as BTC (series_research); saved experiment replays (experiments) or thin data (catalog first)', key: ['run_research_comparison', 'score_custom_research_rule', 'optimize_research'], gate: 'refuses thin data; check_data first', returns: 'scores, jobs, saved comparisons',
    tools: ['optimize_research', 'score_custom_research_rule', 'run_research_sensitivity', 'get_research_job', 'run_research_comparison', 'list_research_comparisons', 'get_research_comparison', 'inspect_comparison_observations', 'replay_research_comparison', 'create_research_hypothesis', 'list_research_hypotheses', 'get_research_hypothesis', 'link_research_evidence'] },
  { id: 'experiments', title: 'Saved experiments',
    ask: 'saved threshold, forest, label, lookback and relationship experiments, their folds, trials and replays, and crypto portfolio replays',
    not: 'a new rule test (studies)', key: ['list_threshold_experiments', 'list_forest_experiments', 'replay_crypto_threshold_portfolio'], gate: 'saving needs an explicit request', returns: 'experiment records and replays',
    tools: ['save_forest_experiment', 'save_label_experiment', 'list_label_experiments', 'get_label_experiment', 'replay_label_experiment', 'save_label_forest', 'save_relationship_experiment', 'save_lookback_experiment', 'list_lookback_experiments', 'get_lookback_experiment', 'replay_lookback_experiment', 'save_lookback_experiment_rule', 'list_relationship_experiments', 'get_relationship_experiment', 'list_relationship_observations', 'inspect_relationship_observation', 'replay_relationship_experiment', 'list_forest_experiments', 'save_threshold_experiment', 'list_threshold_experiments', 'get_threshold_experiment', 'compare_threshold_experiment', 'replay_crypto_threshold_portfolio', 'analyze_crypto_portfolio_risk', 'compare_crypto_portfolio_costs', 'audit_threshold_search', 'inspect_threshold_trial', 'get_threshold_fold_evidence', 'list_threshold_fold_observations', 'inspect_threshold_observation', 'replay_threshold_experiment', 'save_threshold_experiment_rule', 'get_forest_heuristics', 'score_forest_path', 'compare_forest_experiments', 'derive_forest_experiment', 'get_forest_experiment', 'replay_forest_experiment'] },
  { id: 'hip4', title: 'Pinechart and HIP-4',
    ask: 'wallet-aware maker replay comparisons, Pinechart maker replays, the HIP-4 shadow book and rules, Ironflow HIP-4 datasets and flow series',
    not: 'Hyperliquid perpetual candles (markets)', key: ['research_hip4_wallet_maker', 'research_pinechart_shadow', 'replay_pinechart_maker', 'research_ironflow_series'], gate: 'replays are modeled, not fills', returns: 'shadow books, replays, series',
    tools: ['research_hip4_wallet_maker', 'research_hip4_wallet_signals', 'list_pinechart_maker_recordings', 'inspect_pinechart_maker_recording', 'replay_pinechart_maker', 'save_pinechart_maker_experiment', 'list_pinechart_maker_experiments', 'get_pinechart_maker_experiment', 'replay_pinechart_maker_experiment', 'compare_pinechart_maker_experiments', 'get_pinechart_shadow_book', 'research_pinechart_shadow_history', 'research_pinechart_shadow', 'review_shadow_rules', 'save_shadow_forest_rule', 'list_ironflow_datasets', 'research_ironflow_series'] },
  { id: 'present', title: 'Cards, visuals and scenarios',
    ask: 'cards, dashboards, charts, visual formats, PDF reports and scenarios',
    not: 'reading data (load the data group too)', key: ['create_card', 'update_card', 'visualize_data', 'ui_catalog'], gate: 'visuals show only figures a tool returned', returns: 'cards, visuals, reports',
    tools: ['create_card', 'update_card', 'list_cards', 'remove_card', 'move_card', 'list_dashboards', 'publish_dashboard', 'visualize_data', 'ui_catalog', 'html_render', 'create_pdf_report', 'present_evidence_visual'] },
]);

const fromSources = id => SOURCE_MANIFESTS.flatMap(m => m.tools.filter(t => t.group === id).map(t => t.name));
import { SOURCE_MANIFESTS } from '../sources/index.mjs';

export const GROUPS = Object.freeze(AUTHORED.map(g => Object.freeze({ ...g, tools: [...new Set([...g.tools, ...fromSources(g.id)])] })));

/** Always loaded: conversation memory, evidence paging and the loader itself. */
export const CORE_TOOLS = Object.freeze(['present_watch', 'desk_capabilities', 'research_memory_zoom', 'research_memory_recover', 'research_memory_read_message', 'research_memory_threads', 'research_context_files', 'inspect_turn_evidence', 'research_tool_latency', 'load_tools', 'zoom_evidence', 'start_async_task', 'check_async_task', 'update_async_task', 'cancel_async_task', 'list_async_tasks']);
export const MAX_GROUPS_PER_LOAD = 2;
/** The map's size budget: 300 characters plus 400 per group (tests and the policy loop both hold it). */
export const mapBudget = () => 300 + 400 * GROUPS.length;

const byTool = new Map(GROUPS.flatMap(g => g.tools.map(t => [t, g.id])));
export const groupOf = name => byTool.get(name) ?? null;
export const groupById = id => GROUPS.find(g => g.id === id) ?? null;

/** L0: one block per group that has at least one allowed tool. `overlay` holds promoted versions of a group's authored
 * text (ask, not, gate, returns) from the policy store; the tools of a group never change through it. */
export function mapText(allowedNames, overlay = {}) {
  const allowed = new Set(allowedNames);
  const lines = GROUPS.filter(g => g.tools.some(t => allowed.has(t))).map(base => ({ ...base, ...pickText(overlay[base.id]) })).map(g => {
    const count = g.tools.filter(t => allowed.has(t)).length, key = g.key.filter(t => allowed.has(t));
    return `${g.id} (${count}) — ${g.title}. Ask for: ${g.ask}. Not for: ${g.not}.${key.length ? ` Key: ${key.join(', ')}.` : ''} Gate: ${g.gate}. Returns: ${g.returns}.`;
  });
  return `Tool map. You see only the tools of loaded groups. Before your first lookup, call load_tools with up to ${MAX_GROUPS_PER_LOAD} group ids and a one-line why; a playbook's groups are already loaded. Load more only when the question needs it.\n${lines.join('\n')}`;
}

const pickText = o => Object.fromEntries(['ask', 'not', 'gate', 'returns'].filter(k => typeof o?.[k] === 'string').map(k => [k, o[k]]));

/** L1: one line per tool of a group, written from each tool's own description (its first sentence). */
export function groupLines(groupId, tools) {
  const group = groupById(groupId);
  if (!group) return [];
  const byName = new Map(tools.map(t => [t.name, t]));
  return group.tools.filter(n => byName.has(n)).map(n => { const d = String(byName.get(n).description || ''); const first = d.split(/(?<=\.)\s/)[0].slice(0, 220); return `${n}: ${first}`; });
}

/** The loader tool the model calls to bring groups into view. */
export function loadToolsDefinition(allowedNames) {
  const allowed = new Set(allowedNames), ids = GROUPS.filter(g => g.tools.some(t => allowed.has(t))).map(g => g.id);
  return { name: 'load_tools', description: `Load up to ${MAX_GROUPS_PER_LOAD} tool groups from the tool map so their tools become available on your next step. Give a one-line why, and tag the work ahead with effort: mechanical (lookups and plumbing; when several calls must be combined, one run_code program), standard, or deep (synthesis, judgment, taking a stance). The tag sets how hard you think on the following steps; keep deep for the steps that need it.`,
    inputSchema: { type: 'object', properties: { groups: { type: 'array', minItems: 1, maxItems: MAX_GROUPS_PER_LOAD, items: { type: 'string', enum: ids } }, why: { type: 'string', maxLength: 200 }, effort: { type: 'string', enum: ['mechanical', 'standard', 'deep'] } }, required: ['groups', 'why'], additionalProperties: false } };
}
