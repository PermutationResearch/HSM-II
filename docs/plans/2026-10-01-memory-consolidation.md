# Memory consolidation as governed agent work

Status: implemented on `feat/proactive-partials` (2026-10-01). Off by default.
Bead: `hsm-memory-consolidation-worker-vlce`.

## Decision

Consolidation runs as ordinary agent work, not as a hidden background model
call.

1. A nightly worker picks groups of related memories without calling a model.
2. For each new group it records one candidate and creates one task.
3. An agent drafts the consolidation, and the draft goes through
   `memory_arbitrator::consolidate_memory` with mandatory review.
4. A human approves every consolidated memory.

The model call therefore runs under the normal dispatch path, which supplies
budget lease, sealed guardrails, kill switches and receipts. A direct background
call would need its own unattended run and guardrail contract, plus a second
path for model calls.

## What the research says, and how it maps

Synthesis of 2023–2026 work, gathered on 2026-10-01. Several items are recent
preprints read at abstract level.

| Finding | Source | Here |
|---|---|---|
| Consolidate offline, not inline during a turn | Sleep-time Compute (arXiv 2504.13171); LightMem (ICLR 2026, arXiv 2510.18866) | Nightly worker; drafts are tasks |
| Cheap signals choose what to consolidate | RecMem (arXiv 2605.16045), up to 87% fewer construction tokens; Generative Agents (arXiv 2304.03442) | Groups by entity key, else context key, and only groups with new material since the last run (`company-os-core::memory_consolidation`) |
| Keep raw episodes and supersede instead of overwriting | Zep/Graphiti (arXiv 2501.13956); LightMem | Parents are never edited; the consolidation is a new row with `derives` edges |
| Repeated summarization drifts, so verify before consolidating | SSGM (arXiv 2603.11768); Xiong et al. (arXiv 2505.16067) | No summary of summaries (a consolidation is never a parent); quarantine plus human approval is the verification gate |
| Consolidated memory often loses to raw search on accuracy; contradiction handling is weak everywhere | MemoryAgentBench (ICLR 2026, arXiv 2507.05257); LongMemEval (arXiv 2410.10813) | Raw memories stay live; drafts must state disagreements, not resolve them |

## Pieces

- **`crates/company-os-core/src/memory_consolidation.rs`**: pure selection.
  - Groups are keyed by scope plus agent plus project, so private memory never
    merges with shared memory.
  - Each group has 2–64 parents, keeping the most recent ones.
  - Consolidations are excluded as parents.
  - A group needs at least one member created after the last run.
  - There is a per-run cap.
  - The idempotency key is a stable parent-set hash.
- **Migration `20261001102000`**:
  - `company_memory_consolidation_candidates`, unique per
    `(company_id, parent_set_hash)`, with statuses open, drafted, merged and
    superseded.
  - `company_memory_consolidation_state`, one daily claim per company.
  - Both tables have row-level security.
- **`src/company_os/memory_consolidation.rs`**: the supervised worker. It is
  off unless `HSM_MEMORY_CONSOLIDATION=1`.
  - It runs once per day per company.
  - `HSM_MEMORY_CONSOLIDATION_MAX_TASKS` sets the task cap (default 3).
  - `HSM_MEMORY_CONSOLIDATION_OWNER` sets the task `owner_persona`. When it is
    unset, tasks are left unassigned for an operator to route.
  - Each task copies the parent texts, bounded per parent and in total, with
    the drafting rules: keep every fact, add nothing, state disagreements.
- **`POST /api/company/companies/:id/memory-consolidation/:candidate_id/draft`**
  (`memory_consolidation_routes.rs`, nested in `company_memory` and guarded by
  `memory_mutation_guard_tx`).
  - It refuses a draft if any parent is no longer latest, and marks the
    candidate superseded.
  - It calls `consolidate_memory` with `RequireReview`. The outcomes are
    drafted (quarantined), merged (an exact duplicate of an existing memory),
    or refused (the candidate stays open).
  - Every outcome writes a receipt.
  - `GET .../memory-consolidation` lists candidates.
- **`company_memory_consolidate` tool**: the agent-facing call for the route.
  It is registered in the tool registry, classified as a mutation, and needs
  the `company_os:memory` principal scope.
- **Lineage fix in the review approval path.** The quarantine payload never
  stored consolidation parents, so approving a quarantined consolidation used
  to drop its lineage. `restore_consolidation_lineage_tx` now rebuilds the
  `derives` edges from the admission receipt (`consolidation_parent_ids`).

## Not done / known limits

- **Hardened mode.** `HSM_CREDENTIAL_BOUNDARY` limits model tools to
  `SAFE_MODEL_TOOLS` (`crates/company-os-core/src/credential_boundary.rs`).
  `company_memory_consolidate` is not on that list, so in that mode the agent
  cannot submit drafts. Adding it widens a security boundary and is an
  operator decision.
- **Duplicate drafts.** If the draft route's final update fails after
  `consolidate_memory` committed a quarantine, the candidate stays open and a
  retry can quarantine a second draft. A reviewer sees both.
- **No outcome labels yet.** Demoting memories that were in use when a task
  failed (Xiong et al.) is not implemented.
- **No eval baseline yet.** There is no raw-search baseline or
  knowledge-update eval set (LongMemEval style) to gate consolidation quality.

## Verification (2026-10-01)

- **Pure selection.** 8 unit tests pass in an isolated scratch crate.
  - Mutation check: allowing consolidations as parents turns
    `consolidations_are_never_parents` red.
- **Migrations.** All 461 migrations replay into a fresh `_sqlx_test_`
  database.
- **SQL behaviour.** A rolled-back psql script checked:
  - consolidations are flagged by the worker query;
  - the state claim works;
  - a duplicate parent set inserts nothing;
  - the parent-count and status CHECKs hold;
  - the live-parent check works;
  - the lineage-restore insert skips unknown parents;
  - tenant isolation holds.
- **Mutation-auth inventory.** The new draft route is registered as
  handler-owned with `SCOPE_MEMORY`. The inventory reports no errors for it.
- **Root crate.** `cargo check --offline --lib --bin hsm_console` passes.
- **Not run locally.** The `#[sqlx::test]` tests in `memory_consolidation.rs`
  and the root-crate unit tests in `memory_consolidation_routes.rs` have not
  run. The root `cfg(test)` build does not fit the 16 GiB machine, so they
  need CI.
