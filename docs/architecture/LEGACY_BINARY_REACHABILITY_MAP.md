# Legacy Binary Reachability Map

The former Wave 2 quarantine binaries have been removed from the root source tree. The root no longer declares `legacy-binaries` or `legacy-roodb`; these are historical boundaries, not supported opt-in features.

| Retired source | Current reachability | Current product path |
| --- | --- | --- |
| `src/main.rs` (`hyper-stigmergy`) | Source removed; no explicit Cargo target | `src/bin/hsm_console.rs` is the default product run target |
| `src/bin/hypergraphd.rs` | Source removed; no explicit Cargo target | `hsm_console` / `hsm_daemon` own Company OS runtime paths |
| `src/bin/personal_agent.rs` | Source removed; no explicit Cargo target | Company OS AgentChat and governed worker paths |

`docs/company-os/BINARY_CONSOLIDATION_CATALOG.json` preserves these entries under `retired_binaries`. The extraction contract rejects source reintroduction until a reviewed architecture decision moves the entry back into the active inventory. It also rejects restoration of the removed MySQL dependency and quarantine features.

Verify with `node --test scripts/architecture-extraction-contract.test.mjs`.
