---
name: company-os-closed-loops
description: >-
  Operate and improve HSM-II Company OS through closed, evidence-backed loops. Use for Company OS MCP,
  control-plane or ledger operations, task/memory/HITL/tool-catalog workflows, audits of wired versus
  complete behavior, sacred loops, eval→runtime, trace→skill, Reflex, connectors, harness smokes, and
  requests to fix Company OS behavior. Enforces identify→understand→govern→simulate→authorize→execute→verify→record.
---

# Company OS closed loops (operator playbook)

This skill encodes how **this repo's owner** drives Company OS work. Load it when the task is about **proving loops close**, not about feature lists.

## What the user is optimizing for

| Signal | Implies |
|--------|---------|
| Names a loop as `A → B → C → …` | They want **each hop implemented and tested**, not routes alone |
| "Wired but not complete" / "should not be partial" | **Reject** doc-only or API-only claims; ship behavior + evidence |
| "ok do phase 1 to 6 now" | **Execute the full plan in one session**; don't stop at architecture |
| "fix now" + bullet list | **No deferral**; those items are P0 for this turn |
| "see if it truly works" + OpenRouter | **Live smoke** with real provider, not `cargo check` alone |
| Business panel / moat question | **Honest positioning** (proto-moat vs defensible); lead with governed graph + eval→runtime |
| Reflex / RLM / diagram | **Borrow patterns**, wire into existing `trace2skill_bridge`, `rlm_repl`, `automation_tick` |
| Thermo-nuclear review attached | **Structural quality** after function works — extract modules, kill 500-line accretion |
| "what does X have that we don't" | **Gap analysis** against a reference; map to existing modules before greenfield |

**Anti-patterns they will push back on:** "delivery still partial", "coming soon", plan-only replies, claiming moat without receipts, success when bash failed, duplicate migration versions breaking console startup.

## Direct asks from the canonical session (chronology)

Use as a checklist when resuming work:

1. **Audit** five sacred loops (eval→runtime, trace→skill, memory arbitration, task→worker, DB→CXO) — what's wired vs what closes.
2. **Implement phases 1–6** — integration harness, eval→policy, trace→skill auto-propose, memory arbitrator, CXO, automation tick.
3. **Code quality** — thermo-nuclear review; decompose `http_api.rs`; route memory INSERTs through arbitrator.
4. **Compounding fixes** — memory CI ban, mesh default dispatch, dreams single path, eval `best_config` → Postgres activation, extract `http_worker.rs`.
5. **Product gaps** — runtime console panel, mesh pairing, operator dreams, sandbox doc pack, line budget.
6. **Connectors** — full trigger delivery (webhook, manual, poll); no "partial" in operator copy.
7. **Moat reality** — business panel on durable graph / closed loops / mesh / eval→runtime.
8. **Reflex loop** — failure taxonomy, `skill_snapshot_at_run`, re-run before approve, Reflex queue UI.
9. **OpenRouter smoke** — end-to-end Reflex with free model; fix telemetry if reflex queue empty.
10. **RLM skill reflection** (concept) — background RLM on trace corpora in executor sandbox (slow path above Reflex).
11. **Fil One** — when blob layer beats local JSONL (harness retention, multi-machine).

## Default workflow (every non-trivial turn)

### 0. Company OS operator contract (mandatory)

For read-only work, resolve the company identity, gather relevant company/task
context and memory, cite the evidence used, and avoid ledger writes.

For mutations, complete every phase:

1. **Identify** the canonical company, task, and run. Never guess IDs or cross workspaces.
2. **Understand** current state, durable context, and relevant task/run events.
3. **Govern** through active policy and HITL requirements before side effects.
4. **Simulate** by discovering and describing catalog tools, then dry-running first. For direct writes without dry-run support, present the bounded change and read current state.
5. **Authorize** only from explicit operator approval when policy requires it. Never manufacture confirmation.
6. **Execute** bounded, idempotent calls using the canonical ledger/catalog surface.
7. **Verify** by independently re-reading state or immutable events. Tool success alone is insufficient.
8. **Record** the outcome and verification evidence in the canonical task trail; store only approved reusable facts in durable memory.

