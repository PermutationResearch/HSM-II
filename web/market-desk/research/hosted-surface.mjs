// The hosted Research MCP's tool surface (build plan S3, owner 2026-11-26): the ~120 tools the hosted service offers
// (hosted-catalog.mjs lookups, hosted-runs.mjs runs) served as about 37 named tools, so an assistant chooses among few,
// plainly labelled tools instead of loading groups (load_tools) and running tools by name (call_tool). Anthropic finds
// tool choice degrades past 30-50 tools; directory review wants a title and a read/write label on every tool, and one
// tool may not mix reading and writing. The local desk keeps its own tools, load_tools and call_tool.
//
// A merged tool names one choice argument (`view`, `venue`, `family`...) whose values each run one existing tool with
// the rest of the arguments; the existing tool still checks its own arguments. Every merged tool reaches tools of one
// price class (Sentinel prices by tool name) and one read/write label. Reads of the account's own saved work carry a
// write label in the research tools (they open the account's store), so those merged tools are relabelled read-only.
// Descriptions are built from each chosen tool's own first sentence and arguments, so they follow the tools.
//
// A tool the service does not offer (RESEARCH_HOSTED_SOURCES narrows the sources) drops out of its merged tool, and a
// merged tool with no choice left is not offered; tests/hosted-surface.test.mjs checks that every offered tool is
// reached exactly once with the full source list.

import { validateArguments } from '../../research/core/mcp-rpc.mjs';
import { RUN_TOOLS } from './hosted-runs.mjs';

const FAMILIES = ['threshold', 'forest', 'label', 'lookback', 'relationship'];
const perFamily = (pattern) => Object.fromEntries(FAMILIES.map(f => [f, pattern.replace('*', f)]));

