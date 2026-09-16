# Robinhood Chain notes

These September 2026 observations are starting hypotheses only. Re-verify each fact at use time and record the probes in `capabilities` or `coverage_limitations`.

| Item | Observed starting point | Required re-verification |
|---|---|---|
| Chain identity | Chain ID 4663 (`0x1237`) | Call `eth_chainId` on the actual RPC |
| Public RPC | `https://robinhood-rpc.publicnode.com`; official `https://rpc.mainnet.chain.robinhood.com` may rate-limit | Fetch the same recent header from each available provider and compare hash |
| Block cadence | Approximately 10 blocks/second | Compare timestamps at least 50 blocks apart |
| Logs | Broad unfiltered ranges may be rejected; single-block or `blockHash` queries may work | Probe a two-block unfiltered range and a block-hash query |
| State depth | Public endpoints may expose only a shallow historical state window | Probe `eth_call` at head minus 500 and record the deepest answer |
| Finality | `safe` and `finalized` may lag head by minutes | Fetch all three tags and record block/time deltas |
| Edge quirk | the public node's Cloudflare edge intermittently answered `403` to Node `fetch` POSTs (same payload `200` via curl); the official RPC served the same reads | retry on the other endpoint; record the 403 as a coverage limitation, never as a token finding |
| `eth_getLogs` caps (official RPC) | address-filtered 50k-block spans answered; any query matching > 10,000 logs → `-32000 … exceeds limit of 10000`; back-to-back calls → HTTP 429 | `fetchLogsAdaptive` in `scripts/lib/logs.mjs` handles both; expect ~1 req/s |
| Batching | JSON-RPC batches may be accepted subject to rate limits | Send a small batch and retain per-item results |
| Uniswap | A v4 PoolManager has been observed at `0x8366a39cc670b4001a1121b8f6a443a643e40951`; v2/v3 pools may coexist | Verify code and recent Initialize/Swap logs before use |
| Tokenized equities | Issuer contracts have been observed responding to `uiMultiplier()` (`0xa60bf13d`) and `oraclePaused()` (`0x7706ba52`) | Probe both on the exact target; names and symbols alone are claims |
| Chainlink | A Robinhood feed directory has been observed at `https://reference-data-directory.vercel.app/feeds-robinhood-mainnet.json` | Verify feed, decimals, heartbeat, phase-aware round ID, staleness, and plausibility |
| Blockscout API | `api/v2/smart-contracts/<addr>` and `api?module=contract&action=getabi` answer only with a browser-like `User-Agent`; a bare client gets the Cloudflare challenge page | send a UA; verified source there is *their* byte comparison — corroboration, not your reproduction |
| Explorer | `https://robinhoodchain.blockscout.com` | Use for discovery only and match every material claim to chain evidence |

Same-symbol impersonation is a specific risk on this chain. Exact address plus contract-level probes establish identity; the ticker does not.

Pin early because shallow historical state can make old calls unavailable. Historical questions may require an archive provider or a block-hash-pinned log replay. Prefer an event-time stablecoin leg for USD value; if using an oracle, retain feed and round provenance and staleness checks.

Treat hosted RPC output as provider testimony. Block-hash-pinned log responses whose hashes match the requested block are stronger; header-root verification is stronger when available.
