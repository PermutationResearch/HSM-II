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
   (an optional free-text optimizer path: reads the failure evidence and calls
   the configured model when `HSM_SI_LLM_PROPOSALS=1`) or by the deterministic
   finite-language template selector described below. The failure evidence —
   previously discarded — shapes the patch rationale.
3. **Replay-gate** — `replay_proposal_core`: statistical recurrence check +
   stored-trace invariant evaluation. The persisted stage name remains
   `trace_replay` for compatibility, but the current evaluator does **not**
   execute the candidate patch against the task. It proves that frozen target
   traces and configured checks are present and compatible; it is not
   counterfactual evidence that the patch caused an improvement. High-impact
   surfaces (`system_policy`,
   `global_system_prompt`) and reasoning errors are hard-blocked. Proposals on
   the `compaction_guideline` surface dispatch through their deterministic
   marker-loss replay in the same governed transaction; the background cycle
   no longer excludes them.
4. **Apply (governed, human only)** — application happens solely through the
   authenticated `POST …/self-improvement/proposals/:id/apply` route, where the
   verifier is a real principal distinct from the proposer. The background
   cycle never applies: for every replay-passed, eligible proposal it raises a
   pending `company_approval_requests` doorbell
   (`action_type='self_improvement_apply'`, 7-day expiry) so operators see what
   is waiting. `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` is retired and ignored
   (it is logged once as such); the 2026-08 ledger showed it applying
   `skill_markdown` patches with no human in the chain. The historical
   `HSM_SELF_IMPROVEMENT_AUTO_APPLY=0` remains the global operator kill switch.
   High-impact surfaces still require an explicit human `force`.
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

## The quality ratchet (why the loop cannot settle at a level nobody chose)

Every gate above compares the system against its own recent self: the
incumbent model's latest score, the failure count in the week before a patch,
a baseline the proposer nominated. Each comparison is individually defensible,
and their composition drifts downward without any single step ever failing —
because the standard is a function of already-degraded performance. The gates
cannot detect that; they are the mechanism.

`company_quality_ratchet` (migration `20260806150000`, module
`src/company_os/quality_ratchet.rs`) supplies the missing absolute term: the
best level ever **demonstrated**, per company and metric. Gates spend their
tolerance against that fixed high-water mark instead of against the previous
step, so an allowance of 0.05 means "0.05 off the best we have ever been", not
"0.05 per swap, forever".

- **Monotonic by construction.** `observe` has no downward path. A worse
  measurement is `Held`, not a new standard.
- **Lowering is a human act.** `direction = 'release'` requires a non-automated
  actor and a stated reason, enforced by a database trigger rather than by the
  handlers — the writer being guarded against is this loop. The operator path
  is `POST /api/company/companies/:id/quality-ratchet/release`, which binds the
  admitted principal as the actor (never a body field).
- **Bounds are instrument-scoped.** Eval-derived metrics pin to
  `company_eval_dataset_content_hash`; failure-class counts and improvement-run
  metrics pin to an instrument-independent sentinel, because no eval pack
  measures them. Editing the packs therefore cannot retire a bound the packs
  were never the instrument for.
- **Editing the packs is an event.** Any change to a company's pack content
  writes `company_eval_instrument_log` plus a `warn` governance receipt naming
  every bound the change left unverified. "Make the test easier" is still
  possible; it is no longer quiet.

Two measurement fixes came with it, and both changed real numbers:

- **Effectiveness windows are now commensurate.** `pre_failure_count` is a
  7-day count and `post` was counted from the apply forward — about 24 hours
  under the default maturation window. Dividing one by the other credited every
  patch with the ~7x ratio: a patch that changed nothing scored ~0.857 and
  cleared the 0.5 rollback bar comfortably. `post` is now scaled to the
  baseline's window before the score is computed; the raw count is preserved in
  `evidence.measurement.post_raw_count`.
- **Kill criteria bind.** They were evaluated only by `scripts/eval_scheduler.sh`,
  which logged a warning and continued, and no gate read the `firing` column.
  They are now evaluated on the automation tick and block model adoption.

A patch that clears the relative bar while its failure class is still worse
than the class's demonstrated floor is **kept** — rolling back a partial
improvement leaves the class worse still — but it writes a
`failure_class_above_demonstrated_floor` receipt, so it reads as unfinished
work rather than as a success.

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
| `HSM_QUALITY_RATCHET_TOLERANCE` | 0.05 | slack a gate allows against the demonstrated high-water mark |
| `HSM_SELF_IMPROVEMENT_AUTO_CYCLE` | on | master switch for generation, replay, and effectiveness measurement |
| `HSM_SI_CYCLE_LIMIT` | 10 | proposals generated/replayed (and doorbells raised) per company per tick |
| `HSM_SELF_IMPROVEMENT_RAISE_APPROVALS` | on | raise a pending approval doorbell per replay-passed proposal; the daemon never applies |
| `HSM_SELF_IMPROVEMENT_AUTONOMOUS_APPLY` | retired | ignored with a one-time warning; unattended application no longer exists |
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
- No automated actor can lower a quality bound. The only downward path is an
  attributed human release with a reason, and the bound history is append-only,
  so the record of how the standard moved cannot be rewritten.
