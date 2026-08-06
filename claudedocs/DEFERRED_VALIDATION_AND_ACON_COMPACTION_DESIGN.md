# Deferred-validation and learned-guideline compaction — design

Two additions to the LCM/agent-context compaction system, sequenced so each
lands on an existing governed seam. Terminology from the literature: capability
A is Slipstream-style **trajectory-grounded deferred validation**
(arXiv:2605.08580); capability B is ACON-style **guideline optimization from
full-vs-compressed failure pairs** (arXiv:2510.00615). Both keep the repo's
standing invariant: **no LLM call inside the compactor**, every lossy act
gated, receipted, and recoverable.

## Verified current state (2026-08-05)

| Piece | State | Evidence |
|---|---|---|
| Gate-controlled compaction manager | Built + tested, **no live caller of `should_compact`/`plan_compaction`/`apply_compaction`** | `crates/hsm-agent-context/src/manager.rs`; only test + gate-binding references |
| `LcmCompactionGate` (crate gate → LCM semantic-quality) | Built + tested, not constructed in live code | `src/lcm/agent_context_gate.rs` |
| LCM two-tier compaction | Live only in the legacy TUI; **soft threshold returns `AsyncTriggered` and nothing consumes it** | `src/lcm/mod.rs:414-424` |
| Recall tools (`lcm_recall`/`lcm_search`/`trace_recall`) | Built + tested, **`make_recall_tools*` has zero callers** | `src/lcm/recall_tools.rs:374-389` |
| Transport executor transcript accounting | Uses `ContextManager` for recording/truncation only — never compacts | `crates/hsm-agent-transport/src/executor.rs:22` |
| Compaction ledger receipt | Ready (`step_kind: "compaction"`, verdict + rollback leaf) | `src/company_os/trace_store.rs:119` |
| Self-improvement surfaces | `prompt_instruction \| tool_description \| skill_markdown` low-impact; `system_policy`/`global_system_prompt` hard-blocked | `src/company_os/self_improvement.rs:394,1840` |
| Eval-runner session compaction | Deterministic, config-gated snip with explicit boundary marker | `src/eval/runner.rs:1599` |

Consequence for scoping: the "async" lane and the crate-level compaction are
**pre-wired but dormant**. Capability A is therefore two beads, not one:
(A1) the deferred-validation state machine in the crate, (A2) wiring it into
the live lanes that currently no-op or never compact.

## Capability A — deferred validation (Slipstream-style)

### Mechanism

New state machine in `hsm-agent-context` (crate-level, host-agnostic so both
the transport executor and the LCM lane can drive it):

```
Idle → (soft threshold) → PendingCandidate → (K observed turns) → Validate
     Validate: pass → gate-admit → install (receipt: mode=deferred)
               miss → targeted repair → re-validate once → install | Refuse
(hard threshold at any point) → blocking compaction (receipt: mode=forced)
```

1. **Plan, don't install.** At `should_compact()` (soft), run
   `plan_compaction()`, build the deterministic summary, inventory markers,
   and hold a `PendingCandidate { plan, summary, markers,
   planned_at_item_index, rollback_pointer }`. History untouched; execution
   continues on the original context. This fills the dangling
   `CompactionResult::AsyncTriggered` lane.
2. **Observe the real trajectory.** Items recorded after
   `planned_at_item_index` are the observation window. Default
   `validation_observation_turns = 2` (config, sibling of
   `min_preserved_recent_turns`).
3. **Deterministic trajectory-grounded validation.** For each observed item,
   extract references — file paths, call/node ids, and marker-evidence
   n-grams (reusing `semantic_quality::inventory_markers` extraction) — and
   flag any reference that occurs in the summarized window but in none of
   {summary, retained, recent, canonical context}. A flag means the agent
   *actually used* something the candidate would have dropped. No judge
   model; pure overlap computation.
4. **Targeted repair.** On misses, append the missed evidence to the
   summary's `[Preserved evidence]` block (re-plan with the union marker
   set), re-validate once. Second failure → refuse, stay on original
   context, wait for the next trigger or hard threshold.
