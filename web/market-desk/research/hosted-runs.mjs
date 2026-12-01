// Research runs for the hosted Research MCP (hosted Research MCP plan M3, 2026-11-24): the experiment families a
// customer's assistant can run, save in the customer's own store and come back to, and the price class of every
// offered tool, which Sentinel reads before it charges a call.
//
// Only families that work without the owner's machine are offered. Their data comes live from Coin Metrics Community
// (product free_crypto) or Polymarket's history (product polymarket), both through the market-data source; their other
// products read the owner's local files and simply answer that no such source is configured here. A family is offered
// only while market-data is a served source (hosted-catalog.mjs). Tools that freeze a rule into the owner's workspace
// catalog, the workspace and signal tools, and the Trenches jobs are not offered: they work on the owner's data.
//
// Classes:
//   free    reads the customer's own saved experiments, or lists and loads tools: costs nothing
//   lookup  one read of a data source (hosted-catalog.mjs)
//   run     a research computation: a search, or a replay that re-runs the saved search to verify it
// The class of call_tool is the class of the tool it runs; Sentinel resolves that from the arguments.

/** Tool name → class, for every research-run tool offered. */
export const RUN_TOOLS = Object.freeze({
  // Threshold searches. Every compare, fold, audit and inspect replays the saved search first.
  save_threshold_experiment: 'run', replay_threshold_experiment: 'run', compare_threshold_experiment: 'run',
  audit_threshold_search: 'run', inspect_threshold_trial: 'run', get_threshold_fold_evidence: 'run',
  list_threshold_fold_observations: 'run', inspect_threshold_observation: 'run',
  list_threshold_experiments: 'free', get_threshold_experiment: 'free',
  // Forests.
  save_forest_experiment: 'run', replay_forest_experiment: 'run', derive_forest_experiment: 'run',
  compare_forest_experiments: 'run', get_forest_heuristics: 'run', score_forest_path: 'run',
  list_forest_experiments: 'free', get_forest_experiment: 'free',
  // Label studies and label forests.
  save_label_experiment: 'run', replay_label_experiment: 'run', save_label_forest: 'run',
  list_label_experiments: 'free', get_label_experiment: 'free',
  // Lookback sensitivity grids.
  save_lookback_experiment: 'run', replay_lookback_experiment: 'run',
  list_lookback_experiments: 'free', get_lookback_experiment: 'free',
  // Feature relationships. Listing observations replays; inspecting one reads the retained snapshot.
  save_relationship_experiment: 'run', replay_relationship_experiment: 'run', list_relationship_observations: 'run',
  inspect_relationship_observation: 'free', list_relationship_experiments: 'free', get_relationship_experiment: 'free',
  // Free-crypto studies and the long-or-cash replays of a saved free-crypto rule.
  research_free_crypto: 'run', replay_crypto_threshold_portfolio: 'run', analyze_crypto_portfolio_risk: 'run',
  compare_crypto_portfolio_costs: 'run',
});

/** The source every offered run family reads through. */
export const RUN_SOURCE = 'market-data';

/** The run tools offered when `sourceIds` are served; a name missing from `tools` is an error, not a silent gap. */
export function hostedRunTools(tools, sourceIds) {
  if (!sourceIds.includes(RUN_SOURCE)) return [];
  const byName = new Map(tools.map(t => [t.name, t]));
  const missing = Object.keys(RUN_TOOLS).filter(name => !byName.has(name));
  if (missing.length) throw new Error(`hosted research runs name tools the research tools no longer have: ${missing.join(', ')}`);
  return Object.keys(RUN_TOOLS).map(name => byName.get(name));
}

/** Tool name → class for everything a hosted service offers: its lookups, its runs, and the starter tools. */
export function toolClasses({ lookups, runs }) {
  const classes = { load_tools: 'free', call_tool: 'free' };
  for (const tool of lookups) classes[tool.name] = 'lookup';
  for (const tool of runs) classes[tool.name] = RUN_TOOLS[tool.name];
  return classes;
}
