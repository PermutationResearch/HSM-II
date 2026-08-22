# Persona Sidecar Dependency Integration

Company OS should not permanently reimplement the external sidecars. The local
adaptation helpers are only the contract layer: they normalize inputs, preserve
safe failure semantics, and keep evidence packs honest while the real
dependencies are introduced.

## Dependency Strategy

| System | Production role | Integration mode | Current gate |
| --- | --- | --- | --- |
| `beads_rust` / `br` | Local-first task ledger, dependency commands, JSONL sync, schemas, audit, ready/blocked work. | Required external CLI first; future direct Rust library only if upstream exposes stable library APIs. | `br` must be installed and the repo must be initialized with `.beads`. |
| `beads_viewer` / `bv` | Graph triage, priority, dependency plans, robot-mode recommendations, agent briefs. | Required external CLI consuming the same `.beads` workspace. | `bv -robot-next -format json` must succeed in the target repo; `bv -robot-plan`, `bv -export-graph`, and `bv -agent-brief` feed the evidence pack. |
| `cass_memory_system` / `cm` | Durable episodic/procedural memory, confidence, anti-pattern learning. | Required external CLI or sidecar service after command/API contract is pinned. | `cm doctor --json`, `cm quickstart --json`, and `cm context … --json` must succeed without degraded memory context. Current in-repo `src/cass` is not the same dependency. |
| `cass` | Underlying searchable coding-agent history index used by `cm` for context/history evidence. | Required external CLI for local memory search evidence. | `cass health`, `cass status --robot`, `cass capabilities --robot`, and a quoted `cass search "<query>" --robot` must succeed. A stale-index warning is reported separately when search still works. |
| `asupersync` | Region-owned workflow execution, structured cancellation, deterministic replay. | Company OS defaults to stable owned-region semantics; the upstream crate is evaluated as the concrete executor only when `asupersync-runtime` is compiled on its pinned nightly. | Stable gates: `owned_region_replay_is_deterministic`, `cancellation_refuses_new_steps_and_reports_lossless_state`, and `structured_runtime_declares_owned_region_default_and_replay_gates` must pass. Candidate gate: `node scripts/company-os-asupersync-runtime-check.mjs` must pass with asupersync 0.3.9 and `nightly-2026-07-28`; held-out comparison and independent review remain separate promotion requirements. |

## Required Evidence

Run:

```sh
node scripts/company-os-persona-sidecar-dependencies.mjs
```

The output is `company_os.persona_sidecar_dependency_status.v1`. It must be
attached to customer or TRL evidence packs as `sidecar_dependency_status.json`.
Do not claim real sidecar operation unless this file shows the relevant
dependency is installed and usable in the current workspace.

Run it with `node scripts/generate-persona-evidence-pack.mjs` (override the
output directory with `HSM_EVIDENCE_PACK_DIR`). The generator now writes:

- `task_envelope.json`
- `equivalence_report.json`
- `bead_routing_decision.json`
- `ready_work_snapshot.json` — includes live `br ready` plus `bv` robot-next,
  robot-triage, and robot-plan (`beadsViewerPlan`) execution tracks when
  available.
- `memory_promotion_evidence.json` — the proposed-rule evidence is backed by a
  `cass_memory_contract` section built from the real deterministic `cm` read
  commands (`cm context/top/stats/stale --json`), never invented rules.
- `region_run_report.json`
- `sidecar_dependency_status.json`
- `beads-viewer-exports.json` plus `beads-graph.json` and the `agent-brief/`
  bundle (`triage.json`, `insights.json`, `brief.md`, `helpers.md`) exported by
  `bv -export-graph` / `bv -agent-brief`. Missing `bv` is recorded as
  `unavailable_reason`.
- `task_ledger.jsonl` — a copy of the live `.beads/issues.jsonl` ledger.

## Implementation Order

1. Initialize `.beads` for Company OS work tracking and import existing plans as
   beads.
2. Replace local ready-work snapshots with `br ready --json` and `bv
   -robot-next -format json` when both are available.
3. Add `br sync` / audit export into AgentChat run evidence so every worker run
   can cite real bead ledger mutations.
4. Install or sidecar `cass_memory_system`; map memory promotion evidence to the
   upstream command/API instead of local placeholder objects. Done: the pack's
   `memory_promotion_evidence.cass_memory_contract` is derived from the real
   deterministic `cm` read commands (`cm context/top/stats/stale --json`) via
   `scripts/company-os-cass-memory-promotion.mjs`. LLM-dependent `cm validate`
   is intentionally excluded so evidence generation needs no provider key.
5. Verify the underlying `cass` CLI separately from `cm`. `cm` can be installed
   while `cass search` is unavailable because of index or filesystem permission
   issues; evidence packs must expose that state instead of calling memory
   ready.
6. Keep the stable Company OS owned-region runtime as the default execution
   semantics. Promote the upstream `asupersync` crate as the concrete executor
   only in the `asupersync-runtime` feature lane after nightly compile proof.

## Claim Policy

Allowed today:

- “Company OS has adapter contracts for the sidecar dependencies.”
- “`br` and `bv` can be detected and their workspace readiness can be reported.”
- “`cm` and `cass` are verified as separate memory controls: procedural-memory
  command health and underlying search/index health.”
- “Company OS uses owned-region structured execution by default, with
  cancellation and replay regressions.”
- “The upstream `asupersync` crate is promoted to the concrete default executor
  when the `asupersync-runtime` feature is compiled.”
- “Evidence packs identify missing dependency proof with explicit
  `unavailable_reason` fields.”

Blocked until dependency gates pass:

- “Company OS uses beads as its task ledger.”
- “Company OS uses beads_viewer for ready-work triage.”
- “Company OS uses external cass_memory_system memory.”
- “Stable Rust directly links upstream `asupersync` without the nightly
  `asupersync-runtime` feature.”
