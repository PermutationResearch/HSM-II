# The HSM-II Operating Loop

```text
Signal → Frame → Execute → Gate → Compound
                                      ↑
                          Repair ─────┘  (activates on failure at any phase)
```

Every unit of work — a task, a goal, an incoming message, a heartbeat trigger — travels
this path. The loop is not aspirational. Each phase has a hard entry condition and a
hard exit artifact.

---

## Signal

Work enters the system from any surface:

- Telegram message routed to `personal_agent`
- API task creation (`POST /api/company/companies/{id}/tasks`)
- Goal propagation from the Paperclip IntelligenceLayer
- Heartbeat trigger from `operations.yaml`
- External benchmark or harness event

**Entry condition:** any inbound signal  
**Exit artifact:** task record with `project_id`, `dri_agent_ref`, and `capability_refs` set  
**Blocks on:** missing DRI assignment — a task without an owner cannot enter Frame  
**Blocks on:** a customer with any failed task. Admission refuses to start a new task for that customer (`counterparty_failure_history`) until an operator releases it (operating rule "adversarial-client spiral", `OPERATING_RULES.md`)

---

## Frame

Before any implementation, the problem is challenged. Frame is not planning — it is
reframing. The Council asks: Is this the right problem? Are the constraints accurate?
Is there a simpler version? Could this be skipped entirely?

Council mode is selected by task complexity:

| Complexity signal | Council mode |
|---|---|
| Routine, well-scoped | `Simple` — single deliberation pass |
| Competing interpretations | `Debate` — two-perspective challenge |
| Ambiguous or high-stakes | `Ralph` — recursive reframing until stable |
| Cross-agent coordination | `Orchestrate` — routed to sub-agents |

**Entry condition:** task has DRI, project context loaded into `task_llm_context`  
**Exit artifact:** framing note committed to `company_memory_entries` (`scope: local`, `kind: framing`)  
**Blocks on:** tasks with `complexity: high` and no framing artifact cannot advance to Execute

This is the pre-code challenge gate. Nothing ships from Frame until the *what and why*
are stable.

---

## Execute

The RLM, tools (62+), and skills handle implementation. Spend is tracked per agent
per task via `spend_events`.

Workers do not get their own git worktree or branch. Where the VCS broker is
installed (`vcs-broker` feature, [VCS_BROKER_MACOS.md](VCS_BROKER_MACOS.md)), a
worker receives a copy-on-write content clone with no `.git` or `.jj` metadata
([WORKSPACE_CLONE_POLICY.md](WORKSPACE_CLONE_POLICY.md)). The broker keeps the
repository and its linked worktrees private. The `worktree_swarm_plan` tool only
returns a per-worker worktree and branch plan; it creates nothing, and
`repository-worktrees` is a preview capability in
[supported-capabilities.json](supported-capabilities.json). Separately, the
`services/companyos-durable` runtime gives a subagent its own git worktree when
asked (`isolation: "worktree"`), and leaves merging and removal to a person.

Context is managed through `GET /api/company/companies/{id}/tasks/{task_id}/llm-context`
so every worker starts with the right window — framing artifact, project playbook,
relevant shared memory — rather than a blank slate. Context is **not** assumed to
persist across worker invocations; it is rebuilt deterministically from durable storage
on every entry.

Two operating rules (`OPERATING_RULES.md`) gate Execute:

- **Split staffing.** An agent works one task at a time. A fresh checkout is refused
  (`agent_at_task_limit`) while the agent holds `max_active_tasks_per_agent` live
  leases (default 1).
- **Memory loss.** After a compaction, resume, or clear, the agent reads the task's
  current state back (`agent-hooks/state-readback`) before any governed tool call.
  Until it does, admission refuses with `state_readback_required`.

### Engineering review loop

Review-loop execution is a bounded model-engineering cycle:

```text
act → independently verify the resulting state → persist specific feedback → revise → verify again
```

