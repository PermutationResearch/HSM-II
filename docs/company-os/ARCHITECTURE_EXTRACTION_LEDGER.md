# Architecture Extraction Ledger

Source: `plans/UNIFIED-MASTER-REVIEW.md`, architecture items A2/A3/A5/A7/A8.

Canonical consolidation program: [Runtime Consolidation and Canonical-Path
Cutover](../plans/2026-07-22-runtime-consolidation-canonical-cutover.md), Beads
epic `hsm-th1`. This ledger supplies the extraction inventory for Gates 1, 5,
and 6; it must not evolve as a parallel architecture plan.

## Status

| ID | Target | Current state | Next safe migration |
|----|--------|---------------|---------------------|
| A2 | Move research modules to a `research/` workspace member | `research/hsm-research` exists as the ownership crate with metadata for `cass`, `dream`, `dspy`, `federation`, `harness`, `kuramoto`, and `prolog`. Root-crate compatibility still owns the implementation modules. | Move one leaf module behind a root-crate compatibility re-export. |
| A3 | Extract `hsm-core` crate for types only | `crates/hsm-core` exists with dependency-light domain/value types. `hsm-api-contract` re-exports the stable shared types it needs. Root crate still exports most runtime/domain types directly. | Migrate stable ID/status/value-object usages from root modules to `hsm-core`. |
| A5 | Extract shared API types | `crates/hsm-api-contract` exists and is used by `hsm_daemon`; Company OS re-exports shared response types instead of duplicating them locally. | Move stable response/request DTOs from `company_os::http_types` as they become cross-boundary contracts. |
| A7 | Remove RooDB/MySQL | `mysql_async` is optional behind default-on `legacy-roodb`. The root library now compiles with `--no-default-features`; legacy binaries/runtime paths still need RooDB replacements or explicit feature requirements. | Port one RooDB read/write path to Postgres Company OS memory, then turn `legacy-roodb` off by default after all runtime callers have replacements. |
| A8 | Consolidate binaries | `src/bin` still contains 38 binaries; `docs/company-os/BINARY_CONSOLIDATION_CATALOG.json` classifies every entrypoint against the 8-target consolidation plan. | Keep canonical product/eval binaries; convert demos/investigation one-offs into subcommands or scripts after A3 reduces shared type coupling. |

## Verified Evidence

- `bash scripts/cargo-reliable.sh check --lib --no-default-features --message-format short` passes for the root library after the A7 legacy-RooDB gates.
- `bash scripts/cargo-reliable.sh check --lib --message-format short` passes with default features and preserves existing RooDB behavior.
- `cargo test -p hsm-core -p hsm-research --message-format short` passes for the new extraction crates.

## Persistence Ownership

| Store | Code owner | Data owned | Status |
|-------|------------|------------|--------|
| PostgreSQL | `src/company_os/` | Company OS operational graph: tasks, agents, runs, memory, goals, DRIs, spend, promotions, evidence | Active, canonical |
| SQLite | `src/persistence/` | HSM-II local beliefs, skills, experiences, predictions, council decisions, trust edges, context snapshots, world snapshots | Active, local-only |
| MySQL/RooDb | `src/database.rs` | Code agent sessions, DSPy traces/demos, council claims, skill evidence, vault embeddings | Optional via `legacy-roodb`, candidate for removal |
| Bincode files | `src/embedded_graph_store.rs` | World state and embedding index snapshots | Active, local-only |
| LadybugDB | `src/persistence/ladybug_native.rs` | Native graph engine | Optional via `lbug`, not compiled by default |

## Data Overlap Map

| Data kind | Stored in | Overlap | Note |
|-----------|-----------|---------|------|
| Beliefs | SQLite, in-memory `HyperStigmergicMorphogenesis`, bincode snapshot | Yes | SQLite is query layer; in-memory is runtime; bincode is checkpoint. |
| Skills | SQLite, in-memory `SkillBank` | Yes | Same pattern as beliefs. |
| Code agent sessions | MySQL/RooDb | No | Unique to RooDb; migration target for A7. |
| DSPy traces | MySQL/RooDb | No | Unique to RooDb; migration target for A7. |
| World state | Bincode file, in-memory runtime | Yes | Acceptable checkpoint/runtime split. |

## Guardrails

- Do not delete RooDB/MySQL until all call sites have either Postgres replacements or explicit `legacy-roodb` feature gates.
- Do not move research modules without root-crate compatibility exports and compile proof for `--lib`.
- Do not consolidate binaries by deleting entrypoints that docs or scripts still reference.
- Prefer shared DTO extraction through `crates/hsm-api-contract`; prefer domain-only value objects through `crates/hsm-core`.
