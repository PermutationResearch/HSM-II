// Tool map (2026-11-08): the research chat's tools in a few groups, so the model reads a short map (L0) and loads only
// the groups a question needs (L1 lines plus their schemas) instead of carrying every tool schema on every step.
//
// Structure is generated: which tools a group holds and the counts come from this registry and the live tool list,
// and a test checks every tool sits in exactly one group. Semantics are authored: each group's "ask for", "not for"
// (with which group wins), key tools, gate and returns are written here and kept honest by the golden questions.
//
// The map decides which schemas the model is shown, not what it may call: permission stays with the agent's own rules.

export const GROUPS = Object.freeze([
  { id: 'catalog', title: 'Data catalog and coverage',
    ask: 'what data exists, whether there is enough history to research something, label base rates',
    not: 'live prices (markets) or running a test (studies)', key: ['list_data_catalog', 'check_data'], gate: 'check coverage before any study', returns: 'sources, metrics, coverage verdicts',
    tools: ['list_data_catalog', 'check_data', 'list_research_sources', 'search_connector_catalog', 'get_research_label_stats', 'alphalab_reference_capabilities', 'alphalab_reference_metrics', 'alphalab_reference_catalog'] },
  { id: 'markets', title: 'Live market data',
    ask: 'current or historical prices, candles, books, macro board, crypto comparisons, chain TVL, the daily forecast, BTC across venues',
    not: 'prediction-market odds (prediction) or lending rates (lending)', key: ['get_macro_board', 'get_hyperliquid_candles', 'compare_crypto_assets', 'compare_venue_prices'], gate: 'none', returns: 'cards and cited figures',
    tools: ['get_macro_board', 'get_backpack_depth', 'get_meteora_dlmm_pool', 'get_hyperliquid_candles', 'compare_crypto_assets', 'describe_free_crypto_metrics', 'list_free_crypto_metrics', 'get_free_crypto_metrics', 'research_free_crypto', 'get_free_chain_tvl', 'get_daily_crypto_forecast', 'compare_venue_prices'] },
  { id: 'perps', title: 'Perpetuals flow',
    ask: 'perp trades and aggressor flow, funding now and its history across venues, open interest, liquidations, a live trade feed, perp-vs-spot basis, the modeled cost of a position',
    not: 'candles or price history (markets, series)', key: ['get_funding', 'get_open_interest', 'basis_check', 'true_cost'], gate: 'one venue per call; liquidations are OKX only', returns: 'trades, funding, OI, liquidations, feed state, basis, cost breakdown',
    tools: ['get_trades', 'get_funding', 'get_open_interest', 'get_liquidations', 'watch_feed', 'basis_check', 'true_cost'] },
  { id: 'series', title: 'Series and history store',
    ask: 'a price or rate series for crypto, FX (ECB), Treasury yields and macro (FRED), equities; storing (backfilling) one, its stored status, data quality, exporting CSV or JSON',
    not: 'live books or venue snapshots (markets)', key: ['get_series', 'backfill_series', 'quality_check'], gate: 'backfill and export write to the workspace home', returns: 'series rows and summary, store status, quality verdicts, export files',
    tools: ['get_series', 'backfill_series', 'series_status', 'quality_check', 'export_data'] },
  { id: 'series_research', title: 'Series studies and hypotheses',
    ask: 'base rates, scoring or searching a rule, a backtest, regimes or correlation on any series (crypto, FX, rates, equities, perps); freezing a hypothesis and grading it later',
    not: 'Robinhood Chain store studies (studies)', key: ['series_score_rule', 'series_backtest', 'correlation_study', 'freeze_hypothesis'], gate: 'needs 120+ rows; read holdout, not train', returns: 'scores, searches, backtests, regimes, grades',
    tools: ['series_label_stats', 'series_score_rule', 'series_rule_search', 'series_backtest', 'series_regimes', 'correlation_study', 'freeze_hypothesis', 'grade_hypothesis', 'list_hypotheses'] },
  { id: 'onchain', title: 'On-chain and DeFi',
    ask: 'Robinhood Chain token transfers, swaps and largest holders, a DeFi protocol\'s TVL and fees, coin on-chain activity, a Solana token\'s authorities, holders and pairs',
    not: 'prices and candles (markets, series) or lending rates (lending)', key: ['protocol_state', 'chain_swaps', 'chain_transfers', 'solana_token'], gate: 'holders are a window view, not a full list', returns: 'transfers, swaps, holders, protocol state, activity',
    tools: ['protocol_state', 'chain_transfers', 'chain_swaps', 'token_holders', 'onchain_metrics', 'solana_token'] },
  { id: 'equities', title: 'Equities',
    ask: 'upcoming earnings and who reports when, and THELMA model targets for a stock (expected return, scores, verdict)',
    not: 'stock price history (series, kind equity)', key: ['earnings_calendar', 'get_thelma_panel'], gate: 'THELMA panels state their age', returns: 'earnings rows, model-target rows',
    tools: ['earnings_calendar', 'get_thelma_panel'] },
  { id: 'prediction', title: 'Prediction-market prices',
    ask: 'odds, books and price history on Polymarket or Kalshi, the most traded markets, what resolves soon, candidate cross-venue gaps, how much size a book absorbs, and one paired market across both',
    not: 'saved watches or threshold studies (polymarket_studies)', key: ['search_polymarket', 'search_kalshi', 'top_prediction_markets', 'compare_prediction_venues'], gate: 'pair venues only after reading both rules', returns: 'market cards, books, history',
    tools: ['top_prediction_markets', 'search_polymarket', 'get_polymarket_book', 'get_polymarket_price_history', 'research_polymarket_history', 'search_kalshi', 'get_kalshi_book', 'get_kalshi_history', 'compare_prediction_venues', 'resolution_calendar', 'divergence_scan', 'liquidity_check'] },
  { id: 'polymarket_studies', title: 'Prediction watches and studies',
    ask: 'saved Polymarket watches and rules, their samples and outcomes, threshold studies and sweeps, and Kalshi calibration studies of a series',
    not: 'current odds (prediction)', key: ['list_polymarket_watches', 'review_polymarket_rules', 'study_polymarket_threshold'], gate: 'saving needs an explicit request', returns: 'watch states, studies, receipts',
    tools: ['discover_polymarket_watch', 'research_polymarket_watch', 'start_polymarket_watch', 'list_polymarket_watches', 'list_polymarket_watch_samples', 'review_polymarket_watch', 'list_polymarket_watch_outcomes', 'retire_polymarket_watch', 'save_polymarket_threshold_study', 'replay_polymarket_threshold_study', 'resweep_polymarket_study', 'save_polymarket_threshold_sweep', 'sweep_polymarket_thresholds', 'study_polymarket_threshold', 'review_polymarket_rules', 'save_polymarket_forest_rule', 'study_kalshi_calibration'] },
  { id: 'lending', title: 'Lending rates',
    ask: 'borrow and supply APY, utilization and size of Morpho markets (Robinhood Chain stock tokens or other chains), and one asset compared across Aave and Morpho',
    not: 'token prices (markets)', key: ['list_morpho_markets', 'compare_lending'], gate: 'thin or fully borrowed markets have curve-set rates', returns: 'market rows, rate history, best rates',
    tools: ['list_morpho_markets', 'get_morpho_market_history', 'compare_lending'] },
  { id: 'monitoring', title: 'Watches, alerts and jobs',
    ask: 'watching a price, funding, a prediction price, a cross-venue gap or a rule with alerts; alert history; recurring runs; job status',
    not: 'saved Polymarket rule watches (polymarket_studies)', key: ['create_watch', 'list_watches', 'alert_history', 'schedule_run'], gate: 'creating or stopping only when asked', returns: 'watches, samples, alerts, schedules, jobs',
    tools: ['create_watch', 'list_watches', 'watch_status', 'alert_history', 'stop_watch', 'schedule_run', 'stop_schedule', 'job_status', 'cancel_job'] },
  { id: 'ideas', title: 'Ideas and pulse',
    ask: 'what to look at now, research ideas from live data, saving, tracking or re-checking an idea, a live cross-venue market pulse',
    not: 'the saved-signal pulse (workspace)', key: ['propose_ideas', 'market_pulse', 'decay_check'], gate: 'candidates are not advice; saving only when asked', returns: 'idea candidates, idea cards, decay verdicts, pulse',
    tools: ['propose_ideas', 'idea_card', 'track_idea', 'decay_check', 'list_ideas', 'close_idea', 'market_pulse'] },
  { id: 'desk', title: 'Desk memory and tools',
    ask: 'earlier runs in other conversations, pins, what the desk holds, finding a tool or item, playbooks, source health, code over several tools',
    not: 'this conversation\'s history (core memory tools)', key: ['recall_runs', 'desk_state', 'run_code', 'source_health'], gate: 'run_code only when one tool cannot answer', returns: 'runs, pins, counts, search hits, code results with receipts',
    tools: ['recall_runs', 'pin_evidence', 'list_pins', 'read_pin', 'unpin', 'desk_state', 'launcher_search', 'load_playbook', 'source_health', 'run_code'] },
  { id: 'workspace', title: 'Saved rules and monitoring',
    ask: 'which rules and signals are saved, whether they fire, their forward results, the monitor and the research workspace',
    not: 'building or scoring a new rule (studies)', key: ['research_market_pulse', 'review_workspace_catalog', 'workspace_monitor_status'], gate: 'saving or retiring needs an explicit request', returns: 'signal states, observations, receipts',
    tools: ['workspace_monitor_status', 'research_market_pulse', 'research_workspace', 'open_research_workspace', 'list_research_observations', 'inspect_research_observation', 'save_workspace_signal', 'save_workspace_rule', 'preview_workspace_refreeze', 'refreeze_workspace_signal', 'get_workspace_signal', 'list_workspace_signals', 'set_workspace_signal_retired', 'review_workspace_catalog', 'save_research_signal', 'list_research_catalog', 'set_research_signal_retired', 'review_research_catalog'] },
  { id: 'studies', title: 'Rule research',
    ask: 'testing, scoring or optimizing a rule, sensitivity, comparing two explicit rules, hypotheses and their evidence',
    not: 'saved experiment replays (experiments) or thin data (catalog first)', key: ['run_research_comparison', 'score_custom_research_rule', 'optimize_research'], gate: 'refuses thin data; check_data first', returns: 'scores, jobs, saved comparisons',
    tools: ['optimize_research', 'score_custom_research_rule', 'run_research_sensitivity', 'get_research_job', 'run_research_comparison', 'list_research_comparisons', 'get_research_comparison', 'inspect_comparison_observations', 'replay_research_comparison', 'create_research_hypothesis', 'list_research_hypotheses', 'get_research_hypothesis', 'link_research_evidence'] },
  { id: 'experiments', title: 'Saved experiments',
    ask: 'saved threshold, forest, label, lookback and relationship experiments, their folds, trials and replays, and crypto portfolio replays',
    not: 'a new rule test (studies)', key: ['list_threshold_experiments', 'list_forest_experiments', 'replay_crypto_threshold_portfolio'], gate: 'saving needs an explicit request', returns: 'experiment records and replays',
    tools: ['save_forest_experiment', 'save_label_experiment', 'list_label_experiments', 'get_label_experiment', 'replay_label_experiment', 'save_label_forest', 'save_relationship_experiment', 'save_lookback_experiment', 'list_lookback_experiments', 'get_lookback_experiment', 'replay_lookback_experiment', 'save_lookback_experiment_rule', 'list_relationship_experiments', 'get_relationship_experiment', 'list_relationship_observations', 'inspect_relationship_observation', 'replay_relationship_experiment', 'list_forest_experiments', 'save_threshold_experiment', 'list_threshold_experiments', 'get_threshold_experiment', 'compare_threshold_experiment', 'replay_crypto_threshold_portfolio', 'analyze_crypto_portfolio_risk', 'compare_crypto_portfolio_costs', 'audit_threshold_search', 'inspect_threshold_trial', 'get_threshold_fold_evidence', 'list_threshold_fold_observations', 'inspect_threshold_observation', 'replay_threshold_experiment', 'save_threshold_experiment_rule', 'get_forest_heuristics', 'score_forest_path', 'compare_forest_experiments', 'derive_forest_experiment', 'get_forest_experiment', 'replay_forest_experiment'] },
  { id: 'hip4', title: 'Pinechart and HIP-4',
    ask: 'Pinechart maker replays, the HIP-4 shadow book and rules, Ironflow HIP-4 datasets and flow series',
    not: 'Hyperliquid perpetual candles (markets)', key: ['research_pinechart_shadow', 'replay_pinechart_maker', 'research_ironflow_series'], gate: 'replays are modeled, not fills', returns: 'shadow books, replays, series',
    tools: ['list_pinechart_maker_recordings', 'inspect_pinechart_maker_recording', 'replay_pinechart_maker', 'save_pinechart_maker_experiment', 'list_pinechart_maker_experiments', 'get_pinechart_maker_experiment', 'replay_pinechart_maker_experiment', 'compare_pinechart_maker_experiments', 'get_pinechart_shadow_book', 'research_pinechart_shadow_history', 'research_pinechart_shadow', 'review_shadow_rules', 'save_shadow_forest_rule', 'list_ironflow_datasets', 'research_ironflow_series'] },
  { id: 'present', title: 'Cards, visuals and scenarios',
    ask: 'saving or editing a research card or dashboard, a chart of tool results, a PDF report, a hypothetical scenario',
    not: 'reading data (load the data group too)', key: ['create_card', 'update_card', 'visualize_data', 'draft_scenario'], gate: 'visuals show only figures a tool returned', returns: 'cards, visuals, reports',
    tools: ['create_card', 'update_card', 'list_cards', 'remove_card', 'move_card', 'list_dashboards', 'publish_dashboard', 'visualize_data', 'html_render', 'create_pdf_report', 'draft_scenario', 'present_evidence_visual'] },
]);

