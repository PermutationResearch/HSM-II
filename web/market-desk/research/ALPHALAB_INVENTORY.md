# Alpha Lab inventory snapshot and commands

Captured November 6, 2026 through the authenticated Alpha Lab MCP. The [snapshot](alphalab-reference-2026-11-06.json) contains capabilities, 679 metric definitions (677 tagged for BTC), 72 shared catalog entries, and a market-pulse response. These are **definitions and results, not the underlying metric time series**. Some metric definitions expose variants; see their `variants` field for valid IDs. The personal catalog was not requested. Shared entries' `exported_by` fields were removed to avoid preserving account identifiers; other shared fields are retained. The configured credential was checked and is not in the snapshot.

The shared catalog call used `min_sharpe: -1000000` and `limit: 500`. It returned 72 rows, below the documented limit. There is no pagination argument in the captured schema; this is what that call returned, not proof that the provider has no other records or applies no additional filters. Catalog results and current firing information change over time and are historical snapshots, not investment advice.

## Offline CLI

Run these from the repository root. The CLI reads the snapshot and schemas locally and never connects to the MCP or accesses credentials. Output includes the capture timestamp.

```sh
node web/market-desk/research/alphalab-reference-cli.mjs summary
node web/market-desk/research/alphalab-reference-cli.mjs capabilities
node web/market-desk/research/alphalab-reference-cli.mjs metrics --asset BTC --query mvrv --limit 10
node web/market-desk/research/alphalab-reference-cli.mjs catalog --asset ETH --limit 20
node web/market-desk/research/alphalab-reference-cli.mjs tools --query optimize
node web/market-desk/research/alphalab-reference-cli.mjs pulse
```

Commands `metrics`, `catalog` and `tools` accept `--query` and `--limit` (1–500); `metrics` and `catalog` also accept `--asset`. Search matches serialized snapshot fields, including variant metadata. For all MCP tool input schemas, see [the authenticated MCP tool list](alphalab-mcp-tools-2026-11-06.json).

## Live MCP calls

The endpoint is `https://alphalab.glassnode.com/mcp/` over Streamable HTTP. Configure an MCP client with an agent key through its secure configuration; the key is a password and must not be committed or put into shell history. The project's Claude configuration was registered separately. `claude mcp list` checks the configured connections; the offline CLI above does not make live calls.

Tool-call examples use MCP names and arguments, not shell commands or the browser `/api/*` request schema:

```json
{"name":"capabilities","arguments":{}}
{"name":"list_metrics","arguments":{"asset":"BTC"}}
{"name":"metric_history","arguments":{"asset":"BTC","metrics":["mvrv","nupl"]}}
{"name":"check_data","arguments":{"asset":"BTC","goal":"buy_zones","metrics":["mvrv","nupl"]}}
{"name":"find_signals","arguments":{"asset":"BTC","goal":"buy_zones","depth":"quick","seed":42,"wait_seconds":0}}
{"name":"get_job","arguments":{"job_id":"JOB_ID_FROM_FIND_SIGNALS"}}
{"name":"get_heuristics","arguments":{"job_id":"JOB_ID_FROM_FIND_SIGNALS","model_id":"MODEL_ID_FROM_JOB","limit":10}}
{"name":"list_catalog","arguments":{"asset":"BTC","limit":10}}
```

A search starts a server-side job; IDs are temporary. The exact fields, defaults, descriptions and writable catalog operations are in the captured schemas. See [the architecture and observed workflow](ALPHALAB_ARCHITECTURE.md) for the completed probe and evidence limits.
