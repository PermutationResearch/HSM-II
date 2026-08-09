# Self-improvement: observable learning with governed promotion

This is the "Compound" arm of the Four-C's thesis. The automation timer keeps
the evidence loop live, but it does not silently turn observed correlations
into behavioral authority. Generation, replay, and effectiveness measurement
run continuously; application and model-visible prompt evidence are separate,
explicit controls.

## What it optimizes (and what it does NOT)

It synthesizes candidate **prompts, tool descriptions, and skills** from real
failures. **It does not train or fine-tune model weights** — there is no
weight-training path in this repo. "Learning" here means producing and
evaluating proposed changes to the scaffolding around frozen models. A proposal
does not become an instruction merely because the system generated or replayed
it.

## The loop

Driven each tick from `automation_tick` →
`self_improvement::run_self_improvement_cycle`
([self_improvement.rs](../../src/company_os/self_improvement.rs),
`HSM_SELF_IMPROVEMENT_AUTO_CYCLE=0` disables):

1. **Capture** — a failed run writes a `run_failure_events` row
   (`record_failure_event`, classified by `classify_failure`).
2. **Generate** — `generate_proposals` drains unaddressed failures into
   `self_improvement_proposals`. The patch is produced by `synthesize_patch`
   (a real optimizer path: reads the failure evidence and calls the configured
   model when `HSM_SI_LLM_PROPOSALS=1`) and falls back to a deterministic
   evidence-informed `proposal_template`. The failure evidence — previously
   discarded — now shapes both the patch and the rationale.
3. **Replay-gate** — `replay_proposal_core`: statistical recurrence check +
   trace-replay eval. High-impact surfaces (`system_policy`,
   `global_system_prompt`) and reasoning errors are hard-blocked. Proposals on
   the `compaction_guideline` surface dispatch through their deterministic
   marker-loss replay in the same governed transaction; the background cycle
   no longer excludes them.
4. **Apply (governed, default manual)** — authenticated manual application
   remains available. Autonomous application of replay-passed, low-impact
   proposals is default-off and requires
   `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY=1`. The historical
   `HSM_SELF_IMPROVEMENT_AUTO_APPLY=0` remains a global operator kill switch for
   both paths. High-impact surfaces still require an explicit human `force`.
   Compaction guidelines are never autonomous: their proposal has
   `auto_apply_eligible=false`, adoption requires explicit `force`, and apply
   materializes the typed rule rather than creating a generic prompt-skill row.
5. **Expose as evidence (default off)** —
   `append_learned_skills_section` can add currently applied skills to the
   worker context in `build_worker_context_prefix`
   ([http_worker.rs](../../src/company_os/http_worker.rs)), but only when
   `HSM_SELF_IMPROVEMENT_INJECT_LEARNED_EVIDENCE=1`. The bounded block declares
   `instruction_authority=none`, includes proposal/evidence/version provenance,
   and cannot override policy, holds, admission, receipts, or tool contracts.
   The former `HSM_SELF_IMPROVEMENT_INJECT_SKILLS` switch is retired and ignored;
   it cannot re-enable the old instruction-like rendering path.
6. **Measure + roll back + re-enqueue** — `effectiveness_sweep` measures matured
   applies (`check_effectiveness_core`); if a patch did not reduce its failure
   class (`score < HSM_SI_EFFECTIVENESS_MIN`, default 0.5, after
   `HSM_SI_EFFECTIVENESS_WINDOW_HOURS`, default 24), `rollback_ineffective_patch`
   marks the proposal `rolled_back`, **deletes its skill row** (so it stops being
   injected), and leaves a `system`-origin receipt. Because `generate_proposals`
   ignores `rejected`/`rolled_back` proposals, the failure is **re-opened for a
   fresh proposal** next cycle. The effectiveness score governs rollback of the
   applied artifact; it does not change task admission or Flywheel selector
   weights.

### Compaction-guideline process boundary

`hsm-eval --hsm-compaction-pairs-out <path>
--hsm-compaction-company-id <uuid>` is the production producer and ingest path.
After deterministic replay and governed apply, Company OS writes the active
rules for the configured company to the file named by
`HSM_LCM_GUIDELINE_SNAPSHOT_PATH`. The LCM host requires the matching
`HSM_LCM_GUIDELINE_COMPANY_ID` and verifies schema, tenant binding, canonical
ordering, rule validity, size, regular-file status, and SHA-256 before loading
the snapshot. Apply and ineffective-rule rollback both refresh it atomically.

## Tunables

| Env | Default | Effect |
|---|---|---|
| `HSM_SELF_IMPROVEMENT_AUTO_CYCLE` | on | master switch for generation, replay, and effectiveness measurement |
| `HSM_SI_CYCLE_LIMIT` | 10 | proposals generated/replayed (and, when opted in, applied) per company per tick |
| `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` | off | opt in to daemon application of eligible low-impact proposals |
| `HSM_SELF_IMPROVEMENT_AUTO_APPLY` | on | global operator kill switch; set `0` to refuse manual and autonomous application |
| `HSM_SI_LLM_PROPOSALS` | off | use the model to synthesize patches from evidence (vs template) |
| `HSM_SI_LLM_MODEL` | gpt-4o-mini | model for synthesis |
| `HSM_SELF_IMPROVEMENT_INJECT_LEARNED_EVIDENCE` | off | expose applied skills as bounded, explicitly non-authoritative evidence |
| `HSM_SELF_IMPROVEMENT_INJECT_SKILLS` | ignored (retired) | no effect; replaced by `HSM_SELF_IMPROVEMENT_INJECT_LEARNED_EVIDENCE` |
| `HSM_SI_INJECT_LIMIT` | 8 | max learned evidence items exposed per prompt |
| `HSM_SI_EFFECTIVENESS_MIN` | 0.5 | rollback threshold |
| `HSM_SI_EFFECTIVENESS_WINDOW_HOURS` | 24 | maturation window before measuring |

## Invariants

- Autonomous apply and learned-evidence injection are independently default-off.
- Auto-apply never touches high-impact surfaces — those keep the human gate.
- Learned evidence has no instruction, admission, selector, lease, or receipt authority.
- Calibration and effectiveness observations cannot mutate selector weights or
  canonical task admission.
- Every internal receipt this loop writes sets `origin='system'` explicitly
  (the table defaults to `external`; see [[ATG_TASK_GRAPH]]).
- Individual generate, replay, apply, and effectiveness operation errors are
  logged and skipped where their call sites handle them. Company enumeration
  and per-company proposal/ready-queue query failures propagate and fail the
  current cycle; the loop is not globally fail-soft.
