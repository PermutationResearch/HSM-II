# Add a research data source

A source is one folder. Its manifest registers its tools, routing group, progress labels and source deadlines. An exported factory supplies the tool schemas and handlers. Both the hosted chat and the standalone desk consume the generated registry; no per-source server, permission-list or chart wiring is needed for row comparisons. The source catalog discovers these adapters too.

```sh
node web/research/scripts/source.mjs new example --provider https://api.example.com --group onchain
# Implement sources/example/example.mjs and its fixture-backed contract.test.mjs.
node web/research/scripts/source.mjs check example
node web/research/scripts/source.mjs enable example
```

`new` creates a disabled draft and a deliberately failing test. Nothing is overwritten. `check` validates the exported tools against their manifest, group, labels and public read-only annotations, then runs the adapter's tests without inherited Node test-runner context. `enable` repeats those checks, enables the manifest and rebuilds `sources/index.mjs`. It changes the checkout, not the running release. List existing sources with `node web/research/scripts/source.mjs list`.

The small amount of source-specific code is intentional: a URL or OpenAPI schema cannot establish units, publication timing, pagination completeness or the meaning of missing values. Prove those before publishing an adapter. Tests are a local quality gate, not independent research-product qualification.

## Contract

- `manifest.json`: `research-source/v1`, a unique id, sibling reader module, `factory` export name, provider origin, authentication requirements, provider limits and terms/docs. Each tool names an existing group and progress label. `enabled: false` excludes a draft from the generated registry.
- Reader: Node built-ins only, under 20 KiB, no eager I/O and no imports of another source. `createTools(context)` synchronously returns ordinary research tools. Context may supply `fetchImpl` (and server-owned capabilities); the model never supplies a base URL, key or arbitrary HTTP request. Keep secrets out of results and manifests. Authenticated sources still need deliberate server-side credential wiring; this CLI does not invent OAuth support.
- Inputs: validate bounds in the handler as well as its JSON schema. Bound response bytes, timeout and pagination. State whether a list is a page or a complete universe. A timeout, 429 or invalid response must not become a successful empty list.
- Results: named units, provider identity, source URL, retrieval time, source time if supplied (otherwise null), response fingerprint and coverage/assumptions. Missing data is null; only measured zero is zero. Do not infer returns from volume, fees or TVL.
- Tests: fixture-backed success, malformed response, wrong identity, missing values, transport failure and limits. No live network or credentials in contract tests. Check a real response separately and retain it as evidence.

Normal tools already pass through the collector's deadlines, circuit breaker and evidence journal. Their `ev_` results can be reopened and charted with `visualize_data`; do not add a renderer for each provider. A tool-map description or playbook change still requires the fixed-model routing eval under `AGENTS.md`. Commit hooks, critic ownership and release approval remain the existing processes.

## Meteora example

```sh
node web/research/scripts/source.mjs check meteora
```

Ask: “Show five Meteora SOL-USDC DLMM pools ranked by liquidity. Compare 24-hour volume and fees, state the source timing, and show a table.” Then: “Inspect the first pool.”

`search_meteora_pools` returns a single page (up to 25 pools); `get_meteora_dlmm_pool` reads an exact address. The existing exact-lookup tool name and pool card are preserved; the legacy `createMarketData().meteoraPool()` API remains compatible. Both tools use the official [DLMM Data API](https://docs.meteora.ag/developer-guides/dlmm/api-reference/overview). The [pool endpoint](https://docs.meteora.ag/api-reference/dlmm/pools/pools) supports search, sorting and pagination. This adapter covers DLMM only. It does not cover DAMM, positions, swaps, wallet signing or orders.

TVL, volume and fee amounts retain their provider field names. Their units are explicitly unverified because the official API schema does not establish them; they must not be used as verified USD amounts in a cross-source comparison. Pool quote time is unavailable and stays null; retrieval time is recorded separately. APR/APY are omitted because the published annualization semantics are insufficient for our use. Fees are pool activity, not a user's net return. These limits travel with the result and its saved evidence.
