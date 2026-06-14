# Plan 003: Turn Persona-Assistant Sidecar Claims Into Executable Evidence

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report; do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat 8051d41..HEAD -- docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md docs/pitch/TRL_EVIDENCE_PACK.md web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx web/company-console/scripts/product-surface-contract.test.mjs src/company_os/production_readiness.rs`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/002-agentchat-completion-contract.md
- **Category**: direction
- **Planned at**: commit `8051d41`, 2026-06-13
- **Completed**: 2026-06-13

## Why this matters

The repo now states the right operating model: beads stay flat, intake normalizes into one task envelope, memory is scoped, and runs need owned-region/cancellation evidence. But the product surface still mostly shows these as labels and static contract copy. For TRL/customer evidence, the user needs a generated artifact bundle from real AgentChat runs.

## Current state

- `docs/company-os/AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md` states the sidecar adaptations at lines 3-13 and the flat task envelope at lines 45-84.
- The same doc defines required L1/L2/L3 evidence artifacts at lines 95-107 and maps upstream patterns to required evidence at lines 119-124.
- `web/company-console/app/components/workspace/WorkspaceFilesPanel.tsx` displays the sidecar adaptations in the Assistant tab: `beads_rust`, `beads_viewer`, `cass_memory_system`, and `asupersync` at lines 119-139 and renders the flat task envelope and evidence copy at lines 840-930.
- `web/company-console/scripts/product-surface-contract.test.mjs` asserts that the docs, readiness contract, onboarding, and files panel mention these concepts at lines 251-360.
- `docs/pitch/TRL_EVIDENCE_PACK.md` correctly says the project is TRL 6 and should not claim TRL 8-9 without named pilots at lines 5-12. It lists minimum demo evidence files at lines 61-73.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0, no TypeScript errors |
| Product surface contracts | `node --experimental-strip-types --test web/company-console/scripts/product-surface-contract.test.mjs web/company-console/scripts/verified-task-run-contract.test.mjs` | all tests pass |
| Live endpoint gate | `HSM_E2E_STREAM_TIMEOUT_SECS=300 HSM_E2E_REPLY_TIMEOUT_SECS=240 HSM_E2E_REPLY_RETRIES=1 HSM_E2E_REPORT_PATH=runs/agentchat-ux-audit/agent-chat-endpoint-check.json bash scripts/agent-chat-endpoint-check.sh` | reports `ok: true` |

## Scope

**In scope**:
- A small evidence-exporter script or API route that creates a dated evidence folder from an AgentChat run.
- UI affordance in `/workspace/files` or verified runs to surface/download the evidence pack.
- Tests/contracts proving the pack contains required artifact names.
- Docs updates to point at the runnable command.

**Out of scope**:
- Claiming production TRL 8-9.
- Adding real upstream `beads_rust`, `beads_viewer`, `cass_memory_system`, or `asupersync` dependencies.
- Automating customer writes without approval.

## Steps

### Step 1: Define one evidence-pack JSON schema

Create a schema or typed builder for a Company OS persona evidence pack. It should include these stable sections:

- `task_envelope`: source, sourceRef, intent, priority, projectHint/customerHint, evidenceRefs, dedupeKeys, tags.
- `equivalence_report`: equivalent/related candidates, confidence, human override state.
- `bead_routing_decision`: selected task/bead, tags, typed edges, route reason.
- `context_cache_snapshot`: L1/L2/L3 sections used or intentionally skipped.
- `run_evidence`: run id, execution outcome from Plan 002, tool events summary, files touched, citations, verifier verdict.
- `memory_promotion_evidence`: promoted memory/rule candidates with confidence and anti-pattern warning fields.
- `region_run_report`: parent run, child work, cancellation/cleanup/rollback fields where available.

Use placeholder `null` or `unavailable_reason` fields for capabilities not yet implemented; do not fake evidence.

**Verify**: product surface contracts pass.

### Step 2: Generate a dated local evidence folder

Implement a command or API path that writes a folder matching `docs/pitch/TRL_EVIDENCE_PACK.md` lines 61-73, preferably under `runs/evidence-packs/<timestamp>/` or a similar ignored runtime directory. Include `health.json`, `runtime.json`, `demo-task.ndjson`, `trace.jsonl` when available, and the new persona evidence JSON.

**Verify**: run the command locally and confirm the folder contains the expected files.

### Step 3: Surface evidence readiness in the UI

In `/workspace/files` or `/workspace/runs`, show whether the selected run has the required evidence pack sections. Do not use a marketing badge alone; show missing sections as "not captured" or "requires pilot evidence."

**Verify**: typecheck and product surface contracts pass.

## Test plan

- Add a contract test that reads the evidence pack builder/schema and asserts all required artifact keys from `AI_PERSONA_ASSISTANT_OPERATING_CONTRACT.md` are present.
- Add a script smoke test that generates a sample pack from fixture/minimal inputs without contacting external services.
- If live stack is available, run the endpoint gate and attach its output into a generated evidence pack.

## Done criteria

- [ ] A real command or route generates a persona-assistant evidence pack.
- [ ] Missing capabilities are represented as missing/unavailable, not invented.
- [ ] The UI can show which evidence sections exist for a run.
- [ ] TRL docs point to the generated artifact path/command.
- [ ] Typecheck and product-surface contracts pass.
- [ ] `plans/README.md` status row updated.

## STOP conditions

Stop and report back if:

- The executor cannot find a reliable run id or task id source for evidence generation.
- Implementing the pack would require exposing secret values.
- A stakeholder asks to upgrade the TRL claim beyond what the evidence supports.

## Maintenance notes

This plan is deliberately about proof, not more prose. The reviewer should reject any implementation that only adds labels without a generated artifact from live or fixture-backed runtime data.