- A quality bound is never compared across instruments. When the instrument
  changes, the previous bound stops being enforceable and the carried claim is
  reported as unverified — absence of comparable evidence, not absence of a
  standard.
- Individual generate, replay, apply, and effectiveness operation errors are
  logged and skipped where their call sites handle them. Company enumeration
  and per-company proposal/ready-queue query failures propagate and fail the
  current cycle; the loop is not globally fail-soft.

## Weakest-valid template selection

The default deterministic template path implements the selection rule from
[Bennett, "The Optimal Choice of Hypothesis Is the Weakest, Not the Shortest"](https://arxiv.org/abs/2301.12987)
inside a small, explicitly enumerated guardrail language:

1. A statement is represented by a set of atoms.
2. Its extension is derived mechanically as every statement in the finite
   language that contains those atoms.
3. A candidate is valid only when its extension, restricted to the observed
   task situations, equals the task's correct decisions.
4. Among valid candidates, the selector chooses the one with maximum extension
   cardinality. Prompt bytes, token count, and atom count are diagnostics only
   and never determine the choice.

The selected proposal persists a `hypothesis_selection` receipt containing the
language version, candidate validity, extension cardinalities, maximizers, and
authority boundary. The receipt explicitly limits the claim to the curated
finite language. It makes no theorem-level generalization claim because Company
OS has not established Bennett's uniform distribution over the full
finite-vocabulary task space or the paper's child/parent setup. The receipt's
`validated_parent_task_prior` and `uniform_parent_task_distribution_assumed`
wording is conservative engineering shorthand, not the paper's terminology:
the paper assumes uniformity over all tasks and then conditions on parenthood;
it does not posit a separate uniform parent-task distribution. See the
[primary-source audit](../research/2026-08-29-bennett-weakest-hypothesis-source-review.md).

Free-text optimizer output has no server-enumerated language, so its extension
cannot be computed honestly. Such proposals persist `status=not_computed` and
make no weakness or generalization claim. They still pass through the normal
replay, approval, effectiveness, and rollback controls.

### Rule retirement after feedback

Feedback changes the candidate set before the deterministic selector runs; it
does not change Bennett's maximum-extension selection rule. For each failure
class, `load_prior_attempts` reconstructs recent rejected or rolled-back rules,
and `PriorAttempt::refutes_rule` decides which of them are excluded. A measured
ineffectiveness rollback retires its rule. The implementation also retires
rules rejected as `hard_blocked` or `malformed_patch`, while
`not_yet_evidenced`, legacy unclassified rejections, and replay rejections do
not retire one.

This is an operational retirement policy, not a result derived from Bennett and
not always an empirical falsification: a hard block can express a governance
boundary rather than evidence that the rule is false. Candidate-elimination or
version-space narrowing is therefore a useful analogy only when the retiring
outcome genuinely bears on the rule.

The curated language has two valid models per failure class. In the current
eight-statement language, `necessary_invariant` has extension cardinality 5 and
`observed_mode_only` has cardinality 3. With no retirement the selector chooses
the former. Retiring it filters that candidate before selection, so the latter
becomes the remaining maximum-extension model. Retiring both yields no
deterministic template; the caller writes a
`self_improvement_ladder_exhausted` governance event, keyed to the language
version, and parks that failure event until the language changes. The receipt
says a human must decide whether scaffolding can address the failure, but it is
currently a queryable warning and parking mechanism rather than a notification
or assigned human-review workflow.

Two scope limits matter. Rule identity is exact normalized string equality, so
semantic paraphrases are not server-deduplicated. Also, proposal generation
loads only the eight most recent prior attempts for both prompt context and the
exclusion set; after enough later attempts, an older retired rule can leave the
active set and become selectable again. The optional optimizer's explicit
`{"action":"no_action"}` branch also skips proposal creation without writing
the deterministic ladder-exhaustion receipt, so that failure remains eligible
on a later cycle. Until those paths gain durable terminal state, the code does
not implement a monotone, exhaustive version space or a uniform human-escalation
terminus.

This selector ranks proposals; it does not grant instruction, application,
admission, or promotion authority. A real candidate-effect gate still requires
a canonical shadow re-execution that injects the exact candidate and compares
it with a bound baseline. The historical `trace_replay` stage does not yet do
that and must not be cited as such.
