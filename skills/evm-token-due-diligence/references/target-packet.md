# Target packet and manifest

The packet is the frozen input every lane, artifact, and conclusion references. `scripts/rpc-pin.mjs` produces its machine-verifiable base; the analyst adds decision context. The same JSON grows into the manifest checked by `scripts/validate-manifest.mjs`.

## Shape

Schema: `evm-token-dd/manifest/v1`.

```jsonc
{
  "schema": "evm-token-dd/manifest/v1",
  "mode": "packet | focused | broad",
  "requested": { "chain_id": 4663, "address": "0x…" },
  "observed": { "chain_id": 4663, "chain_id_source": "eth_chainId", "address": "0x…" },
  "metadata": {
    "name": { "value": "…", "status": "resolved|unresolved|nonstandard", "note": "…" },
    "symbol": { "value": "…", "status": "…" },
    "decimals": { "value": 18, "status": "…" },
    "total_supply": { "value": "1000…", "status": "…" }
  },
  "pins": [{
    "chain_id": 4663, "role": "primary", "block_number": 123,
    "block_hash": "0x…", "timestamp_utc": "YYYY-MM-DDTHH:MM:SSZ",
    "header": { "number": "0x…", "hash": "0x…", "parentHash": "0x…", "timestamp": "0x…" },
    "rpc": { "url_redacted": "…", "method": "eth_getBlockByNumber", "params": ["0x…", false] }
  }],
  "runtime": {
    "status": "has-code|eoa|unknown", "code_hash": "0x…",
    "is_proxy": "true|false|null", "proxy_kind": "none|eip1967|eip1822|zeppelinos|beacon|eip1167|unknown",
    "implementation": null, "admin": null, "beacon": null
  },
  "launch": { "tx": "0x…", "block": 0, "platform": "…", "factory": "0x…", "factory_version": "…" },
  "scope": [{
    "address": "0x…", "chain_id": 4663, "role": "target|pool|locker|treasury|…",
    "provenance": "rpc-log|rpc-call|factory-event|launch-tx|eip1967-slot|user-supplied|derived|…",
    "runtime_status": "has-code|eoa|unknown", "code_hash": "0x…|null"
  }],
  "question": { "decision": "…", "scope": "…", "materiality": "…", "known_limitations": ["…"] },
  "checks": [], "findings": [], "ratings": {}, "summary": { "passed": [], "overall": "…" },
  "declarations": { "no_real_signing": true, "no_broadcast": true, "fork": { "used": false } },
  "coverage_limitations": [{ "what": "eth_getLogs 0..N", "error": "range too large" }],
  "report": { "path": "report.md", "target": { "chain_id": 4663, "address": "0x…" } }
}
```

Use integer strings for supply and token amounts; never floats. Unresolved metadata carries no value. Every chain in scope or findings gets its own pin. Every pass cites proven or strongly-supported evidence. A fork write requires a verified disposable fork, synthetic accounts, and counterfactual labeling.

## Pinning

- Capture `eth_getBlockByNumber(<tag>, false)` and retain the header. Use the returned numbered block tag for every `eth_call`, `eth_getStorageAt`, `eth_getCode`, and `eth_getBalance` that supports a current-state claim.
- If the provider prunes state, record the deepest block it can serve as a limitation and pin inside that window.
- Re-pin after crossing a chain boundary or when the old pin is no longer representative during a long investigation. Retain old pins for historical rows.
- Where supported, record `safe` and `finalized` watermarks and classify reorg exposure.

## Batching, caching, and deduplication

- Batch independent reads but preserve each item’s error.
- Cache by `(chain_id, address, block, method, params)`; never reuse a `latest` result as pinned evidence.
- Deduplicate by runtime code hash. Proxies with the same proxy runtime still require separate implementation and authority resolution.
- `proxy_kind: "none"` means every detection read succeeded and the code never delegates. `is_proxy: null` with `"unknown"` means the target can run code elsewhere (or a read failed) and its implementation is unresolved; treat it as upgradeable until the proxy authority/bytecode escalation in [deep-investigations.md](deep-investigations.md) proves otherwise. An empty admin slot is not "no upgrader": UUPS proxies keep upgrade authority in the implementation.
- Redact credentials from URLs before persisting artifacts.

## Optional lanes

A lane contains one risk surface or triggered track, the frozen packet, a block range, and a required output of evidence rows, findings, and unresolved questions. The integrator merges ledgers, resolves conflicts by evidence strength, and owns the verdict. Sequential execution remains the default.
