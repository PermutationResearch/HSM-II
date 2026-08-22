# HSM-II / Company OS — engineering handover brief

**Prepared 2026-08-06.** Every number below was measured from the repo and the beads ledger
on that date, not taken from bead prose. Where the ledger and the code disagree, the code wins
and the gap is called out.

---

## 1. What the system is

A Rust **multi-agent operating system** where AI agents run a company under a governed control
loop. Not an agent framework and not a chatbot wrapper — a Postgres-backed operational graph
(companies, tasks, agents, memory, governance, evals, connectors, workflows) with a five-phase
loop:

```
Signal → Frame → Execute → Gate → Compound
```

Every unit of work goes through it. The load-bearing rules are:

- **Gate is adversarial.** A *different* agent verifies. Nothing ships with open approvals.
- **Spend is tracked per agent** with hard-stop budgets.
- **Compound is the product thesis.** Successful traces are promoted into versioned skills, so
  the next task is cheaper. Work compounds instead of resetting.
- **Failure re-enters the loop** as Repair, rehydrating context from Postgres. Two consecutive
  failures auto-escalate to governance.

### The engineering bet worth understanding on day one

**Authority is enforced in Postgres, not in application code.** Append-only triggers, separated
roles, `SECURITY DEFINER` routines, signed event chains, revoked runtime grants. That is why the
repo is 220 migrations deep and why most recent work is at the database layer rather than in
handlers. If you come from an app-layer-auth background, this will feel inverted at first — it is
deliberate. A guard that only holds when callers behave detects nothing, because the attacker it
guards against can write the table.

---

## 2. Where it stands — measured

| Dimension | Value |
|---|---|
| Rust | 559,128 LOC across 930 files, 16 crates |
| Migrations | 220 |
| Console UI | 427 `.ts` / `.tsx` files (`web/company-console/`) |
| Beads ledger | 225 issues — 179 closed, 27 in progress, 15 blocked, 17 open, 6 ready |
| Velocity | 88 beads closed in 7d · 179 in 30d · avg lead time 2.4 days |
| Commits | 189 in 7d · 366 in 30d · **one human author**, all agent-driven |
| Dependency graph | 226 nodes / 131 edges, **no cycles** |

Throughput is genuinely high. The problems below are not velocity problems — they are
*consolidation* problems created by that velocity.

---

## 3. The three things he must know before touching anything

### 3.1 — 332 commits have never reached `main`, and the branches do not merge

Every feature branch sits 290–332 commits ahead of `main`; `main` is 5 commits ahead of all of
them (the Attune sidecar work landed there separately). The two most important lineages,
`feat/pilot-metrics-collector` and `feat/airflow-primitives-nwy`, have diverged **36 / 14**.

A merge that `git merge-tree` reported **clean** produced **12 syntax errors**. Both lineages
actively rewrite `src/company_os/http_worker.rs` and `src/company_os/self_improvement.rs` in
adjacent regions; git combined them without a textual conflict into invalid Rust.

> Zero conflict markers means git found no *overlapping* edit. It does not mean the merge result
> is valid. Compile the merge before keeping it.

Recorded on `hsm-q9sc`. The broken merge was reset; `feat/airflow-primitives-nwy` is back at
`a7eed26`, verified compiling.

### 3.2 — No single branch produces a runnable console

- `feat/pilot-metrics-collector` carries `migrations/20260805130000__company_signing_keys.sql`,
  which the **live database has already applied** — but lacks the
  `tool_catalog::require_governed_principal_read_only_tx` callee.
- `feat/airflow-primitives-nwy` has the callee — but lacks that migration, so startup fails with
  *"migration 20260805130000 was previously applied but is missing in the resolved migrations."*

Startup currently needs `HSM_COMPANY_OS_AUTO_MIGRATE=0`. The console that has been running was a
**working-tree artifact nobody could reconstruct** — which is exactly what caused the outage this
work is responding to.

