# Authoritative Runtime Inventory and Dependency Contract

Bead: `hsm-th1.2`

Machine inventory: `docs/company-os/RUNTIME_INVENTORY.json`

Rust entrypoints: `docs/company-os/BINARY_CONSOLIDATION_CATALOG.json`

## Authority

This document and its two JSON ledgers classify the repository's runtime
surfaces as `canonical`, `adapter`, `migration-only`, `research`, or `retire`.
The machine contract is `node scripts/runtime-inventory-contract.mjs`.
Adding a Rust binary or an inventory row with no owner, decision, migration
plan, or real path fails that contract.

The inventory covers twelve lifecycle/entrypoint rows, two canonical runtime
and adapter-contract facades, nine provider paths, six tool dispatch paths, six
context stores, five persistence families, eight non-Rust entrypoints, six
compatibility shims, and all 51 Cargo-discovered Rust binaries. Research and
compatibility paths remain real code, but they are not the supported Company OS
execution path.

### Canonical distribution roles

`hsm_console` remains the canonical Company OS product: it owns the supported
Company Console/API path and its governed product authority. `hsm_agent` has the separate `canonical-minimal`
distribution role: it is the supported installable
native headless executable over the product-neutral runtime contracts, not a
second Company OS product or ledger authority.

The distribution role does not create a tenth consolidation family. In the
binary catalog, `hsm_console` remains the sole `canonical` target and
`hsm_agent` remains in the existing `api` family, preserving all nine families
and exact parity with the 51 Cargo-discovered binaries. Releases use versioned
Linux/macOS platform archives, `SHA256SUMS`, and build provenance. The installer
requires an explicit version and prefix or bin directory, verifies the archive
before replacement, and does not install Rust or any other runtime.

## Dependency Contract

```mermaid
flowchart TD
  Console["company-console"] --> API["company-os-api target"]
  CLI["CLI, eval, native, external workers"] --> API
  Headless["hsm-agent-cli (local/CI adapter)"] --> Runtime["hsm-agent-runtime"]
  Headless --> Transport
  Headless --> Tools
  Runtime --> Kernel
  API --> Company["company-os-core target"]
  Company --> Transport["hsm-agent-transport"]
  Company --> Tools["hsm-agent-tools"]
  Company --> Context["hsm-agent-context"]
  Company --> Executor["hsm-executor"]
  Company --> Adapters["hsm-agent-adapters"]
  Adapters --> Transport
  Adapters --> Tools
  Adapters --> Context
  Adapters --> Kernel
  Transport --> Kernel["hsm-agent-core"]
  Tools --> Kernel
  Context --> Kernel
  Executor --> Kernel
```

Edges point from product/adapters toward dependency-light contracts. The
kernel never points back up. `hsm-agent-core` may directly depend only on
`serde`, `serde_json`, `thiserror`, and Tokio lifecycle primitives. It must not
depend on Postgres/SQLx, Company OS, Console, HTTP/provider clients, provider
SDKs, concrete tool registries, persistence stores, tenancy, credentials, or
the sibling context/tools/transport adapters. The contract script checks both
Cargo metadata and forbidden source couplings.

The two Company OS boxes are target ownership boundaries, not claims that the
root crate is already split. Gate 5 chooses the shared execution API; Gate 6
extracts these product layers without moving product concerns into the kernel.

`hsm-agent-adapters` is a composition-facing contract facade, not another
runtime loop. It re-exports the canonical provider, tool, context, and turn
traits and owns only the missing product-neutral memory, durable-effect,
governance, and governed-execution ports. Concrete Company OS, Postgres, HTTP,
provider, registry, and sandbox types remain above it. The detailed contract
and test matrix is in `STRICT_RUNTIME_ADAPTERS.md`.

`hsm-agent-runtime` is the one surface-neutral session API above the kernel. It
owns prompt acceptance, ordered observation, cancellation-to-terminal draining,
and terminal/result agreement without owning providers, tools, stores, or
product state. `hsm-agent-cli` is a focused local/CI adapter over that API and
the canonical transport. It directly consumes the dependency-light typed tool
ABI and explicitly enabled lazy MCP bridge from `hsm-agent-tools`; this does not
make Company OS or a concrete product registry part of the minimal kernel. Its
OpenAI-compatible HTTP mapping stays outside the kernel. The shared
`hsm-api-contract` may use `sha2` to compute canonical extension-envelope
digests without depending on a Company OS product layer. The inventory contract
forbids these reusable packages from importing the root monolith, Company OS,
stores, or concrete product registries.

