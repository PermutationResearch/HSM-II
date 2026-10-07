# Self-improving harness: closed loop on the runtime-policy path

Date: 2026-10-06 · Status: proposed, not started · Label: `runtime-expansion`

## Goal

One Company OS company runs this loop end to end with no hand-run scripts:

```text
real agent-chat traces → refiner → one candidate RuntimePolicy delta
  → server-side held-out evaluation → bounded canary
  → approval doorbell → separate verify / review / activate (humans)
  → runs tagged with the active policy → effectiveness sweep → automatic rollback if worse
```

Done means a single delta has gone through every stage on the local stack. The
recorded evidence is the delta id, both evaluation run ids, the activation
receipt, tagged runs, and a sweep verdict. Every stage must also fail closed
when its evidence is missing or forged.

The loop changes harness *policy* (the prompt program). It does not change
model weights, the evaluator, or its own thresholds.

## What exists today

Code survey 2026-10-06. Citations are against `integrate/p0-consolidation` @ `7c0ec183`.

**The live policy path is the database, not the JSON file.**

- Tables `runtime_policy_deltas` (`migrations/20260524120000__runtime_policy_deltas.sql`) and
  `runtime_policy_versions` (`migrations/20260524133000__runtime_policy_activation_and_trace_skill.sql`;
  one active row per company).
- Delta lifecycle:
  - `runtime_policy_deltas.rs`: create `:125` (bound to the proposer and to the
    active policy digest), verify `:294` (distinct principal; evidence must be a
    non-empty object), review `:440` (approval requires a prior verify).
  - `runtime_policy_activation.rs`: activate `:581`, rollback `:874`.
- Activation already demands, via `require_runtime_policy_eval_tx` (`runtime_policy_activation.rs:365`),
  a passed `held_out` row **and** a distinct passed `bounded_canary` row in
  `company_eval_runs`. Each row is bound to:
  - the candidate digest;
  - the current `company_eval_dataset_content_hash`;
  - `promotion_domain = "runtime_policy"`.

  The canary also needs `baseline_digest = rollback_target_digest`, `bounded`,
  `rollback_ready`, and `traffic_bps`. `promotion_gates::require_activation_evidence`
  adds proposer ≠ verifier and valid digests.
- Consumers: worker prompts (`runtime_policy_apply.rs:296`, from `http_worker.rs` ~3555) and
  console agent-chat (`agent-chat-server.ts:2206-2240`, `GET …/runtime-policy/active`).
  Worker run metadata already records `policy_version` (`agent_runs.rs:1601-1603`).
- Candidate builder: `company_os_harness_candidate_policy.py` builds an inert RuntimePolicy
  from a filled delta. It writes only a typed `prompt_program` layer
  (`hsm.company_os.prompt_program.v1`, 64 KiB cap) and refuses other surfaces.
  `company_os_promote_runtime_policy.py` POSTs it to `…/runtime-policy/deltas` (`:213`).
- Refiner: `company_os_refiner_pass.py` → `company_os_llm_refiner.py` →
  `harness_delta_filled.py::validate_filled_delta`. Review-only; at most one `suggest` patch.
- Paired evaluator precedent: `self_improvement/candidate_effect.rs` (`hsm.si.candidate-effect/v1`).
  - Baseline and candidate system prompts run over the company's enabled eval-pack cases.
  - Same model, temperature 0, N runs per case (`HSM_SI_CANDIDATE_EFFECT_RUNS`).
  - Pass requires: no case regressed, thresholds met, and delta ≥ `HSM_SI_CANDIDATE_EFFECT_MIN_DELTA`.
  - Plan and dataset are digest-bound.
  - Hard-wired to self-improvement proposals.
- Change-admission thresholds: `config/company-os-harness-constitution.json` `change_admission.benchmark`.
  - Paired fail 0.1, historical cliff 0.25, minimum 20 samples, maximum CV 0.15.
  - Threshold authority is `operator_signed_decision`.
  - Agents may not raise thresholds or rewrite the baseline after a failed candidate.

## Gaps this plan closes

