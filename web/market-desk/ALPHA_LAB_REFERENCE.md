# Alpha Lab research reference

This is a product and research reference for Robinhood Trenches, Pinechart and THELMA. It is not a claim of compatibility with Alpha Lab's MCP schema.

## Evidence and limits

- On November 6, 2026, the signed-in browser displayed [Alpha Lab's compact specification](https://alphalab.glassnode.com/llms.txt) and full web API reference. Claude's MCP connection check succeeded, and an authenticated MCP SDK session obtained the [22 actual tool schemas](research/alphalab-mcp-tools-2026-11-06.json). The endpoint is `https://alphalab.glassnode.com/mcp/` over Streamable HTTP; the agent key belongs in a private credential configuration, never this repository.
- The prior investigation used [REA](https://github.com/morluto/rea) 6.8.0 on publicly delivered JavaScript. Its extracted client tool descriptions were inspected locally and support the workflow descriptions below. Analysis of the full bundle was partial because the worker ran out of heap. The browser request shape is not an MCP schema.
- The authenticated SDK successfully called `capabilities`, `list_metrics` for BTC and `list_catalog` with a limit of three. These calls and `tools/list` verify the observed contract, not server implementation or future availability. An earlier Python HTTP client was blocked by Cloudflare; that error did not establish that the key was invalid. REA's subsequent local analysis of the extracted public agent-tool JavaScript completed; it describes the delivered client, not the private server implementation. Never commit an agent key or ask for one in chat.

## Reported tool inventory

The supplied specification lists 22 tools:

| Area | Tools |
| --- | --- |
| Discovery | `whoami`, `capabilities`, `list_metrics`, `metric_history`, `check_data`, `label_stats` |
| Research | `signal_lab`, `heuristic_lab`, `find_signals`, `optimize`, `get_job` |
| Analysis | `get_heuristics`, `score_rule`, `feature_importance` |
| Catalogue | `save_strategy`, `list_catalog`, `strategy_detail`, `market_pulse`, `my_catalogue`, `retire_strategy`, `restore_strategy`, `adopt_strategy` |

The live `capabilities` call returned BTC, ETH, SOL and BNB; `buy_zones` and `top_zones`; quick, balanced and deep budgets of 5, 15 and 30 trials; and 679 metrics overall. The BTC-filtered `list_metrics` call returned 677. The signed-in specification says jobs are retained for up to three days, possibly less. These are Alpha Lab settings, not defaults suitable for our products.

The extracted client describes coverage, missingness and feature warmup checks; threshold and window sweeps; asynchronous jobs; repeated seeded searches with a fixed test window; readable rules scored on training and holdout data; arbitrary rule scoring; and a catalogue used for comparison and forward review. These are useful design targets, not verified server internals.

The authenticated schemas add concrete details: `optimize` accepts a seed, selected metrics and transforms, test range and training exclusions, fees and slippage, missing-data policy, trial count and wait time. Its schema defaults to five trials, zero fee bps and ten slippage bps. `get_heuristics` defaults to holdout Sharpe sorting and overlapping-rule deduplication. `score_rule` requires a job ID and feature ID, and accepts lower/upper bounds for one or two features. Consult the captured schemas for exact fields rather than copying the browser API's request shape.

A detailed [observed architecture and workflow map](research/ALPHALAB_ARCHITECTURE.md) includes a live five-trial probe and rule-rescoring comparison. The [inventory and commands](research/ALPHALAB_INVENTORY.md) include the 679-metric snapshot, shared catalog and offline CLI. The [capability audit](research/ALPHALAB_CAPABILITY_AUDIT.md) covers additional features and remaining unknowns. The [data provenance and CLI review](research/ALPHALAB_DATA_AND_CLI_REVIEW.md) documents source and timestamp limitations and command checks.

## Our implementation and gaps

**Trenches:** the current MCP research tools read a deliberately exported aggregate. `check_research_data` reports its coverage, `find_research_rules` lists previously computed candidates, and `get_research_heuristics` and `score_research_rule` retrieve saved results. They do not initiate jobs or score arbitrary rules. The separate local stdio research MCP can start fixed-grid jobs, score user-supplied thresholds, and save and retire catalog signals; the runner monitors saved local signals and published candidates while it is running. The paper harness uses simulated costs and chronological splits. Missing historical flow, concentration, execution detail and insufficient samples limit conclusions. See [HARNESS.md](HARNESS.md) and [AGENT_API.md](AGENT_API.md).

**Pinechart:** regime replay compares modeled quote policies and assumptions. A locally frozen rule can be compared with uniquely matched shadow settlements, subject to coverage and timing constraints. Whole-market shadow results and post-window replay are different experiments; shadow policy provenance, fill assumptions and forward evidence remain limitations.

**THELMA:** point-in-time rules, local hypothesis records and delayed stock/SPY observations provide a beginning for decision research. Exact feature availability, filing-derived decision facts, durable production collection and matured outcomes remain prerequisites for meaningful forward comparisons. Local hypothesis timestamps are not independently attested.

Priorities across products: make coverage and provenance explicit; collect relevant facts durably before discovery; use reproducible search settings and separated time windows; evaluate costs and baselines; then add job lifecycle, arbitrary scoring and catalogue operations only as supported by the product's data and use cases. Treat repeatedly inspected holdouts as exploratory and keep simulated results distinct from live execution.

## Exact contract, if authorized access exists

Compare the captured `tools/list` schemas with any proposed protocol compatibility work. Refresh the snapshot when needed using an approved credential mechanism. Record only non-secret schema and observed behavior; do not store credentials, private account results or assumptions derived from browser-only endpoints.
