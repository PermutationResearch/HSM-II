# Evidence replay and cache boundaries

This describes the September 22 implementation. It is not a deployment receipt. The new memory-review and retained-skill-evidence migrations must be applied through the ordinary migration process before those paths work. Preexisting evidence without retained bytes remains unverifiable.

## Three separate claims

**Evidence.** A verified memory revision contains immutable candidate content, evidence IDs, a sealed deterministic predicate, and its explicit parent digest. The write path resolves tenant-bound settled `task_events` results and runs the predicate. Self-improvement retains the exact evaluator request, baseline/candidate output bytes, keywords, weights, thresholds, candidate digest, and dataset hash; apply recomputes its decision from those bytes. A hash check proves identity, not the truth of arbitrary prose or the quality of a keyword-based evaluation.

**Governance on the write.** Generated replies, imported beliefs, and optional promotion-derived memory enter `company_memory_quarantine`. Review requires the existing attested human owner/admin authority, cannot be performed by the author, and refuses a stale parent. Candidate → review → commit/archive history and `memory_revs` publication share a transaction. Trace-to-skill reruns carry the exact stored candidate body through the host-only request and recovery envelope; all counted traces must match that body hash. Retrieval rank confers no approval.

Ordinary write requests default to review regardless of source labels. Direct asserted notes require live human attestation; agent patches retain a candidate without changing the original. HTTP creation can return `202` with `candidate_id`, `memory_id: null`, and `evidence_state: "candidate"`. Imports report held candidates separately. Automated synthetic corpus seeding, including the full-blend retrieval benchmark, also requires reviewed fixture data under this policy; it cannot silently populate live memory for a benchmark.

**Postgres state.** Executable-plan recovery folds runtime admission, results, evidence, suspensions, and terminal events by `seq`; it does not load checkpoint rows. Retained memory revisions and skill bodies supplement existing event logs. This does **not** establish an event-only rebuild of every Company OS table, filesystem, or code-mode session. There is still no single checked compiler path shared by all bash, TypeScript, and MCP execution.

## Offline replay

The small API package can check an exported snapshot without Company OS, Postgres, network access, or a model:

```sh
RUSTC_WRAPPER= CARGO_BUILD_RUSTC_WRAPPER= \
  cargo run -p hsm-api-contract --example replay-evidence --offline < frozen.json
```

For a predicate, `frozen.json` contains:

```json
{
  "kind": "predicate",
  "verification": "replace with the retained ReplayVerificationV1 object",
  "evidence": [
    {
      "evidence": "replace with the retained PlanStepEvidenceV1 object",
      "artifact": "replace with its retained JSON result object"
    }
  ]
}
```

For plan reconstruction, use `kind: "plan"`, the sealed `plan`, `task_id`, `run_id`, and `events` array. Each event has `id`, `seq`, `event_type`, and `payload`; export the tenant/task/run stream in sequence order. Include settled results and evidence, runtime admission, suspension, and terminal events. Checkpoint events may be included, removed, or have corrupted payloads; the fold ignores them. Missing result/evidence pairs, altered bytes, inconsistent identities, and unsupported historical suspension records fail closed. The command bounds its input to 64 MiB.

The predicate command returns `accepted` and the verification digest. Rejection or malformed evidence exits nonzero. The plan command returns the reconstructed frontier/status. These commands do not approve a candidate or prove that a user-supplied export came from the database; freeze and authenticate the export separately. The runtime loader additionally verifies tenant scope and immutable event addresses.

## Cache inventory