/** Always loaded: conversation memory, evidence paging and the loader itself. */
export const CORE_TOOLS = Object.freeze(['research_memory_zoom', 'research_memory_recover', 'research_memory_read_message', 'research_memory_threads', 'research_context_files', 'inspect_turn_evidence', 'research_tool_latency', 'load_tools']);
export const MAX_GROUPS_PER_LOAD = 2;

const byTool = new Map(GROUPS.flatMap(g => g.tools.map(t => [t, g.id])));
export const groupOf = name => byTool.get(name) ?? null;
export const groupById = id => GROUPS.find(g => g.id === id) ?? null;

/** L0: one block per group that has at least one allowed tool. */
export function mapText(allowedNames) {
  const allowed = new Set(allowedNames);
  const lines = GROUPS.filter(g => g.tools.some(t => allowed.has(t))).map(g => {
    const count = g.tools.filter(t => allowed.has(t)).length, key = g.key.filter(t => allowed.has(t));
    return `${g.id} (${count}) — ${g.title}. Ask for: ${g.ask}. Not for: ${g.not}.${key.length ? ` Key: ${key.join(', ')}.` : ''} Gate: ${g.gate}. Returns: ${g.returns}.`;
  });
  return `Tool map. Only the tools of loaded groups are shown to you. Before your first lookup, call load_tools with the group ids you need (at most ${MAX_GROUPS_PER_LOAD} at a time) and a one-line why; groups a playbook names are already loaded. Load another group later only when the question needs it.\n${lines.join('\n')}`;
}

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
  return { name: 'load_tools', description: `Load up to ${MAX_GROUPS_PER_LOAD} tool groups from the tool map so their tools become available on your next step. Give a one-line why.`,
    inputSchema: { type: 'object', properties: { groups: { type: 'array', minItems: 1, maxItems: MAX_GROUPS_PER_LOAD, items: { type: 'string', enum: ids } }, why: { type: 'string', maxLength: 200 } }, required: ['groups', 'why'], additionalProperties: false } };
}
