---
name: resume-beads-work
description: Resume and systematically execute HSM-II Beads backlog work from a prior session. Use when the user asks to continue remaining Beads, pick the next/highest-impact Bead with bv robot mode, reconstruct unfinished work, investigate the codebase and architecture, coordinate coding agents, mark Beads as work progresses, or carry a Bead through implementation, evidence gates, review, and closure.
---

# Resume Beads Work

Run a ledger-governed implementation loop. Treat `bv` ranking as advisory and `br` readiness, dependencies, claims, holds, policy, and evidence gates as authority.

## Non-negotiable start

1. Read the complete root `AGENTS.md` and `README.md` before investigation or mutation. Do not rely on excerpts or prior-session memory.
2. Read every closer `AGENTS.md` that governs files likely to change.
3. Read the user's prior-session chunk. If it is empty, stale, or incomplete, reconstruct state from durable evidence; never invent the missing handoff.
4. Write an initial repository preflight from the request and known constraints before further non-trivial tools. Use `company_update_task` when available for Company OS work; otherwise update `tasks/todo.md`.
5. Inspect, without changing it:
   - `git status --short`, relevant diffs, and recent log;
   - the latest relevant sections of `tasks/todo.md` and `tasks/lessons.md`;
   - `br capabilities --format json`, `br sync --status --json`, `br ready --json`, and `br coordination status --json`;
   - `br show <bead> --json`, `br comments list <bead> --json`, dependencies, and `br gate list <bead> --json` for likely active work.
6. Refine the preflight and write a short plan when durable evidence changes the initial assumptions.

If the user explicitly requests a read-only analysis or forbids mutations, draft the preflight in the response instead of recording it and keep every Beads/file operation read-only.

Use exactly this preflight shape:

```text
Goal:    [measurable completion condition]
Risk 1:  [failure mode] -> if this happens: [response]
Risk 2:  [failure mode] -> if this happens: [response]
Risk 3:  [failure mode] -> if this happens: [response]
Abort if: [condition requiring escalation]
```

Add rollback and a human confirmation gate for destructive or high-risk work.

## Reconstruct the active state

Prefer durable evidence in this order:

1. Current worktree and file history.
2. Current Beads database state, event history, comments, and gates.
3. `tasks/todo.md`, run artifacts, traces, and linked commits.
4. The prior-session prose handoff.

Reconcile contradictions explicitly. Preserve all pre-existing dirty-tree edits as user work unless ownership is proven. Do not reset, discard, rewrite, or absorb unrelated changes.

If an in-progress Bead is coherently owned by the current session and has unfinished verified work, resume it before selecting a new Bead. If another active agent owns it, coordinate and choose non-overlapping work. A stale-looking claim is evidence to investigate, not permission to steal it.

When resuming a Bead already freshly claimed by the current actor/session, verify the claim and continue; do not issue a redundant claim mutation.

## Investigate architecture before editing

Build the smallest sufficient architecture map:

- Identify the Bead's acceptance criteria, dependency chain, affected runtime layer, authoritative ledger/state owner, callers, tests, migrations, and verification scripts.
- Start from the repository map and the domain references named by `AGENTS.md`; fetch only the relevant slices.
- Use `rg`/`rg --files`, symbol references, tests, generated architecture files, and recent linked commits.
- Distinguish the Intelligence layer's advisory signals from ledger/execution authority.
- Check the runtime-consolidation freeze. Until `hsm-th1.3` closes, require a `runtime-expansion` Bead depending on it for any major new execution mode, provider protocol, language binding, alternate loop, protocol server, or structured-runtime promotion. Defect repair, validation, security, observability, documentation, and consolidation remain exempt.

When the user explicitly requests code-investigation agents or the active runtime permits delegation, spawn focused explorer agents for independent questions. Give each a bounded scope and prohibit mutations. The main agent must personally read the complete instruction files and integrate the findings. Use worker agents only after assigning explicit file ownership, warning that other agents share the worktree, and establishing a communication path.

## Select work with robot evidence

Never launch bare interactive `bv` in an automated session. Refresh structured evidence:

