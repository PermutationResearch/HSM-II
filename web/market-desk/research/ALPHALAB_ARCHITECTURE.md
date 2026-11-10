# Alpha Lab: observed architecture and research workflow

Evidence captured November 6, 2026. This maps externally observable behavior from the authenticated MCP tool schemas, a bounded live BTC probe, the signed-in agent reference, and REA's static analysis of the delivered agent-tools JavaScript. It is not source code for the server. Internal processes, databases, providers and deployment topology are not observable from these results.

```mermaid
flowchart LR
  A[Agent / web UI] --> B[Capabilities and metric catalog]
  B --> C[Coverage and feature preparation]
  C --> D[Labels and chronological folds]
  D --> E[Queued optimization job]
  E --> F[Random forest and extracted rules]
  F --> G[Train / holdout / full scoring]
  G --> H[Rule comparison and catalog]
  H --> I[Current firing and forward review]
```

The diagram describes responsibilities and data flow, **not** confirmed network services or storage components. MCP uses Streamable HTTP; the web app's `/api/*` endpoints use a browser session. The tool schemas are in [the captured MCP contract](alphalab-mcp-tools-2026-11-06.json); REA's completed [client evidence](/private/tmp/rea-alphalab-investigation/client-live-review.json) is local and temporary.

## 1. Discover and validate

`capabilities` supplies assets, goals, objectives, transform types, defaults and search budgets; `list_metrics` enumerates available metrics. `metric_history` gives coverage per metric, while `check_data` describes actual usable coverage after alignment, missing-data policy, transformation warmup and date selection. The schemas describe bottlenecks and time-series cross-validation windows.

Live probe: BTC MVRV and NUPL had reported metric history from 2009-01-03 through 2026-11-05. `check_data` reported usable aligned data starting 2010-07-17, 30 days of warmup, 12 transformed features from two metrics, and `locked: true`. This illustrates why metric history is not the same as model-ready history. The returned summary reported 5,926 usable days and three expanding cross-validation folds. `locked` means this account's plan restricts some data detail; it must not be interpreted as full raw-data access.

`label_stats` describes the label base rate and a perfect-foresight upper bound. `signal_lab` provides a one-feature threshold sweep, window/threshold grid and regression on future returns; `heuristic_lab` evaluates a two-condition threshold grid. These are exploratory screens, not proof of prospective profitability.

## 2. Launch and track a search

`find_signals` starts the Easy-mode search; `optimize` exposes the broader parameter set. Inputs include metric IDs, goal, transforms and periods, missing-data policy, trial count, seed, train dates and exclusions, holdout range, costs and scoring objectives. `cut_after_test` can exclude later dates. `get_job` reports queued, running, done or error state; job IDs are temporary (documented up to three days, possibly less). Saved catalog entries outlive the job by design, but the underlying storage implementation is unknown.

Live probe: one quick BTC `buy_zones` job with seed 42 transitioned from queued to done with five completed trials and returned 20 signal cards. It selected the `risk_adj` objective and five default metrics. Its echoed config reported six transforms, 0 bps fee plus 10 bps slippage per position change, a 30-day embargo, and explicit training and holdout dates. These are the settings **for this run**, not evidence that every run has them.

The returned label was `triple_barrier_long`: positive if the price rises two volatility units before falling two, within 30 days, using 20-day EWMA daily-return volatility. Other outcomes are negative. This label uses future prices to define the target; the 30-day embargo and chronology are therefore material to avoiding overlap leakage. The live run reported training through 2023-09-26 and holdout starting 2023-10-27.

## 3. Extract and compare rules

The `optimize` schema describes a random-forest hyperparameter search that balances classification quality with the selected trading objective. `get_heuristics` describes refitting a forest on the training window, then extracting positive-class leaf paths that bound exactly two features. Those boxes become rules; each is evaluated on training, holdout and full periods. Near-duplicate rules are folded based on overlap of firing dates; defaults are holdout-Sharpe ordering and 0.9 overlap.

Live probe: `get_heuristics` reported 343 rules and 69 near-duplicates dropped before returning the first three. The returned rows included feature IDs, bound values, leaf sample counts, signal counts and per-period performance. Passing one returned rule's exact bounds to `score_rule` produced **identical** in-sample, holdout and full metric objects. Its response also contained since-inception, 1-, 2-, 3-, 5-year and out-of-sample horizon summaries. These outputs demonstrate shared evaluation behavior for this example, but do not establish that the two tools use the same internal function.

Rule results are historical model outputs, not verified investment performance. Selecting or repeatedly ranking by holdout Sharpe consumes that holdout as a selection set; a fresh chronological test and prospective monitoring are still needed. Reproducing the full model requires precise data availability, labeling, embargo, transformations, fill and cost semantics, and metrics definitions, not just matching tool names.

## 4. Save and monitor