| Name | Source of truth | Current invalidation / drop behavior | Limit |
| --- | --- | --- | --- |
| Model context compaction | Original transcript, tool journal, and retained spill artifacts | Deferred compaction invalidates on context-window drift; cleared outputs restore through the host. Dropping the compacted view does not publish memory or policy. | Cold-start restoration of every transcript artifact is not proven. The AgentChat history query currently selects the earliest 20 rows despite its “last 20” comment. |
| Embedding RAM cache | Input text + backend/model/dimension | Cache key includes embedding space and text; miss/restart recomputes. No committed content changes. | Superseded 2026-09-27: `migrations/20260927010000__memory_embedding_revision_fences.sql` stamps persistent vectors with `embedding_space`, `embedding_surface`, and `embedding_source_digest`; hybrid retrieval filters on all three (`src/company_os/company_memory_hybrid.rs`), and `src/bin/hsm_memory_embed_backfill.rs` re-embeds stale as well as missing vectors. Vectors written before that migration have no proven identity and stay cold until re-embedded. Application of the migration to a given database is not evidenced here. |
| Current workspace | Actual working file bytes, plus retained immutable snapshots for published revisions | Edits compare the current file digest; context projections re-read Postgres. | Uncheckpointed working files are **not disposable caches**. Deleting them has no established event-only recovery path. |
| Executable-plan checkpoints | Ordered admitted/settled plan events and sealed plan | Recovery rebuilds the frontier; checkpoint contents are ignored. | Legacy unscoped suspensions require reconciliation rather than guessed authority. |
| Code-mode checkpoints | Stored continuation values in `code_mode_checkpoint` events | Current code loads the latest checkpoint. | These are durable session state today. Dropping them resets continuation state; no independent event fold is implemented. |
| Deferred tool-schema catalog | Registered native definitions and discovered remote schemas | Local request catalog rebuilds from tool registrations/configuration; metadata-only dispatch is refused. | Remote discovery uses a single initialization cell; remote schema-revision invalidation is not established. A system-prompt digest does not prove schema-prefix identity. |

Evidence locations: `crates/hsm-agent-context/src/{manager,deferred}.rs`, `src/company_os/{company_memory_hybrid,context_projection,code_mode_receipts,prompt_prefix,mcp_discovery}.rs`, `src/tools/file_revision.rs`, `src/embed_cache.rs`, `crates/hsm-agent-transport/src/executor.rs`, and `src/company_os/executable_plan_runtime/replay.rs`.

## Verification boundary

The API replay and admission predicates have independent tests, including tampering and checkpoint deletion/corruption. Database regressions cover review authority, tenant scope, immutable content, parent conflicts, archive retention, candidate exposure, and recovery. Added SQLx tests and migrations still require execution against an isolated test database; source presence is not a pass. A full Company OS type check and root test run are separate requirements from the small-package tests.

Observed during this implementation:

| Check | Result |
| --- | --- |
| `hsm-api-contract` package tests | 150 passed (125 unit tests and 25 integration tests). |
| Offline `replay-evidence` binary | Built; synthetic frozen fixture accepted, altered result bytes rejected with exit 1. |
| Production candidate-effect replay module in isolated small Cargo harness | 5 passed; removing the output-hash check made its tamper test fail. |
| Memory-publication and trace-rerun authorization inventory regressions | Both passed; deliberate guard removal rejected. |
| Mutation authorization inventory | 477 routes; zero classification errors or undiscovered locking helpers at the completed check. |
| Root `cargo-reliable.sh check --lib` | No result: shared artifact lock prevented progress; owned waiting commands canceled, exit 130. |
| Root `cargo-reliable.sh test --lib` | Refused by disk guard, exit 78: 4,456,904 KiB available versus 25,165,824 KiB required. No override used. |
| SQLx regressions / new migrations | Not executed or applied. |

UNKNOWN: whole-root compilation and database integration. A successful root check, isolated migration application, and the added SQLx regressions are the artifacts needed to settle that question.

Remaining architecture work: a common checked execution IL; full projection reconstruction from retained state; event-derived code-mode continuation; remote-schema revision invalidation. These gaps cannot be fixed by prompt instructions. (Persistent-vector revision invalidation was closed by the 2026-09-27 migration noted above.)
