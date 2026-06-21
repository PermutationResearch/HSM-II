# Architecture Extraction Ledger

Source: `plans/UNIFIED-MASTER-REVIEW.md`, architecture items A2/A3/A5/A7/A8.

## Status

| ID | Target | Current state | Next safe migration |
|----|--------|---------------|---------------------|
| A2 | Move research modules to a `research/` workspace member | `research/hsm-research` now exists as the ownership crate with metadata for `cass`, `dream`, `dspy`, `federation`, `harness`, `kuramoto`, and `prolog`. Root-crate compatibility still owns the implementation modules. | Move one leaf module behind a root-crate compatibility re-export. |
| A3 | Extract `hsm-core` crate for types only | `crates/hsm-core` now exists with dependency-light `CompanyId` and `TaskState` value objects; `hsm-api-contract` re-exports them. Root crate still exports most runtime/domain types directly. | Migrate stable ID/status/value-object usages from root modules to `hsm-core`. |
| A5 | Extract shared API types | `crates/hsm-api-contract` exists and is used by `hsm_daemon`; Company OS now re-exports `ErrorResponse` from it instead of duplicating that type locally. | Move stable response/request DTOs from `company_os::http_types` as they become cross-boundary contracts. |
| A7 | Remove RooDB/MySQL | `mysql_async` is now optional behind the default-on `legacy-roodb` feature. `src/database.rs` remains active while legacy TUI, `hypergraphd`, CASS, DSPy, GEPA collection, and the Postgres promotion bridge are migrated. | Port one RooDB read path to Postgres Company OS memory, then turn `legacy-roodb` off by default after all callers have replacements. |
| A8 | Consolidate binaries | `src/bin` still contains 39 binaries; `docs/company-os/BINARY_CONSOLIDATION_CATALOG.json` now classifies every entrypoint against the 8-target consolidation plan. | Keep canonical product/eval binaries; convert demos/investigation one-offs into subcommands or scripts after A3 reduces shared type coupling. |

## Verified Blockers

- `cargo check --lib --no-default-features` now proves the remaining A7 compile blockers are unconditional RooDB/MySQL references in `src/database.rs` and `src/lcm/storage.rs`. The next A7 slice should add `#[cfg(feature = "legacy-roodb")]` compatibility modules or replace those call sites with Postgres-backed traits before disabling `legacy-roodb` by default.

## Persistence Ownership (A10)

| Backend | Owner Module | Data Stored | Status |
|---------|-------------|-------------|--------|
| **PostgreSQL** | `src/company_os/` | Company OS operational: tasks, agents, runs, memory, goals, DRIs, spend, promotions, evidence | Active, canonical |
| **SQLite** | `src/persistence/` | HSM-II local: beliefs, skills, experiences, predictions, council decisions, trust edges, context snapshots, world snapshots | Active, local-only |
| **MySQL/RooDb** | `src/database.rs` | Code agent sessions, DSPy traces/demos, council claims, skill evidence, vault embeddings | Optional (`legacy-roodb` feature), candidate for removal |
| **Bincode files** | `src/embedded_graph_store.rs` | World state + embedding index snapshots (`world_state.bincode`, `world_state.ladybug.bincode`) | Active, local-only |
| **LadybugDB** | `src/persistence/ladybug_native.rs` | Native graph engine (optional, feature-gated `lbug`) | Optional, not compiled by default |

### Data Overlap Map

| Data Kind | Stored In | Overlap? | Resolution |
|-----------|-----------|----------|------------|
| Beliefs | SQLite (`beliefs` table) + in-memory `HyperStigmergicMorphogenesis` + bincode snapshot | **Yes** — three sources | SQLite is query layer; in-memory is runtime; bincode is checkpoint. Acceptable if consistency is maintained. |
| Skills | SQLite (`skills` table) + in-memory `SkillBank` | **Yes** — two sources | Same pattern as beliefs. |
| Code agent sessions | MySQL/RooDb | No overlap | Unique to RooDb. Migration target for A7. |
| DSPy traces | MySQL/RooDb | No overlap | Unique to RooDb. Migration target for A7. |
| World state | Bincode file + in-memory | **Yes** — two sources | Bincode is checkpoint; in-memory is runtime. Acceptable. |

## Guardrails

- Do not delete RooDB/MySQL until all call sites have either Postgres replacements or explicit `legacy-roodb` feature gates.
- Do not move research modules without root-crate compatibility exports and compile proof for `--lib`.
- Do not consolidate binaries by deleting entrypoints that docs or scripts still reference.
- Prefer shared DTO extraction through `crates/hsm-api-contract`; prefer domain-only value objects through `crates/hsm-core`.