`save_strategy` records a discovered path; `list_catalog` and `strategy_detail` expose catalog results; `market_pulse` and the personal catalogue expose current firing and review views; retire, restore and adopt manage lifecycle. These functions are described by their schemas and UI; this probe did not save, retire, adopt or mutate any strategy. User and staff catalog behavior may differ.

## What this means for our products

- **Trenches:** local jobs use an exhaustive fixed grid, independent one-hour paper trades, an 80/20 split by default or an explicit holdout start and embargo, and an independent forward simulator. They are not the random-forest/label pipeline above. Local custom scoring accepts finite thresholds on three recorded features; catalog entries track only while the harness runs. Durable history, feature warmup, baseline comparison and an untouched forward period remain important limitations.
- **Pinechart:** chronological regime discovery can select among four illustrative regimes from completed pre-split replay markets and compare later scenarios. Treat these as simulator outputs; keep fee/latency/fill stress explicit, and never represent whole-market shadow results as the same experiment as post-feature replay.
- **THELMA:** predeclared rules can be ranked on eligible discovery-period decision outcomes and compared with later observations. Decision and filing facts must carry actual availability and observation times. Its delayed stock/SPY daily-bar collection and decision snapshots are not yet a full point-in-time filing-feature pipeline, and old date-only records remain ineligible.

No evidence here establishes source parity, MCP wire compatibility, production alpha, live execution, or deployment architecture. Source access and runtime entitlement may change.

## Additional bounded wire and job probe

On 2026-11-06, a fresh authenticated SDK connection returned 22 tools. One observed initialization took 785 ms, `tools/list` took 292 ms, and three sequential `capabilities` calls took 129, 132 and 152 ms. These are single-client, single-session samples, not a latency distribution or service-level objective. An additional quick BTC `buy_zones` job (five trials, seed 42, `wait_seconds: 0`) returned queued in 270 ms, running at the first five-second poll and done at the second. The two `get_job` calls took 205 and 753 ms; polling only brackets completion between the polls. No catalog writes, stress tests, or limits-exhaustion tests were performed.

REA 6.8.0 `inspect-web-network-capture` examined all three captured initialize, tools/list and capabilities exchanges. The deliberately sanitized [HAR](alphalab-mcp-sanitized-2026-11-06.har) excludes all request and response headers and contains no credential; [REA evidence](alphalab-rea-wire-2026-11-06.json) is a local analysis of that capture, not the server source. Its embedded artifact path describes the original temporary capture; use the included HAR as the durable copy. Provider limits, server internals, true end-to-end latency distributions, data rights and production reliability remain unverified.

## Bounded workflow retest

On November 6 (Toronto time), an authenticated probe ran BTC `label_stats`, `signal_lab`, `check_data`, one invalid-depth request, one five-trial quick search, `get_heuristics` and impurity importance. The quick search completed all five trials and returned 20 signal cards; its first three heuristic rows came from a response reporting 469 rules and 83 near-duplicates removed. The one-feature lab returned 13 threshold-sweep entries. `check_data` again reported `locked: true`. The invalid depth was rejected with the available depth names; this validates one invalid input, not a quota, rate limit, or maximum concurrency.

On the same completed job, `score_rule` reproduced one returned heuristic's `in_sample`, `holdout`, and `full` metric objects exactly. SHAP importance and a two-condition `heuristic_lab` call returned successfully. The observed feature identifiers describe a provider metric, forward fill with a three-period limit, and transforms including 30-period RSI and SMA with warmup trimming. This establishes that the identifiers encode those visible processing steps; it does not prove their hidden implementation or grant data rights.

[Sanitized call timings and output-field names](alphalab-workflow-observations-2026-11-06.json) are individual observations, not latency percentiles. In this run, label statistics took 447 ms, the one-feature lab 256 ms, data checking 634 ms, heuristic retrieval 1,013 ms, and impurity importance 139 ms. Subsequent individual calls took 213 ms for rule scoring, 469 ms for SHAP importance, and 353 ms for the two-condition lab. Network, load, data, and cache effects are unknown. REA 6.8.0 inspected all ten exchanges in the separate header-free local capture; the detailed capture and REA evidence remain temporary because they contain job-specific identifiers. No account catalog writes or stress tests were performed.

A separate `optimize` probe used one BTC trial, two metrics, seed 41, and a fixed 2022 test range with `cut_after_test: true`. The request returned queued in 230 ms; the first poll after three seconds returned done with one completed trial and three model entries. The returned configuration echoed the requested test range and cutoff flag. This verifies acceptance and echo for that request, not the server's inclusive-boundary convention or the absence of later data from every internal calculation.

For the completed quick-job model, `get_heuristics` with deduplication enabled reported 469 rules and 83 near-duplicates dropped; disabling deduplication reported the same 469 rules and zero dropped. Enabling single-condition rules reported 1,167 rules and 613 dropped in that run. Each request used `limit: 1`, so these are reported aggregate counts rather than a full independently verified rule inventory. A `limit: 0` call was rejected with a message stating that limits must be between 1 and 500. This is validation of one boundary, not a throughput or quota test.