/** The merged tools: a choice argument and the tool each of its values runs, or one tool under a new name. */
export const SURFACE = Object.freeze([
  // Markets and prices
  { name: 'market_coins', title: 'Coin search and prices', about: 'Find CoinGecko coin ids, or read indicative prices for up to 100 of them.', pick: 'view', of: { search: 'search_coingecko_coins', prices: 'get_coingecko_quotes' } },
  { name: 'market_price_history', title: 'Price history', about: 'Read price history for stocks, ETFs and indexes, Hyperliquid perpetuals, or CoinGecko coins.', pick: 'source', of: { stocks: 'get_yfinance_market_data', hyperliquid: 'get_hyperliquid_candles', coingecko: 'get_coingecko_history' } },
  { name: 'market_macro_board', title: 'Macro board', tool: 'get_macro_board' },
  // Perpetuals
  { name: 'perp_market', title: 'Perpetual market data', about: 'Read one perpetual market: recent trades, funding, open interest, or the Backpack order book.', pick: 'view', of: { trades: 'get_trades', funding: 'get_funding', open_interest: 'get_open_interest', order_book: 'get_backpack_depth' } },
  { name: 'perp_boards', title: 'Perpetual boards', about: 'Rank perpetual markets: the funding board, or builder-deployed Hyperliquid markets.', pick: 'board', of: { funding: 'perp_funding_board', builder_markets: 'builder_perp_markets' } },
  { name: 'perp_liquidations', title: 'Liquidations', about: 'Read liquidations: recent single orders, or a history by interval.', pick: 'view', of: { recent: 'get_liquidations', history: 'liquidation_history' } },
  { name: 'perp_basis_and_cost', title: 'Basis, funding and trading cost', about: 'Check spot-perpetual basis, the full cost of holding a perpetual, dated-futures basis, or Thalex funding.', pick: 'check', of: { basis: 'basis_check', true_cost: 'true_cost', futures_basis: 'futures_basis', thalex_funding: 'thalex_funding' } },
  // Options and volatility
  { name: 'options_chain', title: 'Option chains and flow', about: 'Read an option chain, its dealer exposure, open interest by strike, or large block trades.', pick: 'view', of: { chain: 'option_chain', exposure: 'option_chain_exposure', open_interest: 'options_open_interest', block_trades: 'options_block_trades' } },
  { name: 'options_volatility', title: 'Implied volatility', about: 'Read implied volatility: skew, term structure, an explorer view, DVOL history, historical option metrics, or Thalex volatility history.', pick: 'view', of: { skew: 'vol_skew', term_structure: 'vol_term_structure', explorer: 'volatility_explorer', dvol: 'dvol_history', historical_metrics: 'options_historical_metrics', thalex_history: 'thalex_volatility_history' } },
  { name: 'spot_volatility', title: 'Realized spot volatility', about: 'Measure realized spot volatility from Kraken or Coinbase, or Coinbase jump variation.', pick: 'source', of: { kraken: 'kraken_spot_volatility', coinbase: 'coinbase_spot_volatility', coinbase_jumps: 'coinbase_realized_jump_variation' } },
  { name: 'options_payoff', title: 'Option payoff', tool: 'options_payoff' },
  { name: 'thalex_pnl', title: 'Thalex P&L and carry', about: 'Replay Thalex profit and loss, attribute it for an option or a combination, or read carry history and a carry heatmap.', pick: 'view', of: { historical: 'thalex_historical_pnl', option_attribution: 'thalex_option_pnl_attribution', combo_attribution: 'thalex_combo_pnl_attribution', carry_history: 'thalex_carry_history', carry_heatmap: 'thalex_carry_heatmap' } },
  { name: 'thalex_risk', title: 'Thalex option risk', about: 'Read a Thalex option grid, an option or combination risk grid, or a subjective valuation or volatility risk premium.', pick: 'view', of: { option_grid: 'thalex_option_grid', risk_grid: 'thalex_option_risk_grid', combo_greeks: 'thalex_combo_greeks', subjective_valuation: 'thalex_subjective_valuation', subjective_vrp: 'thalex_subjective_vrp' } },
  { name: 'thalex_hedge_replay', title: 'Thalex hedge replays', about: 'Replay a delta-hedging strategy on Thalex history.', pick: 'strategy', of: { delta_hedge: 'thalex_delta_hedge_replay', delta_follower: 'thalex_delta_follower_replay', option_delta_follower: 'thalex_option_delta_follower' } },
  { name: 'thalex_backtest', title: 'Thalex backtests', about: 'Backtest or simulate a Thalex options strategy, or sweep its parameters.', pick: 'kind', of: { rolling: 'thalex_rolling_backtest', auto_rolling: 'thalex_auto_rolling_backtest', parameter_sweep: 'thalex_backtest_parameter_sweep', strategy_simulation: 'thalex_strategy_simulation', stop_comparison: 'thalex_stop_comparison' } },
  // Prediction markets
  { name: 'prediction_search', title: 'Prediction market search', about: 'Search Polymarket or Kalshi markets by words.', pick: 'venue', of: { polymarket: 'search_polymarket', kalshi: 'search_kalshi' } },
  { name: 'prediction_market', title: 'Prediction market book and history', about: 'Read one Polymarket outcome or Kalshi market: its order book or its price history.', pick: 'view', of: { polymarket_book: 'get_polymarket_book', polymarket_history: 'get_polymarket_price_history', kalshi_book: 'get_kalshi_book', kalshi_history: 'get_kalshi_history' } },
  { name: 'prediction_boards', title: 'Prediction market boards', about: 'List the most traded markets, markets resolving soon, or price gaps between venues.', pick: 'board', of: { top: 'top_prediction_markets', resolving_soon: 'resolution_calendar', divergence: 'divergence_scan' } },
  { name: 'prediction_checks', title: 'Prediction market checks', about: 'Compare one question across Polymarket and Kalshi, check how much a book absorbs, or study a Kalshi series\' calibration.', pick: 'check', of: { compare_venues: 'compare_prediction_venues', liquidity: 'liquidity_check', kalshi_calibration: 'study_kalshi_calibration' } },
  // On-chain and DeFi
  { name: 'onchain_bitcoin', title: 'Bitcoin chain metrics', about: 'Read a Bitcoin chain metric, or search the metric catalogue.', pick: 'view', of: { metric: 'bitcoin_chain_metric', search: 'search_bitcoin_chain_metrics' } },
  { name: 'onchain_overview', title: 'On-chain activity, TVL and protocols', about: 'Read a chain\'s activity, its total value locked, or one protocol\'s state.', pick: 'view', of: { activity: 'onchain_metrics', chain_tvl: 'get_free_chain_tvl', protocol: 'protocol_state' } },
  { name: 'defi_pools', title: 'DeFi pools', about: 'List or quote Metric pools, or search and read Meteora DLMM pools.', pick: 'view', of: { metric_pools: 'metric_pools', metric_quote: 'metric_quote', meteora_search: 'search_meteora_pools', meteora_pool: 'get_meteora_dlmm_pool' } },
  { name: 'solana_tokens', title: 'Solana tokens', about: 'Read a Solana token, a pump.fun token, or a pump.fun board.', pick: 'view', of: { token: 'solana_token', pumpfun_token: 'pumpfun_token', pumpfun_board: 'pumpfun_board' } },
  { name: 'lending_markets', title: 'Lending markets', about: 'List Morpho lending markets, read one market\'s history, or compare lending rates for an asset across venues.', pick: 'view', of: { morpho_markets: 'list_morpho_markets', morpho_history: 'get_morpho_market_history', compare: 'compare_lending' } },
  { name: 'coin_metrics', title: 'Coin Metrics community data', about: 'Find Coin Metrics community metrics for an asset, read their definitions, or read their daily data.', pick: 'view', of: { catalog: 'list_free_crypto_metrics', definitions: 'describe_free_crypto_metrics', data: 'get_free_crypto_metrics' } },
  // News and calendars
  { name: 'news_and_events', title: 'News, halts and calendars', about: 'Read headlines for a ticker, trading halts, Truth Social posts, the earnings calendar, or sports scores.', pick: 'feed', of: { headlines: 'get_ticker_headlines', trading_halts: 'get_trading_halts', truth_social: 'get_truth_social_posts', earnings: 'earnings_calendar', sports: 'get_sports_scoreboard' } },
  // Research runs: each saves or computes in the account's own store
  { name: 'research_save_experiment', title: 'Save a research experiment', about: 'Run a research search and save it as an experiment in this account, for replay later.', pick: 'family', of: perFamily('save_*_experiment') },
  { name: 'research_replay_experiment', title: 'Replay a saved experiment', about: 'Re-run a saved experiment on its stored data and check that it reproduces.', pick: 'family', of: perFamily('replay_*_experiment') },
  { name: 'research_forest_models', title: 'Derive forest models', about: 'Derive a new forest from a saved forest experiment, or fit a forest on a saved label experiment.', pick: 'kind', of: { derive: 'derive_forest_experiment', label_forest: 'save_label_forest' } },
  { name: 'research_threshold_review', title: 'Review a threshold search', about: 'Compare a saved threshold search with its baselines, audit it, or inspect one random draw.', pick: 'view', of: { compare: 'compare_threshold_experiment', audit: 'audit_threshold_search', trial: 'inspect_threshold_trial' } },
  { name: 'research_evidence', title: 'Experiment evidence', about: 'Read the evidence behind a saved threshold or relationship experiment: folds, fold observations, or one observation.', pick: 'view', of: { threshold_folds: 'get_threshold_fold_evidence', threshold_fold_observations: 'list_threshold_fold_observations', threshold_observation: 'inspect_threshold_observation', relationship_observations: 'list_relationship_observations' } },
  { name: 'research_forest_analysis', title: 'Analyse forest experiments', about: 'Compare saved forest experiments, read a forest\'s heuristics, or score one decision path.', pick: 'view', of: { compare: 'compare_forest_experiments', heuristics: 'get_forest_heuristics', score_path: 'score_forest_path' } },
  { name: 'research_crypto_portfolio', title: 'Crypto portfolio from a saved rule', about: 'Replay a saved free-crypto threshold rule as a daily portfolio, or analyse its risk or its costs.', pick: 'analysis', of: { replay: 'replay_crypto_threshold_portfolio', risk: 'analyze_crypto_portfolio_risk', costs: 'compare_crypto_portfolio_costs' } },
  { name: 'research_free_crypto', title: 'Explore Coin Metrics as research data', tool: 'research_free_crypto' },
  // The account's own saved work: free to read
  { name: 'research_list_experiments', title: 'List saved experiments', about: 'List this account\'s saved experiments of one family.', pick: 'family', of: perFamily('list_*_experiments'), readsOwnWork: true },
  { name: 'research_get_experiment', title: 'Read a saved experiment', about: 'Read one of this account\'s saved experiments.', pick: 'family', of: perFamily('get_*_experiment'), readsOwnWork: true },
  { name: 'research_relationship_observation', title: 'Read a relationship observation', tool: 'inspect_relationship_observation', readsOwnWork: true },
].map(entry => Object.freeze(entry)));