| # | Gap | Evidence |
|---|---|---|
| G1 | Nothing in production writes a `runtime_policy` `held_out` eval run, so activation cannot be satisfied except by hand-written SQL | only `runtime_policy_activation.rs:1279-1310` (tests) sets `"promotion_domain":"runtime_policy"`; `/eval-runs` is GET-only |
| G2 | No `bounded_canary` run producer and no canary mechanism for runtime policy | same; the cohort routing in `extension_rollout.rs` is extension-only |
| G3 | The refiner reads eval NDJSON only; there is no exporter from real agent-chat runs | `company_os_refiner_pass.py:103-196`; the `trace-router/export` output feeds router training, not the refiner |
| G4 | No scheduler; the nightly `.github/workflows/meta-harness.yml` is dead while Actions is billing-blocked, and it never promoted anything | `meta-harness.yml:32-34` |
| G5 | Console agent-chat runs carry no structured policy tag (only prompt text) | `agent-chat-server.ts:2434, :3672` |
| G6 | No post-activation effectiveness check or auto-rollback for runtime policy | `patch_registry.rs` and `effectiveness_sweep` are tied to `self_improvement_proposals` |
| G7 | The evaluator's `passed` is whatever the row writer said; constitution thresholds are not applied to runtime-policy evaluation | `require_runtime_policy_eval_tx` checks `run.passed` only |
| G8 | No size budget: accepted rules only accumulate | instruction total 48,576 > frozen 46,823 already fails `company-os-harness-constitution.mjs` on `main` |

## Design

### Invariants (every milestone)

1. **The evaluator is server-side and fixed.**
   - Only a Company OS route writes `runtime_policy` eval rows, and it computes `passed` itself.
   - The evaluator version and digest are constants in code.
   - A contract test asserts the thresholds equal `company-os-harness-constitution.json`.
   - The loop cannot edit the thresholds, the eval pack, or the evaluator.
2. **One live candidate per company.** Create refuses a new harness-loop delta while
   another is `pending_review` or `approved_review` and not yet activated or rejected.
3. **Humans activate.** The loop proposes and evaluates. Verify, review and activate stay on the
   existing separate-principal routes, and model-driven principals are refused, as in
   `authenticate_apply_principal_tx`.
4. **Held-out means disjoint.** Refiner input excludes runs whose task or prompt comes from
   the eval pack, and the evaluator replays only eval-pack cases.
5. **Every candidate is size-checked.** A candidate may not grow the active `prompt_program`
   beyond the budget (D3). Removing or replacing a rule is a first-class candidate.
6. **New mutation routes follow the gates.** Each new route is handler-owned, locks and
   revalidates in its own transaction, writes a governed receipt, and passes
   `company-os-mutation-auth-inventory.mjs --check` and `company-os-mutation-receipt-coverage.mjs --check`.

### Components

| Stage | Component | New or reuse |
|---|---|---|
| Trace export | `scripts/meta-harness/company_os_agent_chat_turns_export.py`: reads recent terminal agent-chat runs over authenticated read routes (run story / run events) and writes the `company_os_turns.jsonl` rows the refiner consumes | new |
| Refine | add a `--turns-jsonl` input mode to `company_os_refiner_pass.py`; keep `company_os_llm_refiner.py` and `validate_filled_delta` unchanged | extend |
| Candidate | `company_os_harness_candidate_policy.py` with `--base-policy` taken from `GET …/runtime-policy/active`; size check added | extend |
| Propose | `company_os_promote_runtime_policy.py --harness-proposal`, sending `expected_active_policy_digest`; source tag `harness_loop` | reuse |
| Held-out eval | `POST …/runtime-policy/deltas/:delta_id/evaluate`: generalise the `candidate_effect` paired replay from `CandidateBinding{proposed_patch}` to a compiled RuntimePolicy prompt; write `company_eval_runs` with `promotion_domain:"runtime_policy"`, `evaluation_kind:"held_out"`, `candidate_digest`, `baseline_digest`, current dataset hash, evaluator `scorer_version`, and `passed` computed against the constitution thresholds | new (Rust) |
| Canary | per D1 | new |
| Doorbell | raise `company_approval_requests` `action_type='runtime_policy_activate'` when both eval rows pass, following `raise_apply_approval_doorbell` (`self_improvement.rs:3174-3236`); notification only | new (Rust) |
| Activate | existing verify → review → activate | reuse |
| Tag | console: PATCH `meta.harness_policy = {version_id, version, digest, source}` on the agent run, following `recordWorkerQualityContext` (`agent-chat-server.ts:3624-3649`); worker already records `policy_version` | extend |
| Effectiveness | `runtime_policy_effectiveness_sweep` on the automation tick: for an active harness-loop version past its window with enough runs, compare outcome rates against the previous version's window; if worse beyond threshold, roll back through the core of `rollback_runtime_policy_version` with a governed receipt. Flag: `HSM_HARNESS_POLICY_AUTO_ROLLBACK` | new (Rust) |
| Schedule | per D2 | new |

## Milestones

Each milestone ends with its own tests. A new regression test must be shown failing
with the fix removed (AGENTS.md test rules).

**M0. Preflight (read-only)**
- Count `runtime_policy_versions` and `runtime_policy_deltas` rows per company.
- Pick a pilot company with at least 20 enabled `company_eval_packs` cases.
- Confirm the active-policy digest.
- Decide D1–D4.