The reviewer checks durable Company OS state rather than accepting the worker's
prose. Each `REVISE` verdict is appended to task context and becomes input to the
next attempt. Every successful review-loop attempt, including the final permitted
one, must receive an independent `SHIP` verdict. A final `REVISE` records a failed
verification because no attempt remains to incorporate it; an unavailable reviewer
also blocks success. This preserves a clear distinction between a model claim, an
observed judgment test, and a verified delivery.

**Entry condition:** framing artifact present; worktree clean  
**Exit artifact:** implementation artifacts + `agent_run` record with `outcome` and `spend_usd`  
**Blocks on:** budget ceiling (hard-stop enforced at task checkout via `spend_events`)

---

## Gate

No task moves to Compound while the Gate is open. Gate checks, in order:

1. **Governance events logged** — at least one `governance_events` entry for this task
2. **Approvals resolved** — `approvals_pending = 0` (enforced by task state machine)
3. **Verification artifact present** — test run, review note, or explicit sign-off in task `notes`
4. **Budget not exceeded** — spend against configured role budget within threshold

Gate is not advisory. `task.status` cannot advance to `completed` with open flags.

The Gate is sovereign. It is not owned by the same agent that executed the work.
Verification must come from a separate agent or a human approval event.

**Entry condition:** `agent_run.outcome` set; implementation artifacts present  
**Exit artifact:** `governance_events` record with `event_type: task_verified`; `task.status = completed`  
**Blocks on:** any open approval, missing verification, exceeded budget

---

## Compound

Completed work is distilled into durable knowledge. The colony gets smarter with
every task that reaches Compound.

Promotion paths:

| Source | Destination | API |
|---|---|---|
| Successful execution trace | RooDB skill experiment | automatic on `agent_run.outcome = success` |
| RooDB skill experiment | Postgres `company_memory_entries` | `POST .../promote/roodb-skills` |
| Ladybug local beliefs | Postgres | `POST .../promote/ladybug-bundle` |
| Patterns worth broadcasting | Shared memory | `scope: shared`, `kind: broadcast` |

`trace2skill` distills execution trajectories into versioned skills, locked in
`skills-lock.json` with content hashes. Skills promoted this way are available to all
agents in the next Signal phase.

**Entry condition:** Gate passed; `task.status = completed`  
**Exit artifact:** memory entries and/or skill promotion record in `store_promotions`

---

## Repair

Repair activates when any phase fails. It is not a fallback — it is a first-class
path with its own artifacts.

**Trigger conditions:**

| Phase | Trigger |
|---|---|
| Signal | DRI assignment fails; project context missing |
| Frame | Council cannot reach stable reframing after N rounds |
| Execute | `agent_run.outcome = failure`; budget exceeded mid-task |
| Gate | Governance flag raised; approval rejected |
| Compound | Promotion fails; skill hash conflict |

**Repair path:**

1. Failure logged as a stigmergic signal to the hypergraph (`event_type: phase_failure`)
2. Task re-enters with `repair: true` flag; context re-hydrated from durable memory
3. `self_improvement.rs` captures the failure pattern for future prevention
4. If repair fails twice, a typed `hsm.company_os.escalation.v1` envelope is
   persisted for human review

Repair events appear in `/ops/overview` under `audit.failures` and
`governance_recent`. They are not suppressed.

---

## Reading the loop in the console

`GET /api/company/companies/{id}/ops/overview` returns the current loop state:

- `overview.tasks` — tasks by phase (signal/frame/execute/gate/compound)
- `governance_recent` — recent Gate events and open flags
- `audit.failures` — Repair activations
- `spend` — Execute-phase budget consumption
- `integration_status` — which loop phases are fully wired

See [`ops-overview-api.md`](./ops-overview-api.md) for the full response contract.

---

## Loop phases vs. stored artifacts

| Phase | Postgres table | Key field |
|---|---|---|
| Signal | `tasks` | `status = open`, `dri_agent_ref` |
| Frame | `company_memory_entries` | `kind = framing` |
| Execute | `agent_runs`, `spend_events` | `outcome`, `spend_usd` |
| Gate | `governance_events`, `approvals` | `event_type = task_verified` |
| Compound | `store_promotions`, `company_memory_entries` | `source`, `promoted_at` |
| Repair | `governance_events` | `event_type = phase_failure` |