/** Offered tools the surface leaves out, and why. */
export const LEFT_OUT = Object.freeze({
  open_thalex_app: 'it opens an interactive application inside the research chat page, and the hosted service serves no pages',
});

const classOf = name => RUN_TOOLS[name] ?? 'lookup';
const reached = entry => (entry.tool ? [entry.tool] : Object.values(entry.of));

/**
 * A description's first sentence, cut at a word to SENTENCE_CHARS. Every call carries the whole list, so a choice line
 * stays bounded; its arguments keep their own descriptions in the schema.
 *
 * 2026-11-29, against the desk's 3-repeat Claude run: cutting choice lines to 90 characters saved 17% of the list but
 * dropped tool accuracy to 0.912, while full lines (240) scored 0.947-0.965, matching the starter list, at about twice
 * the input tokens per correct pick. The tokens come from the caller's own assistant limits, so keep full lines and
 * treat the budget as a growth guard (tests/hosted-surface.test.mjs) rather than a routing target.
 */
export const SENTENCE_CHARS = 240;
function firstSentence(text) {
  const clean = String(text ?? '').replace(/\s+/g, ' ').trim();
  const end = clean.search(/[.!?](\s+[A-Z(]|$)/);
  const sentence = end < 0 ? clean : clean.slice(0, end + 1);
  if (sentence.length <= SENTENCE_CHARS) return sentence;
  // Cut at the last clause break that keeps at least half, else at the last word.
  const cut = sentence.slice(0, SENTENCE_CHARS - 1), clause = Math.max(...[':', ';', ' (', ', ', ' or '].map(m => cut.lastIndexOf(m)));
  let at = clause >= SENTENCE_CHARS / 2 ? clause : Math.max(cut.lastIndexOf(' '), SENTENCE_CHARS / 2);
  const kept = cut.slice(0, at);
  // A cut inside a parenthesis ends before it instead.
  if ((kept.match(/\(/g) ?? []).length > (kept.match(/\)/g) ?? []).length) at = kept.lastIndexOf('(');
  return `${cut.slice(0, at).replace(/[\s,;:(]+$/, '')}…`;
}

const argumentList = schema => Object.keys(schema?.properties ?? {}).map(p => ((schema.required ?? []).includes(p) ? `${p}*` : p)).join(', ');

/**
 * One property for the merged schema: the shared definition, or, when the choices define it differently, its common
 * type, every value any choice allows, and the first description. The chosen tool checks the exact rule.
 */
function mergedProperty(definitions, pick) {
  const same = key => new Set(definitions.map(d => JSON.stringify(d[key]))).size === 1;
  if (new Set(definitions.map(d => JSON.stringify(d))).size === 1) return definitions[0];
  const merged = {};
  if (same('type') && definitions[0].type) merged.type = definitions[0].type;
  if (merged.type === 'array') merged.items = same('items') && definitions[0].items ? definitions[0].items : {};
  if (definitions.every(d => Array.isArray(d.enum))) merged.enum = [...new Set(definitions.flatMap(d => d.enum))];
  const described = definitions.find(d => d.description)?.description;
  merged.description = `${described ? `${described} ` : ''}Depends on ${pick}.`;
  return merged;
}

function labels(entry, tools) {
  const cls = classOf(tools[0].name);
  return {
    readOnlyHint: entry.readsOwnWork ? true : tools[0].annotations?.readOnlyHint === true,
    destructiveHint: false,
    openWorldHint: cls !== 'free',
  };
}

/** The merged tools over `offered`, the tools one account's research-tools set offers. */
export function hostedSurface(offered) {
  const byName = new Map(offered.map(t => [t.name, t]));
  const surface = [];
  for (const entry of SURFACE) {
    if (entry.tool) {
      const tool = byName.get(entry.tool);
      if (!tool) continue;
      surface.push({ name: entry.name, title: entry.title, description: tool.description, inputSchema: tool.inputSchema, annotations: labels(entry, [tool]), handler: args => tool.handler(args) });
      continue;
    }
    const choices = Object.entries(entry.of).filter(([, name]) => byName.has(name));
    if (!choices.length) continue;
    const tools = choices.map(([, name]) => byName.get(name));
    const definitions = new Map();
    for (const tool of tools)
      for (const [prop, rule] of Object.entries(tool.inputSchema?.properties ?? {})) definitions.set(prop, [...(definitions.get(prop) ?? []), rule]);
    const properties = { [entry.pick]: { type: 'string', enum: choices.map(([value]) => value), description: 'See the tool description.' } };
    for (const [prop, rules] of definitions) properties[prop] = mergedProperty(rules, entry.pick);
    const description = `${entry.about} Set ${entry.pick} to one of: ${choices.map(([value, name]) => `"${value}": ${firstSentence(byName.get(name).description)} (${argumentList(byName.get(name).inputSchema)})`).join(' ')}`;
    surface.push({
      name: entry.name,
      title: entry.title,
      description,
      inputSchema: { type: 'object', properties, required: [entry.pick], additionalProperties: false },
      annotations: labels(entry, tools),
      async handler(args = {}) {
        const { [entry.pick]: choice, ...rest } = args;
        const tool = byName.get(entry.of[choice]);
        if (!tool) throw new Error(`${entry.pick} must be one of ${choices.map(([value]) => value).join(', ')}`);
        const problem = validateArguments(tool.inputSchema ?? {}, rest);
        if (problem) throw new Error(`${entry.pick} "${choice}": ${problem}`);
        return tool.handler(rest);
      },
    });
  }
  return surface;
}

/** The research tool a call to a merged tool runs, or null when the name or choice is not one of the surface's. */
export function resolveSurfaceCall(name, args = {}) {
  const entry = SURFACE.find(e => e.name === name);
  if (!entry) return null;
  return entry.tool ?? entry.of[args?.[entry.pick]] ?? null;
}

/** Each merged tool's price class, for Sentinel (`research/tool_classes`). */
export function surfaceClasses({ lookups, runs }) {
  const offered = new Set([...lookups, ...runs].map(t => t.name));
  const classes = {};
  for (const entry of SURFACE) {
    const present = reached(entry).filter(name => offered.has(name));
    if (present.length) classes[entry.name] = classOf(present[0]);
  }
  return classes;
}
