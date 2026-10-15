# Self-Operating Software Loop (Detect -> Diagnose -> Fix -> Verify -> Learn)

This document turns the principle into an implementation contract for HSM-II Company OS.

> **Scope note (2026-10-08).** This is the operational repair loop for
> production incidents. It is not Company OS's definition of a software
> factory. A software factory here means the company develops the product
> while it runs, inside the product, without an external vendor tool: see
> [LIVING_WORLD.md](LIVING_WORLD.md). The incident chain below is one thing a
> company can run on that substrate.

It is intentionally concrete: data model, agent roles, API flow, task transitions, and acceptance gates.

## Contents

- [1) Control-plane contract](#1-control-plane-contract)
- [2) Current primitives to reuse](#2-current-primitives-to-reuse)
- [3) Task model wiring](#3-task-model-wiring)
- [4) Agent role contract](#4-agent-role-contract)
- [5) Observability to detection mapping](#5-observability-to-detection-mapping)
- [6) State machine gates](#6-state-machine-gates)
- [7) Data model extension (small, explicit)](#7-data-model-extension-small-explicit)
- [8) Rollout milestones](#8-rollout-milestones)
- [9) Acceptance tests (self-operating loop readiness)](#9-acceptance-tests-self-operating-loop-readiness)
- [10) Immediate implementation checklist](#10-immediate-implementation-checklist)

---

## 1) Control-plane contract

For each production issue, Company OS must maintain one canonical chain:

1. `incident` is detected from observability signals.
2. `diagnosis` task produces root cause + confidence.
3. `fix` task produces a patch and rollback notes.
4. `verification` task runs independent checks and decides pass/fail.
5. `learning` task writes durable memory/playbook automation.

All chain artifacts are scoped to one `company_id` and linked through task metadata.

---

## 2) Current primitives to reuse

Use existing Company OS substrate before adding net-new systems:

- Task graph and state machine:
  - `POST /api/company/companies/{company_id}/tasks`
  - `PATCH /api/company/tasks/{task_id}/state`
  - `POST /api/company/tasks/{task_id}/checkout`
  - `POST /api/company/tasks/{task_id}/release`
- Task context and notes:
  - `PATCH /api/company/tasks/{task_id}/context` (`capability_refs`, attachments, specification)
  - `GET /api/company/tasks/{task_id}/llm-context`
  - `POST /api/company/tasks/{task_id}/stigmergic-note`
- Runtime execution and telemetry:
  - `POST /api/company/tasks/{task_id}/execute-worker`
  - `POST /api/company/tasks/{task_id}/run-telemetry`
  - `GET /api/company/tasks/{task_id}/events`
- Durable memory and feedback:
  - `company_memory_entries`
  - `company_memory_append` / `company_memory_search`
  - `agent_runs` and feedback promotion flow (`company_run_feedback_append`, `company_promote_feedback_to_task`)

---

## 3) Task model wiring

Represent each issue as an incident chain rooted in one parent task.

## 3.1 Parent incident task

Create parent task:

- `title`: `INC-{short_id}: <symptom>`
- `state`: `open`
- `owner_persona`: `incident-commander` (or company default ops lead)
- `capability_refs`:
  - `{ "kind": "mode", "ref": "incident" }`
  - `{ "kind": "skill", "ref": "incident-triage" }`
  - `{ "kind": "tool", "ref": "company_run_feedback_append" }`

Add `context_notes` block with:

- `incident_id`
- `detected_at`
- `severity`
- `detectors[]` (alert IDs, metric checks, traces)
- `service_scope[]`
- `hypothesis_count`

## 3.2 Required child tasks

Spawn or create these children, linked to parent by `parent_task_id`:

1. `diagnose`
- `owner_persona`: `diagnosis-agent`
- required capability refs:
  - `skill:repo-intel`
  - `tool:company_memory_search`
  - `tool:company_run_feedback_append`

2. `fix`
- `owner_persona`: `coding-agent`
- required capability refs:
  - `skill:validate-delivery`
  - `tool:file_edit`
  - `tool:shell`

3. `verify`
- `owner_persona`: `qa-release-lead` (or independent verifier)
- required capability refs:
  - `skill:validate-delivery`
  - `tool:shell`
  - `tool:company_run_feedback_append`

4. `learn`
- `owner_persona`: `learning-agent` (or `ceo` for now)
- required capability refs:
  - `tool:company_memory_append`
  - `tool:company_promote_feedback_to_task`
  - `skill:weekly-review` (or equivalent distillation skill)

---

## 4) Agent role contract

## 4.1 Diagnosis agent

Input:
- incident context, logs/traces/telemetry pointers.

Output (mandatory):
- top root cause hypothesis list (`>= 2` when ambiguous)
- confidence per hypothesis (0-1)
- blast radius and affected components
- deterministic reproduction steps
- handoff notes to fix task

Fail condition:
- no reproducible hypothesis -> task must set `state=blocked` with explicit data gap.

## 4.2 Coding agent

Input:
- diagnosis task output.

Output (mandatory):
- patch summary (files changed)
- rollback plan
- risk notes
- link to verification commands

Fail condition:
- patch without rollback notes or verification command set.

## 4.3 Verification agent

Input:
- fix task artifacts.

Output (mandatory):
- pass/fail decision with evidence
- test matrix run list
- regression check result
- if fail: precise rejection reason and reopen path

Governance rule:
- verifier cannot be same persona as fixer for severity `high` and `critical`.
- **Enforced in code** (`company_os/separate_verifier.rs`): handoff review, improvement-run promotion, email operator approve, eval-pack human review, and self-improvement apply reject when verifier == subject (platform operators exempt).

## 4.4 Learning agent

Input:
- final diagnosis + fix + verification outputs.

Output (mandatory):
- memory entries (shared + scoped)
- playbook delta proposal
- detector tuning recommendation (false-positive and false-negative notes)

---

## 5) Observability to detection mapping

Use a detector registry that writes incidents into Company OS tasks.

Minimum detector classes:

1. Availability:
- health endpoint failures, high error rate, timeout spikes.

2. Quality:
- verification regression, repeated task failures, reopen loops.

3. Cost/perf:
- budget overruns, abnormal latency, tool-call explosions.

Detection output must include:

- `detector_name`
- `signal_payload`
- `threshold`
- `window`
- `confidence`

Store these in parent incident `context_notes` and append run feedback event.

---

## 6) State machine gates

Add hard gates across child tasks:

1. `diagnose -> fix` gate:
- diagnosis includes reproducible steps and confidence.

2. `fix -> verify` gate:
- fix includes patch summary + rollback + command list.

3. `verify -> learn` gate:
- independent verification decision recorded (`pass` or `fail`).

4. parent incident `done` gate:
- learn task completed and memory entries written.

If any gate fails:
- set blocked task `state=blocked`
- append `run-telemetry` with structured reason
- emit governance event (existing governance feed path).

---

## 7) Data model extension (small, explicit)

Current APIs can work now, but production-grade loop should add a first-class incident table.

Proposed table: `incidents`

Fields:
- `id uuid pk`
- `company_id uuid not null`
- `root_task_id uuid not null`
- `severity text not null`
- `status text not null` (`open`, `mitigated`, `resolved`, `postmortem_pending`, `closed`)
- `detected_at timestamptz not null`
- `resolved_at timestamptz null`
- `detector jsonb not null`
- `service_scope jsonb not null`
- `mttr_seconds int null`
- `metadata jsonb not null default '{}'::jsonb`

Then add:
- `GET /api/company/companies/{company_id}/incidents`
- `POST /api/company/companies/{company_id}/incidents`
- `PATCH /api/company/incidents/{incident_id}`

Until then, use parent incident task as canonical surrogate.

---

## 8) Rollout milestones

## M0 (now, no migration)

- Standardize incident chain using tasks + capability refs + context notes.
- Enforce gate checklist in verifier prompt.
- Persist learning into `company_memory_entries`.

Exit criteria:
- at least 3 incidents executed through full 5-step chain.

## M1 (2-3 days)

- Add detector-to-task automation worker:
  - ingest alert event
  - create parent incident task
  - spawn diagnose/fix/verify/learn tasks

Exit criteria:
- detector event auto-opens incident chain with no manual task creation.

## M2 (1 week)

- Add `incidents` table + endpoints.
- Add MTTR and reopen metrics in `ops/overview`.

Exit criteria:
- incident dashboard reflects live chain status and MTTR.

## M3 (2 weeks)

- Close loop auto-tuning:
  - detector thresholds updated from verification outcomes
  - playbook updates proposed automatically
  - repeated root causes trigger prevention tasks

Exit criteria:
- measurable drop in repeat incidents and time-to-diagnosis.

---

## 9) Acceptance tests (self-operating loop readiness)

A company has "self-operating software" only when these pass:

1. Detection:
- synthetic fault triggers incident creation within SLA.

2. Diagnosis:
- diagnosis task produces reproducible steps and confidence in one cycle.

3. Fix:
- fix task includes patch + rollback and moves to verify without manual rewrite.

4. Verify:
- independent verifier can reject bad patch and force reopen.

5. Learn:
- resolved incident writes shared memory and proposes at least one prevention action.

6. Recurrence handling:
- repeated signature automatically links to prior learning artifact.

---

## 10) Immediate implementation checklist

1. Create incident task template in Company OS UI/API client code (title/spec/capability refs).
2. Add `diagnosis-agent`, `coding-agent`, `learning-agent` persona profiles in company roster seed.
3. Add verifier gate checklist to worker prompt for `qa-release-lead`.
4. Add automation hook: alert event -> parent incident task + 4 child tasks.
5. Add `ops/overview` section:
   - open incidents
   - mttr (task-derived until incident table lands)
   - reopen rate
6. Add weekly distillation job:
   - unresolved incidents > SLA
   - repeated root causes
   - detector precision drift.

This is the minimum viable closed loop.