The role-validator half of this *is* fixed and committed (`11f4705`): `database.rs` now expects
`hsm_company_migration_owner->hsm_review_ledger_owner`, which the database holds. Verified clean
in the working tree. Only the migration-lineage half remains.

### 3.3 — The working tree is shared, and 145 files are uncommitted

141 of them are source. 13 are **untracked** — including whole programs that no branch contains:

```
src/company_os/quality_ratchet.rs
src/harness/runtime_candidate.rs
src/bin/runtime_promotion_compare.rs
migrations/20260806150000__company_quality_ratchet.sql
services/vendor-cli-shim/
services/company-os-mcp-server/src/operating-contract.ts
```

Multiple agent lanes edit one checkout concurrently. Before believing any deliverable is done,
check `git ls-files` for it — beads have closed citing files that were never tracked.

### 3.4 — And CI is red

CI *does* now gate feature branches (`push: [main, feat/**, fix/**, chore/**]`), which is recent
and correct. What it reports right now:

| Branch | Failing | Passing |
|---|---|---|
| `main` | CI Cognitive Infrastructure, Meta-Harness | — |
| `feat/airflow-primitives-nwy` | CI Cognitive Infrastructure, Company OS, Meta-Harness, Scheduled health | Company OS SDK, Security Review, docs-site |

---

## 4. What is genuinely solid

This matters as much as section 3 — presented alone, the above reads as a disaster, and it is not.
The governance substrate is real and **independently verified against the live database**, not
merely asserted by the code that wrote it:

- **Append-only ledgers** (`hsm-hhpx`) — 7 event tables hardened, runtime rewrite grants revoked,
  12 tests green, applied and verified on the live DB. The finding corrected itself four times
  during implementation: there were seven tables, not six; a trigger *count* of 1 had read as
  "protected" when it was a sequence-sync trigger, not a guard.
- **Per-actor signatures** (`eoqe.1`) — Ed25519 key registry, run-scoped signing broker, signed
  checkpoints over the dialogue hash chain. 4 migrations applied and verified. Monotonicity and
  the predecessor link are enforced by a **DB trigger, not the recording function**.
- **Mutation-auth inventory gate** (`tbh.1.2.5.7`) — 293 mutation routes, `review_required` 0,
  `unmatched_scope_routes` 0, `central_lock_guard_only` 0, contract suite 22/22.
- **New gates landed this week** — `committed-tree-compiles` (`a411a2c`) builds from
  `git write-tree` + `git archive` into a clean dir so nothing from the working tree can leak in;
  feature-branch CI triggers (`hsm-nqcv`).

**The single most valuable cultural asset: beads correct their own closures.** `08o5.5` closed
claiming "rules only ADD markers, so adoption can only make the gate stricter," then an
adversarial review proved the opposite — a rule adding the *first* marker made a
previously-REFUSED compaction ADMITTED, inverting the guarantee. That correction was written into
the closed bead rather than buried. A team that does this can be trusted with the rest.

---

## 5. Where it is going — one P0 spine

Everything hangs off verified local identity. This is a real dependency chain, not a priority list:

```
  hsm-7pr8  ─┐
             ├─→  tbh.1.2.3  ─→  tbh.1 / tbh.2  ─→  tbh  ─→  th1.8  ─┬─→  th1     (runtime consolidation)
  tbh.1.2.5 ─┘   (security      (identity +        (gate)   (cutover ├─→  nwy.2   (executor seam)
                  review)        self-healing)               + roll- └─→  eoqe    (human collab layer)
                                                             back)
```

Programs and how close they are:

