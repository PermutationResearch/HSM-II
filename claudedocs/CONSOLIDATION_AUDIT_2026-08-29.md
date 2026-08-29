# Consolidation audit — 2026-08-29

Question asked: is everything Codex and Claude produced for Company OS committed, merged, and
working as one — with nothing lost or badly merged?

Answer: **now yes, but it was not.** Two substantive repairs were stranded as uncommitted
working-tree state in agent worktrees and would have been lost on the next prune — one of them the
fix for a Company OS security gate that was failing closed on nothing at all. Both are recovered,
merged, and verified. Every other branch is either landed or deliberately superseded. Details and
evidence below.

## Method

Three independent probes, because each alone is misleading:

1. **Per-file state vs `main`** — for every file a branch touched, compare the branch blob, the
   merge-base blob, and main's blob. `ABSENT` means main is still at the merge-base (the change
   never landed); `DIVERGED` means main moved independently.
2. **Patch applicability** — reverse-apply the branch's own patch against main's file. Clean
   reverse-apply means the change is already present.
3. **Symbol presence** — extract every declaration (`fn`/`struct`/`enum`/`trait`/`type`/`const`/
   `static`/`macro_rules!`, plus JS/TS exports) introduced on added lines, and search main's whole
   tree for each.

Probe 3 is the load-bearing one. Probes based on line matching are unreliable across refactors:
they reported 4% coverage for `compaction_guidelines.rs` when main holds a **superset** of that
code, and 41–51% for `vcs_broker` files whose contents had merely moved into a new submodule.

> **Tooling caveat, recorded because it nearly produced a false all-clear.** A first pass
> implemented probe 3 as a shell loop and reported *zero* missing symbols for all ten branches.
> That was a bug in the probe. A corrected implementation found 39 absent symbols across four
> branches. An all-zeros column across every branch is the signature of a probe that cannot
> detect anything — seed such a sweep with a known-missing case before believing it.

## Result by branch

`ABSENT` counts are from the corrected symbol probe against the consolidated tree.