5. **Gate still decides.** A validation pass does not bypass
   `CompactionGate::admit` — the LCM semantic gate remains the authority.
   Validation is additional evidence in the proposal, and the receipt gains
   `validation: { mode, observed_turns, misses, repaired }`.
6. **Candidate invalidation.** Any mutation overlapping the planned window
   (e.g. `trim_tool_outputs_to_fit_window` rewrites) discards the candidate;
   re-plan from scratch. Fail-closed behavior of `apply_compaction` is
   unchanged.

### Wiring (A2)

- **LCM lane:** `maybe_compact` soft branch drives the state machine instead
  of returning a bare `AsyncTriggered`; hard branch unchanged (forced,
  receipted as such).
- **Transport executor:** after `record_items`/`update_reported_tokens`,
  drive the same state machine; gate bound via `LcmCompactionGate` at the
  integration site (monolith side — crate deps point monolith → crates).
- **Receipts:** every install/refusal persists through
  `TraceStep::compaction_receipt` so the ledger records validation evidence,
  not just admission.
- **Recall-tool registration (discovered gap, own bead):** register
  `make_recall_tools_for_company` in the live worker startup so the lossless
  half is actually reachable by agents; without it, node-id markers in
  installed summaries point at tools that don't exist.

## Capability B — learned guidelines (ACON-style)

Route through the **existing self-improvement pipeline** instead of a new
optimizer. "Guideline" here is not prose: it is a deterministic
marker-inventory rule (pattern → `MarkerKind`), preserving the
no-LLM-in-compactor property while still being *learned from failures*.

1. **Evidence (lab first).** Eval runner gains a paired-run mode: same
   task/seed, full-context vs compacted (`session_compaction_enabled`
   toggled). Divergence where full succeeds and compacted fails emits a
   `compaction_failure_pair` artifact: task id, diff of dropped content, the
   failing step, and which dropped span the failing step needed.
2. **Proposals.** New low-impact `target_surface: "compaction_guideline"` in
   `generate_proposals`; the patch payload is a candidate inventory rule
   (e.g. a pattern classifying the dropped span as `Constraint` /
   `FileReference`). High-impact hard-block list untouched.
3. **Replay gate.** Statically checkable, matching the current replay
   stance: re-run `inventory_markers` + `admit_compaction` over the failing
   pair's source window with the candidate rule active and assert the
   previously-dropped evidence is now inventoried (so the gate would refuse
   or the summary would preserve it). No counterfactual execution claimed.
4. **Apply.** Admitted rules land in a `compaction_guidelines` table;
   `inventory_markers` loads active rules (company-scoped) in addition to
   its built-ins. Autonomous apply stays behind the existing
   `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` / kill-switch flags.
5. **Effectiveness + rollback.** Existing sweep machinery; the failure class
   is compaction-loss failures; an ineffective rule is rolled back and its
   failure re-opened, exactly like skill patches today.

## Sequencing and bead structure

Epic with five children (IDs assigned at filing; grep ledger first):

| # | Bead | Depends on |
|---|---|---|
| 1 | Deferred-validation state machine + deterministic validator + repair, in `hsm-agent-context` (tests: pass/miss/repair/invalidate/forced) | — |
| 2 | Wire live lanes: LCM soft branch + transport executor + trace-store receipts | 1 |
| 3 | Register recall tools at live worker startup (kills the dead-code gap) | — |
| 4 | Eval-runner paired-run collector emitting `compaction_failure_pair` | — |
| 5 | `compaction_guideline` surface: proposals, replay check, guidelines table, `inventory_markers` loading | 4 |

Out of scope, recorded for honesty: snapcompact-style pixel rendering
(blocked on a vision-capable default model; revisit when the model lane
supports it), and any LLM-judge validation (contradicts the deterministic
invariant; the deferred validator gets the same benefit from real-trajectory
overlap).