| Program | Children closed | What it delivers |
|---|---|---|
| `hsm-lcm-frontier-compaction-08o5` | **6/6 — eligible to close** | Deferred validation + learned compaction guidelines |
| `hsm-scenario-lab-workflow-economics-6jr` | 10/11 | Conversational workflow-economics engine |
| `hsm-review-control-tower-my1p` | 8/9 | Decision-ready agent code review |
| `hsm-th1` | 7/8 | Runtime consolidation + canonical-path cutover |
| `hsm-airflow-primitives-nwy` | 4/5 | Deferrable sensors, executor seam, retry/trigger rules |
| `hsm-verified-local-identity-...-tbh` | 0/2 | **The gate everything waits on** |

`tbh.1` is P0, **ready, and unclaimed**. It unblocks the longest chain in the graph.

---

## 6. Code map — where to actually look

| Path | Role |
|---|---|
| `src/bin/hsm_console.rs` | The API the console talks to. Loads `.env`, connects Postgres, runs migrations, starts workers. **This is the product spine.** |
| `src/company_os/` | 271k LOC. The operational graph. Hotspots: `vcs_broker.rs` (12k), `http_api.rs` (11k), `http_tasks.rs` (6.4k) |
| `migrations/` | 220 files. **Treat as product contracts**, not schema housekeeping |
| `crates/company-os-core/src/database.rs` | Role-membership validator that fails closed — the thing that refused to start |
| `web/company-console/` | The operator UI |
| `crates/hsm-api-contract/` | Shared request/response types that prevent handler/caller drift |
| `docs/REPO_MAP.md` | Separates product spine from research lanes and legacy surfaces. **Read before exploring** — `src/main.rs`, `src/bin/personal_agent.rs` and the top-level `web/` are *not* the product path |

---

## 7. What to ask him to do first — in this order

Order matters, because step 1 determines whether anything else is verifiable.

1. **Reconcile the two branch lineages.** `http_worker.rs` and `self_improvement.rs` are the two
   files. The swarm has already proven it cannot do this mechanically. This is the single
   highest-leverage task available and it is a human merge.
2. **Produce one branch that builds *and starts* from committed code** with auto-migrate enabled
   and serves an authenticated read of `/tasks` with no env overrides. That is `hsm-q9sc`'s
   acceptance, and it is the precondition for trusting any gate.
3. **Extend the compile gate to a start-up gate.** `hsm-nc6j`'s own closing note asks for this
   explicitly: a green compile gate would have passed the entire time the system was unrunnable.
4. **Then take `tbh.1`** — P0, ready, unclaimed, unblocks the spine.
5. Get CI green on the reconciled branch before merging to `main`.

---

## 8. Gotchas he will hit in the first hour

- **`br ready` lies by omission.** `hsm-q9sc` appears claimable; half of it is already committed
  at `11f4705`. Always read the bead's closing *comment*, never `close_reason` — several close
  with "see closing comment for the decision taken."
- **"In progress" is not "someone is on it."** 27 claims, none fresh by the ledger's own measure;
  the most recently touched is ~9h old.
- **Bead `notes` are append logs and go stale.** Closed beads still lead with "NOT STARTED."
- **Test DB needs a `rolcreatedb` role** — `postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os`,
  *not* the runtime role, which fails closed with `42501` and looks like a broken database.
- **`git merge-tree` clean ≠ merge valid.** Compile the result. Always.
- **A pipe masks cargo's exit code.** Several "green" results in this repo's history were
  `cmd | tail` hiding a non-zero exit.

---

## 9. How to frame the conversation

Lead with the branch problem, not the architecture. The instinct is to open with the governance
substrate because it is the impressive part — but he cannot evaluate any of it while the
question "does committed code run?" is open. Sequence the pitch the same way the work should go:

1. *Here is what it does and the bet it makes* (§1) — two minutes.
2. *Here is the one thing blocking verification* (§3) — this is where he earns his first win.
3. *Here is what is already proven, so you know the foundation is real* (§4).
4. *Here is the spine and where you fit* (§5, §7).

The honest headline: **this is a system with a strong, database-enforced governance foundation and
unusually rigorous self-review, currently held back by a consolidation debt that one focused
human merge can clear.**
