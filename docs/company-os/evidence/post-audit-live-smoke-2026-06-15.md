# Company OS Post-Audit Evidence Pack — 2026-06-15

## Audit Ledger

- Ledger: `docs/bugs/audit.md`
- Inventory files: 1,944
- Status: 0 pending / 1,944 done
- Fixed findings: AUD-001 through AUD-121

## Live Smoke

- Command: `bash scripts/company-os-harness.sh smoke`
- First attempt: blocked by sandboxed Docker/Colima socket access while starting Postgres.
- Verified attempt: passed with elevated local permissions.
- Report: `/tmp/hsm-company-os-new-operator-smoke.json`
- Company: `2d7afb33-a940-4cc4-a4f7-7db8e64efaab`
- Task: `900f589b-3a13-4a17-9f8c-c1eef9ac0c41`
- Run: `5a9c64c8-f176-4e34-a863-adad06395685`
- Outcome: `verified_worker_completion`
- Worker evidence: true
- Finalized: true
- Execution verified: true
- Artifact grade: passed, score 1.0, 59 evidence items

The run used max-turn recovery to synthesize the final typed artifact from completed tool evidence. That is acceptable for the verified-completion gate, but repeated model-authored finalization should remain a reliability improvement target.

## Sidecar Dependency Status

Command: `node scripts/company-os-persona-sidecar-dependencies.mjs`

| Dependency | Runtime gate | Status |
| --- | --- | --- |
| `br` / `beads_rust` | external CLI + `.beads` workspace + `br ready --json` | ready |
| `bd` alias | legacy compatibility for viewer commands | ready |
| `bv` / `beads_viewer` | `bv -robot-next -format json` and triage JSON | ready |
| `cm` / `cass_memory_system` | `cm doctor`, `cm quickstart`, `cm context` JSON | ready |
| `cass` | `cass health`, `cass status --robot`, `cass capabilities --robot`, `cass search --robot` | ready |
| `asupersync` | optional upstream crate plus stable owned-region default | linked |

`asupersync` is linked and has prior `cargo +nightly check -q --lib --features asupersync-runtime` compile proof, but the current stable process keeps `company_os_owned_regions` as the default executor because upstream `asupersync 0.3.x` still requires nightly `try_trait_v2`.

## Runtime Integration Evidence

- AgentChat runtime reports sidecar summaries through `/api/agent-chat-runtime`.
- AgentChat run creation calls `collectPersonaSidecarRunEvidence()` and patches `persona_sidecar_dependency_status` into agent-run metadata when available.
- Rust worker prompt exposes `company_persona_sidecar_status` and tells the model to call it before claiming br/bd/bv/cm/cass/asupersync readiness.
- Tool registry includes `finalize_response`, `company_persona_sidecar_status`, `lsp_bridge_request`, and `dap_bridge_request`.

## Verification Commands

- `bash scripts/company-os-harness.sh smoke`
- `node scripts/company-os-persona-sidecar-dependencies.mjs`
- `node --test web/company-console/scripts/product-surface-contract.test.mjs`
- `bash scripts/cargo-reliable.sh test --lib coding_primitives`
- `bash scripts/cargo-reliable.sh test --lib lsp_override_process_can_start_report_status_and_stop`
- `bash scripts/cargo-reliable.sh test --lib dap_override_process_can_start_report_status_and_stop`

## Remaining Promotion Gates

- Worktree swarms still need execution binding: `git worktree add`, worker launch, artifact collection, and merge-review UI.
- God-file decomposition should proceed only behind characterization tests for `agent-chat-server.ts`, `agent-chat-stream-server.ts`, and `WorkspaceRightRail.tsx`.
- Release readiness should require another fresh smoke after the dirty worktree is committed and rebased.
