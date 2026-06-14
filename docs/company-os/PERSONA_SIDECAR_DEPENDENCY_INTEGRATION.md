# Persona Sidecar Dependency Integration

Company OS should not permanently reimplement the external sidecars. The local
adaptation helpers are only the contract layer: they normalize inputs, preserve
safe failure semantics, and keep evidence packs honest while the real
dependencies are introduced.

## Dependency Strategy

| System | Production role | Integration mode | Current gate |
| --- | --- | --- | --- |
| `beads_rust` / `br` | Local-first task ledger, dependency commands, JSONL sync, schemas, audit, ready/blocked work. | Required external CLI first; future direct Rust library only if upstream exposes stable library APIs. | `br` must be installed and the repo must be initialized with `.beads`. |
| `beads_viewer` / `bv` | Graph triage, priority, dependency plans, robot-mode recommendations, agent briefs. | Required external CLI consuming the same `.beads` workspace. | `bv -robot-next -format json` must succeed in the target repo. |
| `cass_memory_system` / `cm` | Durable episodic/procedural memory, confidence, anti-pattern learning. | Required external CLI or sidecar service after command/API contract is pinned. | `cm doctor --json`, `cm quickstart --json`, and `cm context … --json` must succeed without degraded memory context. Current in-repo `src/cass` is not the same dependency. |
| `cass` | Underlying searchable coding-agent history index used by `cm` for context/history evidence. | Required external CLI for local memory search evidence. | `cass health`, `cass status --robot`, `cass capabilities --robot`, and a quoted `cass search "<query>" --robot` must succeed. A stale-index warning is reported separately when search still works. |
| `asupersync` | Region-owned workflow execution, structured cancellation, deterministic replay. | Optional Cargo dependency behind `asupersync-runtime`; default Company OS runtime remains Tokio. | `cargo check --features asupersync-runtime` must pass, then cancellation/replay tests must pass, before making it the default runtime. As of `asupersync 0.3.4`, stable Rust is blocked by upstream `try_trait_v2` feature gates. |

## Required Evidence

Run:

```sh
node scripts/company-os-persona-sidecar-dependencies.mjs
```

The output is `company_os.persona_sidecar_dependency_status.v1`. It must be
attached to customer or TRL evidence packs as `sidecar_dependency_status.json`.
Do not claim real sidecar operation unless this file shows the relevant
dependency is installed and usable in the current workspace.

The persona evidence pack generator now writes:

- `task_envelope.json`
- `equivalence_report.json`
- `bead_routing_decision.json`
- `ready_work_snapshot.json`
- `memory_promotion_evidence.json`
- `region_run_report.json`
- `sidecar_dependency_status.json`

## Implementation Order

1. Initialize `.beads` for Company OS work tracking and import existing plans as
   beads.
2. Replace local ready-work snapshots with `br ready --json` and `bv
   -robot-next -format json` when both are available.
3. Add `br sync` / audit export into AgentChat run evidence so every worker run
   can cite real bead ledger mutations.
4. Install or sidecar `cass_memory_system`; map memory promotion evidence to the
   upstream command/API instead of local placeholder objects.
5. Verify the underlying `cass` CLI separately from `cm`. `cm` can be installed
   while `cass search` is unavailable because of index or filesystem permission
   issues; evidence packs must expose that state instead of calling memory
   ready.
6. Keep `asupersync` behind `asupersync-runtime`, then replace the current
   Tokio-default region adapter only after the feature compiles on the selected
   toolchain and cancellation/replay tests pass.

## Claim Policy

Allowed today:

- “Company OS has adapter contracts for the sidecar dependencies.”
- “`br` and `bv` can be detected and their workspace readiness can be reported.”
- “`cm` and `cass` are verified as separate memory controls: procedural-memory
  command health and underlying search/index health.”
- “Evidence packs identify missing dependency proof with explicit
  `unavailable_reason` fields.”

Blocked until dependency gates pass:

- “Company OS uses beads as its task ledger.”
- “Company OS uses beads_viewer for ready-work triage.”
- “Company OS uses external cass_memory_system memory.”
- “Company OS runs on asupersync-owned regions by default.”