If identity, authority, or resulting state is ambiguous, pause and report the
ambiguity instead of claiming completion.

### 1. Preflight (mandatory — do not skip)

```
Goal: [one measurable completion condition]
Risk 1: [failure] → if this happens: [response]
Risk 2: [failure] → if this happens: [response]
Risk 3: [failure] → if this happens: [response]
Abort if: [escalate condition]
```

For Company OS: note in task trail or `company_update_task` when API is up.

### 2. Ground in code, not memory

Before claiming status:

- Grep + read the hop (e.g. `trace2skill_bridge`, `runtime_policy_activation`, `memory_arbitrator`, `trigger_delivery`).
- Check **tests** and **scripts** (`company-os-sacred-loops.sh`, harness smokes).
- Distinguish **route exists** vs **loop closes** (verifier, activation, next-run retrieval).

Canonical docs:

- `docs/company-os/CANONICAL_PRODUCT_PATH.md`
- `docs/company-os/trace-to-skill-promotion-contract.md`
- `docs/EVAL_AND_META_HARNESS.md`
- `AGENTS.md` (execution discipline)

### Company OS status checks

Use product evidence, with backend and desktop reported separately:

This branch is the read-only identity exception: backend health is company-agnostic. Call
`company_os_health` before resolving a company, and do not call `company_os_list_companies` merely
to answer readiness. A company identity is required only if a later requested operation is
tenant-scoped.

1. Call the governed `company_os_health` MCP tool first for the canonical
   `/api/company/health` projection. Report its API, Postgres, provider, and worker facts exactly.
2. For the desktop channel, use the host's `engine_info` IPC result when it is available. A live
   streamed Company OS turn proves the attached UI↔engine channel only; it does not prove a named
   listener independently. If `engine_info` is unavailable, label desktop IPC **not independently
   probed** while still reporting the backend result.
3. Process enumeration (`pgrep`, `ps`, Activity Monitor helpers) is non-authoritative inside the
   governed macOS sandbox and must not be used as a Company OS readiness probe. A blocked process
   list says nothing about Company OS health.

Completion criterion: the answer cites the `company_os_health` result and either exact
`engine_info` evidence or the explicit IPC limitation; it never converts missing process-list
access into “Company OS status unknown.”

### 3. Implement the smallest hop that closes the loop

Prefer:

- One module extraction over a 200-line patch in `http_api.rs`
- `env_flags.rs` for gates
- Postgres as operational SoT; Fil One only for bulky artifacts (see below)

### 4. Verify with evidence (required before "done")

| Loop | Minimum proof |
|------|----------------|
| Sacred loops (batch) | `bash scripts/company-os-sacred-loops.sh` → 5/5 PASS |
| Eval → runtime | `company_os_promote_runtime_policy.py` + active row in `runtime_policy_versions` + worker prefix cites policy |
| Trace → skill / Reflex | Worker run → `agent_run_traces` + `trace_skill_promotions` + `GET .../reflex-queue` count ≥ 1 |
| OpenRouter live | `bash scripts/company-os-reflex-openrouter-smoke.sh` with `HSM_REFLEX_SMOKE_RESTART=0` after console up |
| Routes | `cargo test company_os_routes` (or project route test module) |
| Lib compile | `bash scripts/cargo-reliable.sh check --lib` |

**Reflex smoke gotcha:** bash may exit non-zero while run `outcome=success`. Telemetry must propagate `exit_code` (`ToolOutput::completion_telemetry`) and Reflex must propose on **tool failures inside success runs**.

**Console startup gotcha:** duplicate `migrations/*` version prefixes break sqlx; fix before blaming OpenRouter.

### 5. Report honestly

- State what ran (command + outcome).
- Never claim PR/deploy/merge without session evidence.
- For moat questions: **emerging proto-moat** until design-partner receipts; pitch **governed operational graph + eval→runtime with receipts**.