```bash
bv --robot-next --format json
bv --robot-triage --format json
bv --robot-plan --format json
br ready --json
br scheduler --format json
```

`br` owns SQLite while `bv` reads the JSONL projection. Check `br sync --status --json --no-auto-import --no-auto-flush` before trusting `bv`; if the projection is stale, do not silently mutate it during read-only investigation. Flush only as part of an authorized state-changing workflow. Add `--no-auto-import --no-auto-flush` to diagnostic `br` commands when strict read-only behavior matters.

Use raw `br` only for read-only inspection. Route every mutation through `node scripts/br-governed.mjs <br args>` so new blocking edges cannot target already-closed Beads, satisfied historical prerequisite edges are preserved, SQLite is flushed to JSONL, and `beads.base.jsonl` is refreshed only from a clean sync state.

Run the project consistency verifier when dependency diagnostics or rankings are in question:

```bash
node scripts/verify-beads-ranking-consistency.mjs
```

The verifier cross-checks real dependency targets and live `br ready`, `br blocked`, and `bv --robot-plan` output. It treats legacy `br doctor` findings `dep.dead_closed_blocking_edges` and `dep.fully_unblocked_open` as informational only when every target exists and the live ranking surfaces agree with the dependency graph. A missing target or real ready/blocked/robot-plan contradiction remains a failure. `base_jsonl.missing_post_flush` remains a governed-maintenance failure; refresh it without deleting satisfied history with:

```bash
node scripts/br-governed.mjs repair --json
```

For parallel work explicitly requested by the user, also use:

```bash
bv --robot-triage-by-track --format json
```

Never pipe a generated `claim_command` into a shell. Inspect the candidate and claim it deliberately.

Choose in this order:

1. Resume coherent current in-progress work.
2. Choose a `br ready` item that removes a critical-path or high-centrality blocker.
3. Prefer a small enabling slice over a broad downstream feature when impact is comparable.
4. Respect user scope, runtime freeze, dependencies, active claims, file overlap, and available verification capacity.
5. Explain any departure from `bv --robot-next` with concrete evidence.

Do not let priority, PageRank, Flywheel scores, recommendations, or urgency bypass authoritative readiness or policy.

## Claim and communicate

Resolve a concrete actor name, then atomically claim:

```bash
br update <bead-id> --claim --actor "<agent-name>" --json
```

Re-read the returned issue and stop if the claim did not succeed. Add a Bead comment before editing that records the goal, file scope, expected checks, and collaborators:

```bash
br comments add <bead-id> --actor "<agent-name>" --message "CLAIM: goal=... scope=... checks=... collaborators=..." --json
```

Use append-only comments for checkpoints because `br update --notes` replaces notes. If work is genuinely blocked, record the cause and next runnable command, then mark it:

```bash
br comments add <bead-id> --actor "<agent-name>" --message "BLOCKED: cause=... next=..." --json
br update <bead-id> --status blocked --actor "<agent-name>" --json
```

If a claim was accidental or premature and no implementation began, release it explicitly with `br update <bead-id> --status open --assignee "" --actor "<agent-name>" --json` and explain why in a comment.

Use the runtime's agent messaging/reservation tools when available. Otherwise use Bead comments as the durable advisory handoff. Comments do not create locks. Communicate scope changes, discovered overlap, blockers, review findings, and handoffs promptly.

Parallelize only when the user explicitly asks and the worktree/isolation contract is safe. Give each worker disjoint ownership, require it not to revert others' edits, and keep one orchestrator responsible for Bead state, shared files, integration, gates, and closure.

## Execute one verified slice

1. Reproduce or establish a failing contract before fixing a bug when feasible.
2. Make the smallest coherent change satisfying the Bead's current acceptance criteria.
3. Re-plan immediately when runtime evidence contradicts the approach.
4. Add focused tests for the behavior and relevant boundary/race/security coverage.
5. Keep generated files generated, migrations append-only, and architecture/removal ledgers synchronized when applicable.
6. Record meaningful checkpoints as Bead comments. Include exact failures as well as passes.

Do not mark a Bead done because code exists. Completion requires the evidence its acceptance criteria and policy demand.