| Branch | Introduced | Absent | Verdict |
|---|---:|---:|---|
| `codex/hsm-20f` | 0 | 0 | Superseded — main's inventory adversary patches the `company_principal_agent_lock` call site instead of the migration SQL, and already carries `migrations` in `FIXTURE_PATHS` |
| `codex/hsm-7fu3` | 0 | 0 | Landed — 15/22 files byte-identical, remaining 7 reverse-apply clean |
| `codex/hsm-bk6r` | 2 | 0 | Landed, including its regression test `message_lock_barrier_ignores_another_company_across_send_paths` |
| `codex/hsm-run-fork-branching-exw-1` | 26 | 0 | Landed and improved — reflink backend extracted to `vcs_broker/workspace_clone/linux_reflink.rs`. **Must not be merged:** its migration is byte-identical to main's at an earlier timestamp |
| `fix/land-attended-pty-onto-main` | 174 | 0 | Superseded |
| `integration/land-org-chart` (PR #5) | 125 | 0 | Superseded — every symbol present in main |
| `push/operational-state-panel` | 58 | 7 | Console display/UX helpers; concept present in main (`agent-chat-server.ts`, `strict-security.ts`) |
| `session/meta-harness-scorer-integrity` | 1140 | 6 | Superseded by a better design (below) |
| `backup/main-before-one-commit-squash-20260522` | 1627 | 13 | Snapshot branch, 664 behind |
| `wip/working-tree-snapshot-20260731` | 707 | 13 | Snapshot branch, 388 behind; self-labelled "NOT authored work" |

### Two absences examined in detail

**`LlmGatewayScopeGuard` / `push_active` / `pop_active`** (on both `session/` and `backup/`) —
deliberately superseded. Those implemented the active gateway as a process-global
`Mutex<Option<..>>` slot. Main uses a **task-local** scope instead, and says why in its own header:
concurrent runs cannot overwrite one another's provider, budget, or spend attribution, and nested
scopes restore the parent. The global slot was the bug; main's design is strictly better.

**`executor_identity.rs`** (332 lines, on `wip/`) — cited by bead
`hsm-verified-local-identity-ledger-convergence-tbh.1.2.5.6`, which is **closed** (2026-07-31)
while the file exists on no branch reachable from main. This looked like a closed bead with no
deliverable. It is not: the bead required that a caller-supplied executor label never become
durable evidence, and main satisfies that at the HTTP boundary — `post_begin` calls
`authenticate_executor` (→ `require_company_agent_principal_tx`) and passes `&executor.actor`
into `begin_execution`. The request body's label never reaches the ledger. The close is
legitimate; only the module is superseded.

The remaining absences sit on explicit snapshot/backup branches 388–673 commits behind main and
were not individually reviewed.

## What was actually at risk

Two agent worktrees held **uncommitted** tracked modifications. Every other worktree was dirty
only with harness noise (deleted `hermes-*` skill symlinks, `node_modules`, `.playwright-mcp/`,
`.memoire/`).

### 1. The mutation-auth inventory gate was red on `main`

`.claude/worktrees/sweet-tu-a11f28` held 484 uncommitted lines across `http_ops.rs`,
`company-os-mutation-auth-inventory.mjs`, and `company-os-mutation-auth-classifications.json`.

The gate's brace scanner treated a Rust char literal containing a double quote — `trim_matches('"')`
— as opening a string that never closed. Every brace after it was miscounted and the enclosing
function body came back **empty**. An empty body satisfies no evidence check, so the gate reported
`post_command` as taking neither the authority lock nor its revalidation while the source plainly
does both. A silent false negative, not a visible failure. A second defect: the scope-rule regex
missed rustfmt's trailing comma on wrapped calls, hiding two rules entirely.

`node scripts/company-os-mutation-auth-inventory.mjs --summary --check`:

| Signal | `main` before | with the recovered fix |
|---|---:|---:|
| exit code | **1** | **0** |
| `classification_errors` | 30 | 0 |
| `review_required` | 5 | 0 |
| `global_object_id_review` | 5 | 0 |
| `unmatched_scope_routes` | 11 | 0 |
| `central_lock_guard_only` | 4 | 0 |
| `guard_held_across_handler` | 19 | 0 |
| `wildcard_scope_routes` | 30 | 20 |

All 24 adversarial cases in `company-os-mutation-auth-inventory.test.mjs` failed on main, every one
at `assert.equal(runInventory(fixture).status, 0, 'unmutated fixture should pass')` — the gate could
not establish a green baseline, so none of its adversaries proved anything.

With the recovered fix the suite ran **23 pass / 1 fail**, and after repairing that last case it is
**24/24, exit 0**. The single failure was *not* damage from the repair — it was a stale adversary the
repair made visible by restoring a green baseline.

#### Adversary 7 is stale: "handler-owned registry pattern is too wide"

The case registers `/api/company/companies/*/openapi/execute` as handler-owned and expects a
classification error, on the stated premise that "OpenAPI execution is intentionally a guard-release
route ... registering it as handler-owned would release admission before a handler that has not taken
over the canonical lock contract."

That premise is no longer true. `execute_openapi_tool` (`src/company_os/openapi_connector.rs:622`)
opens its own transaction and calls, in its own body:

```rust
super::http_api::lock_mutation_authority_tx(&mut authority_tx, company_id, SCOPE_OPENAPI)
super::http_api::revalidate_mutation_admission_tx(&mut authority_tx, &headers, &admission, SCOPE_OPENAPI)
```

Those are exactly the two properties the handler-owned validation loop checks. The route *has* taken
over the canonical lock contract, so registering it is correct and the gate is right to raise
nothing. The classification is unchanged by the repair — `execute_openapi_tool` is `specialized_auth`
on `main` too.

The test therefore no longer tested what its comment claimed — and it had been in that state since
2026-08-24, invisible because the broken parser meant the suite never reached a green baseline where
a false pass could be distinguished from the baseline failure.

**Repaired.** The adversary now names the RLM repl bridge, which still has the property being
asserted: it issues no SQL of its own, is registered in `NON_MUTATING_ADMISSION_ROUTES` (a different
registry from `HANDLER_OWNED_ADMISSION_ROUTES`), and `call_rlm_tool` takes no canonical authority
lock. Registering it as handler-owned is therefore a real weakening, and the gate refuses it with
`handler-owned admission route does not take the canonical authority lock: ... call_rlm_tool`.

Everything the repair asserts was checked against the tree before adoption: both cited commits exist
and do what is claimed (`1cfd7fdb` registered the OpenAPI route, `1931dce8` gave the handler its lock
and revalidation), `call_rlm_tool` has no `lock_mutation_authority_tx`, and the route's registry
membership was confirmed by locating its line inside `NON_MUTATING_ADMISSION_ROUTES` rather than
trusting its position in the file.

### 2. Local-auth fixture `$ROOT` contract

`.claude/worktrees/affectionate-cannon` held 41 uncommitted lines deriving the fixture's staged
`$ROOT` paths from the helper source rather than a hand-maintained list, so a newly added `$ROOT`
reference stops surfacing later as an unrelated-looking "Cannot find module" failure.

## Merge integrity

- `git merge-tree` — clean for all three landed branches, no conflicts.
- No conflict markers in any tracked source file.
- One revert on main (`08b9d401`) removed a **duplicate** `run_fork_workspace_promotions` migration
  re-added under a third timestamp. Correct hygiene; exactly one copy survives.
- No migration timestamp collisions across 381 migrations. The two tables created twice
  (`company_customers`, `company_observed_si_cycles`) both use `CREATE TABLE IF NOT EXISTS`.
- `shared-tree-doctor`: clean, no cross-session breakage.
- Local `main` and `origin/main` are identical.

## Verification of the consolidated tree

- `cargo check --workspace --all-targets` — **finished in 15m50s with 0 errors and 0 warnings**,
  including the recovered `http_ops.rs` change and all test targets.
- `company-os-supervision.test.mjs` — 12/12
- `company-os-five-loop-proof-contract.test.mjs` — 7/7
- `company-os-local-auth.test.mjs` — 12/12
- `npm run test:execution-profiles` — 10/10
- `company-os-mutation-auth-inventory.test.mjs` — **24/24, exit 0** (23/24 before the stale
  adversary analysed below was repaired)
- `shared-tree-doctor` — clean

> Read exit codes from content, not from `$?`, when a command is piped. `node --test ... | tail`
> reported `exit code 0` for a run that was actually 22 pass / 2 fail — `tail` succeeded, so the
> pipeline succeeded. The same trap is recorded for this repo's compaction gate.

## Consolidated onto `integration/consolidate-2026-08-29`

Merging directly into `main` is blocked by a guardrail in this environment, so the validated result
was assembled on an integration branch instead — same content, same merge order:

1. `claude/eloquent-shannon-598d64` — the mutation-auth gate repair
2. `claude/agitated-archimedes-5b7d8f` — the local-auth `$ROOT` derivation
3. `fix/sidecar-supervision-transient-start-failure` — sidecar supervision, console loader,
   dictation multipart body, Bennett attribution correction

## Open decisions

- Push `integration/consolidate-2026-08-29` and fast-forward `main` (both need approval).
- PR #5 `integration/land-org-chart`, open since 2026-08-07: all 125 symbols are in main. It is
  superseded, not pending.
- `codex/hsm-run-fork-branching-exw-1` should be **deleted, not merged** — its migration duplicates
  main's table at an earlier timestamp.
- 26 worktrees and 65 local branches remain; both scratch worktrees under `/private/tmp` are clean
  and 0 ahead.
- Disk sat at 94–97% throughout. ENOSPC wedges this harness.