**M1. Server-side held-out evaluator (G1, G7)**
- Add the `evaluate` route, the generalised paired replay, and constants pinned to the constitution.
- Tests (sqlx, test cluster on 5499):
  - a passing candidate writes a row that `require_runtime_policy_eval_tx` accepts;
  - fewer than 20 samples, CV over 0.15, or paired fail over 0.1 each yield `passed=false`;
  - a caller cannot supply `passed`;
  - a stale dataset hash is refused.
- Gates: auth inventory, receipt coverage, bind-arity.

**M2. Bounded canary (G2)**
- Implement the D1 choice and write a `bounded_canary` row with
  `baseline_digest = rollback_target_digest`.
- Test: activation succeeds only with both rows present and distinct.

**M3. Trace export and refiner input (G3)**
- Write the exporter and the `--turns-jsonl` mode.
- Tests:
  - rows from eval-pack runs are excluded;
  - redaction leaves identity intact (redaction/actor invariants);
  - the refiner produces a valid filled delta from exported turns.

**M4. Loop driver (G4, G8)**
- `scripts/company-os-harness-loop.sh`: export → refine → candidate → size check → POST delta → POST evaluate.
- Idempotent per active digest. `--dry-run` writes artifacts only.
- Tests:
  - a second run with an open candidate is a no-op;
  - an oversized candidate is refused before POST.

**M5. Doorbell and run tagging (G5)**
- Add the approval request and `meta.harness_policy`.
- Tests:
  - the doorbell is idempotent;
  - a console chat run carries the active version id and digest.

**M6. Effectiveness sweep and auto-rollback (G6)**
- Tests:
  - a worse window rolls back to the recorded target with a receipt;
  - too few runs means no verdict;
  - the flag off means no action.

**M7. End-to-end on the local stack**
- One delta through every stage on the pilot company.
- Record ids and receipts in `tasks/todo.md` (or the Company OS task) and in this file.

## Decisions needed

- **D1, canary form.**
  - (a) Live cohort: the active-policy read returns the candidate for a hashed `traffic_bps` share of runs.
  - (b) Shadow canary: replay the candidate, inert, over a bounded sample of recent real turns.

  (b) has no live effect and can ship first, but the gate's `traffic_bps` field then describes a
  sample, not traffic. Changing the gate's meaning is an operator decision.
- **D2, scheduler.** Options: a launchd job beside `packaging/companyos/services/com.companyos.daemon.plist`,
  or a server-triggered job from the automation tick that shells out to the driver.
  GitHub Actions is not an option while billing blocks it.
- **D3, size budget.** The allowed net growth of `prompt_program` per candidate, and whether the
  existing instruction-freeze overage on `main` must be cleared first.
- **D4, rollback threshold and window.** The outcome metric, the minimum run count, and the window
  length for M6. Defaults must be operator-signed, following the constitution's threshold authority.

## Risks

| Risk | Response |
|---|---|
| The loop learns to pass its own grader | Server-side evaluator, pinned version and digest, a threshold contract test, held-out disjointness (invariant 4) |
| Too few samples per company | The minimum of 20 is enforced and an under-sampled run is `passed=false`; pooling across companies is out of scope |
| Shadow replay (`inert_raw_completion_answer_keywords`, single turn, no tools) misses tool-use behaviour | Record the limitation in the eval summary; D1(a) or a tool-aware replay is a follow-up |
| A concurrent edit of the active policy invalidates a candidate | Create already binds `expected_active_policy_digest`; the driver re-reads active before each POST |
| Root crate builds exhaust disk or swap here | Follow `scripts/cargo-reliable.sh` limits; run sqlx tests on 5499 only |

## Out of scope

- The file policy (`HSM_COMPANY_OS_HARNESS_POLICY_PATH`, `company_os_delta_apply.py`,
  `config/company_os_harness/`). It is bypassed whenever a company id exists; removal
  is a separate cleanup.
- Surfaces other than the prompt program: `tool_routing`, `runtime_guard`, memory, sub-agents.
- Model training (continual-harness M5), and Improvement Episode successor binding for
  harness policy (needs its own binding contract).

## Verification commands

```bash
node scripts/company-os-mutation-auth-inventory.mjs --check
node scripts/company-os-mutation-receipt-coverage.mjs --check
node scripts/check-sqlx-bind-arity.mjs
node scripts/company-os-harness-constitution.mjs
python3 -m pytest scripts/meta-harness/test_company_os_refiner_pass.py scripts/meta-harness/test_company_os_harness_candidate_policy.py
bash scripts/cargo-reliable.sh test --lib runtime_policy
bash scripts/agent-red-squigglies.sh
```

Before adding a route family or a `company_*` tool, read `docs/company-os/PLUGIN_RING.md`.
Before writing a migration, take the next free timestamp after the latest one in
`migrations/` at implementation time. On 2026-10-06 the latest was
`20261005010000__company_surface_event_recovery.sql`.