## Sacred loops (definitions the user uses)

```
eval failure → RuntimePolicyDelta → verify → approve → active version → measured next-run improvement

task trace → trace2skill proposal → verifier → skill promotion → next worker retrieves skill

memory write → arbitrator → company_memory (no raw INSERT except allowlisted paths)

task → dispatch → governed execute-worker (hsm_native_worker / rlm_repl) → trace flush

failure → Reflex proposal → re-run → approve → company_skills update
```

Fast path: **Reflex** (per-trace, heuristic taxonomy).
Slow path (target): **RLM REPL** on executor sandbox over trace batches → enriched skill patches (background tick; not a substitute for verifier on high-stakes edits).

## "Fix now" compounding template

When the user lists P0 items, treat as **one integration sprint**:

1. Memory: all `company_memory` INSERTs through `memory_arbitrator` (CI grep ban on raw INSERT).
2. Mesh: daemons are presence-only (register/heartbeat); `backend=remote_daemon` is retired and refused with `410 remote_daemon_execution_retired` — route work through the governed execute-worker or external-adapter path.
3. Dreams: episodic writes via arbitrator + optional nightly aggregate → routing weights.
4. Eval: single activation path `best_config.json` → `runtime_policy_versions` (documented button/script).
5. Extract worker routes from `http_api.rs` / `http_worker.rs` so new hops land in modules.

## Connectors and "partial"

If the user says connectors must not be partial:

- Implement **delivery** (webhook ingress, manual deliver, poll/schedule tick), not just subscription CRUD.
- Update operator docs and console copy to match behavior.

## OpenRouter / harness smoke

When validating "truly works":

```bash
source .env   # OPENROUTER_API_KEY, HSM_OPENROUTER_FREE_MODEL, HSM_COMPANY_OS_DATABASE_URL
export HSM_AGENT_CHAT_PROVIDER=openrouter HSM_LLM_PROVIDER_ORDER=openrouter HSM_TRACE2SKILL_REFLEX=1
bash scripts/cargo-reliable.sh build --bin hsm_console
# start hsm_console :3847 with OpenRouter env
bash scripts/company-os-reflex-openrouter-smoke.sh
```

Success = `reflex_proposal=YES` and non-empty `error_taxonomy.tool_failures` with `skill_snapshot_slug` set.

## Fil One — when to mention

| Use Fil One | Skip Fil One |
|-------------|--------------|
| Continual/meta-harness across machines | Local solo Reflex smoke |
| Durable turn artifacts (`HSM_OBJECT_STORE=s3`) | Postgres-only dev |
| Future large trace bundles for RLM reflection | Hot ledger rows |

Postgres remains SoT; Fil One is cold blob evidence (`POST /api/company/blob-store`).

## Competitive / architecture questions

For "what does X have that we don't" (e.g. Aithy):

- Table: **they have / we have / gap / fix now vs later**
- Prefer wiring existing subsystems over new control planes
- Line-budget pressure on `http_api.rs` is explicit user value — extract route groups first (~40% tasks/goals/governance)

## Thermo-nuclear review

When attached: run after behavior works. Push **module extraction** and **code judo**; don't only nitpick style. Pair with sacred-loops smoke so refactors don't break closure.

## User-facing summary template

When asked "what do we have now / purpose / advantage":

1. **Purpose** — governed company graph (tasks, goals, memory, policy, traces), not chat logs.
2. **Capability** — agent-chat + execute-worker + eval harness + promotion lanes.
3. **Advantage (honest)** — closed loops with receipts; multi-machine mesh; single active policy; Reflex for failure→skill; still hardening RLM batch reflection and design-partner moat proof.

## Invocation

- User: `/skill company-os-closed-loops` or attach this skill for Company OS audit/implementation sessions.
- Agent: load at start of any turn matching the description triggers; follow workflow without re-asking for preflight/smoke unless blocked.