## Verify and record evidence

Run focused checks first, then the required broader gates. Derive exact commands from the closest `AGENTS.md` and the Bead. Common repository checks include:

```bash
bash scripts/cargo-reliable.sh check --lib
bash scripts/cargo-reliable.sh test --lib
npm --prefix web/company-console run build
npm --prefix web/company-console test
bash scripts/company-os-harness.sh smoke
bash scripts/agent-red-squigglies.sh
br lint
br dep cycles
```

Do not run irrelevant expensive suites merely for appearance. Do run every check required by the changed subsystem, acceptance criteria, or closure policy.

Turn outcomes into queryable Beads evidence, including failures. Use the repository bridge when applicable:

```bash
node scripts/beads-verification-gates.mjs record <bead-id> --gate <name> --status pass|fail --provider <provider> --evidence <pointer> --note <note>
node scripts/beads-verification-gates.mjs drift <bead-id>
node scripts/beads-verification-gates.mjs capacity <bead-id> --agents <count>
node scripts/beads-verification-gates.mjs claim-check <bead-id> --as-of <git-ref>
br gate list <bead-id> --json
```

Use exact artifact, command, trace, or commit pointers. Never record a pass for a check that failed or did not run. If a sandboxed check fails because local services are inaccessible, report that failure and rerun with the required authorization when permitted; distinguish environment failure from product failure.

For runtime-consolidation gates, include `br lint`, `br dep cycles`, refreshed `br ready`, robot next/triage, the drift gate, and red-squigglies. Final cutover work also needs the canonical Company OS smokes, extracted-crate tests, entrypoint/recovery/sandbox proofs, Console production build, independent architecture/security review, and a tested rollback point.

## Review, close, and continue

When resuming specifically to determine whether the active Bead is closeable, use this closure-audit preflight after confirming the named conditions:

```text
Goal:    Identify the exact remaining closure requirements.
Risk 1:  Stale Beads state -> confirmed sync health and authoritative Bead status.
Risk 2:  Contract mistaken for live behavior -> inspected dispatch and consumers.
Risk 3:  Old proof mistaken for final proof -> separated recorded gates from missing review.
Abort if: The active Bead or acceptance criteria differed; they did not.
```

Do not assert `they did not` until the active Bead and acceptance criteria have actually been compared. If they differ, abort the closure audit, record the discrepancy, and re-plan.

Before closure:

1. Re-read the Bead and map each acceptance criterion to evidence.
2. Obtain any required independent acceptance, security, concurrency, architecture, or UX review.
3. Resolve every Critical/Important finding and rerun affected checks.
4. Confirm required gates are current and passing with `br gate list`.
5. Run the drift/claim-integrity checks required for the slice.
6. Confirm the worktree contains no unintended changes.

Do not assume the local close policy defines every necessary gate. Build the mandatory gate set from the Bead's acceptance criteria, inherited agent context, runtime program contract, and affected subsystem; absence of recorded evidence is not a pass.

Close only through the normal governed path:

```bash
br close <bead-id> --reason "Completed: <specific proof>" --actor "<agent-name>" --json
br show <bead-id> --json
br sync --flush-only
```

Do not use `--force`, `--bypass-policy`, or dependency rewiring merely to finish. If normal closure refuses, leave the Bead open and report the exact gate or dependency.

After a successful close, refresh `br ready`, `bv --robot-next`, and `bv --robot-plan`. Continue the loop only while the user's requested scope remains active and the next item is safe and ready. Claim the next Bead before editing it.

## Stop conditions

Stop and hand off truthfully when:

- destructive action, new authority, or a product decision needs the user;
- another agent owns overlapping work that cannot be isolated;
- an authoritative dependency, hold, runtime-freeze gate, or required review blocks progress;
- verification fails and no safe in-scope fix remains;
- local resource or service constraints prevent required proof;
- the requested scope is complete.

Report the active Bead, state changes made, files changed, exact checks and outcomes, recorded gates/comments, unresolved blockers, and the next runnable command. Never imply that all tests passed when only focused checks ran.