`src/company_os/runtime_composition.rs` is a redacted diagnostic projector. Its
five direct reads of historical personal-agent provider/tool/catalog state are
explicitly budgeted by the shrink-only ratchet because hiding those bootable
paths would make the inventory incomplete. The projector cannot dispatch that
loop or activate runtime policy, and any sixth reference fails the contract.

## Supported Product Path

The supported path is:

1. Company Console or an authenticated CLI/native/external adapter calls the
   Company OS API/runtime boundary.
2. Company OS supplies tenant, task/run, policy, context admission, journal,
   recovery, tool governance, persistence, and receipts.
3. Provider-neutral transport executes a turn through `hsm-agent-core`.
4. Tools and code execute through the governed `ToolRegistry` and executor;
   direct Console/provider/tool loops are migration paths, not co-equal
   authorities.
5. Typed terminal events and receipts return through the same boundary.

## Duplicate-Path Ledger

| Duplicate | Current owners | Decision | Removal or isolation owner |
|---|---|---|---|
| Agent lifecycle loops | `hsm-agent-core`, Company OS runtime, enhanced-agent, coder-assistant, AutoContext, Console, harnesses | Kernel canonical; product/external adapters remain; old loops migrate, research-isolate, or retire | Gate 5 (`hsm-th1.5`) converges callers; Gate 7 (`hsm-th1.7`) removes superseded loops |
| Provider clients | `hsm-agent-transport`, Company OS gateway/recovery, root `llm`, `ollama_client`, Console provider client, RLM worker | Transport + Company OS adapter canonical; direct root/Console paths migration-only or retire | Gate 4 owns strict adapters; Gate 5 removes direct product calls |
| Tool registries | `hsm-agent-tools`, `src/tools/registry.rs`, executor MCP, Company OS MCP, Console skill route | Extracted contracts plus governed Company OS registry; MCP/Console are adapters | Gate 4 owns adapter contract; Gate 7 removes bypass-capable compatibility paths |
| Context assembly/storage | `hsm-agent-context`, Company OS context policy/repo, root manifest, personal prompt assembly, Console stream context | Kernel budgeting canonical; Company OS policy/persistence adapter; other paths migrate | Gates 4–6 |
| Operational persistence | Postgres Company OS, local SQLite, RooDB/MySQL, bincode, LadybugDB | Postgres canonical for product; local stores isolated; RooDB retires; Ladybug research-only | Gate 6 owns product extraction; Gate 7 owns retirement |
| Code execution | Company OS RLM, `services/executor`, Claude/AgentChat harnesses, Console fallback dispatch | Governed executor canonical execution adapter; callers converge on one API | Gate 5 |
| Dialogue/tool-cycle durability | Company OS dialogue store/migration, tool-cycle journal/resume, harness session logs | Company OS stores canonical; migrations/logs are compatibility or evidence adapters | Gates 4 and 7 |
| Rust executables | 51 Cargo binaries across canonical product, daemons, API, eval, ops, research, demo, legacy, and consolidation targets | `hsm_console` is canonical product server; all others are adapters, research, migration-only, or retire through the catalog mapping | Binary catalog notes + Gate 7 |

## Store Authority

- PostgreSQL under `src/company_os/` is the Company OS operational authority.
- SQLite, bincode, and optional LadybugDB are local/research stores and never
  establish product task, run, governance, or receipt truth.
- RooDB/MySQL is legacy and remains only behind explicit compatibility until
  its callers have replacements.
- Harness session logs and Console caches are projections/evidence, not
  canonical state.

## Gate Boundaries

This gate classifies and enforces; it does not delete paths. Any newly found
runtime surface must enter `RUNTIME_INVENTORY.json` with an owner and migration
decision before the inventory is considered current. Retirements happen only
after their named migration gate has focused compile/runtime proof.
