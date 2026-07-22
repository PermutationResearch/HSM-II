# Self-improvement: the closed continuous-learning loop

This is the "Compound" arm of the Four-C's thesis — the hill-climbing machine.
It runs on the automation timer (no human POST required) and closes every arrow
that used to terminate in a dashboard or a table nobody read.

## What it optimizes (and what it does NOT)

It synthesizes **prompts, tool descriptions, and skills** from real failures and
injects them back into the agent's context. **It does not train or fine-tune
model weights** — there is no weight-training path in this repo. "Learning" here
means optimizing the scaffolding around frozen models: the prompt/skill/tool
context, plus model/routing choices. That is the honest and correct framing.

## The loop (all automatic)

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
   `global_system_prompt`) and reasoning errors are hard-blocked.
4. **Apply (auto-eligible, low-impact only)** — `apply_proposal_core` under the
   synthetic verifier `self_improvement_daemon` (distinct from the origin agent,
   satisfying separation-of-duties). Writes a `self_improvement_skills` row and a
   memory row, and auto-promotes to git canonical via `try_compound_to_git`.
   High-impact surfaces still require an explicit human `force`.
5. **Consume at runtime** — `append_learned_skills_section` injects the
   currently-applied skills into the worker prompt in
   `build_worker_context_prefix`
   ([http_worker.rs](../../src/company_os/http_worker.rs)). **This is why an
   applied fix changes the next run's behavior** — previously the skill table was
   write-only. `HSM_SELF_IMPROVEMENT_INJECT_SKILLS=0` disables.
6. **Measure + roll back + re-enqueue** — `effectiveness_sweep` measures matured
   applies (`check_effectiveness_core`); if a patch did not reduce its failure
   class (`score < HSM_SI_EFFECTIVENESS_MIN`, default 0.5, after
   `HSM_SI_EFFECTIVENESS_WINDOW_HOURS`, default 24), `rollback_ineffective_patch`
   marks the proposal `rolled_back`, **deletes its skill row** (so it stops being
   injected), and leaves a `system`-origin receipt. Because `generate_proposals`
   ignores `rejected`/`rolled_back` proposals, the failure is **re-opened for a
   fresh proposal** next cycle. The effectiveness score is now a control signal,
   not a terminal report.

## Tunables

| Env | Default | Effect |
|---|---|---|
| `HSM_SELF_IMPROVEMENT_AUTO_CYCLE` | on | master switch for the timer loop |
| `HSM_SI_CYCLE_LIMIT` | 10 | proposals generated/replayed/applied per company per tick |
| `HSM_SI_LLM_PROPOSALS` | off | use the model to synthesize patches from evidence (vs template) |
| `HSM_SI_LLM_MODEL` | gpt-4o-mini | model for synthesis |
| `HSM_SELF_IMPROVEMENT_INJECT_SKILLS` | on | inject applied skills into worker prompts |
| `HSM_SI_INJECT_LIMIT` | 8 | max skills injected per prompt |
| `HSM_SI_EFFECTIVENESS_MIN` | 0.5 | rollback threshold |
| `HSM_SI_EFFECTIVENESS_WINDOW_HOURS` | 24 | maturation window before measuring |

## Invariants

- Auto-apply never touches high-impact surfaces — those keep the human gate.
- Every internal receipt this loop writes sets `origin='system'` explicitly
  (the table defaults to `external`; see [[ATG_TASK_GRAPH]]).
- The loop is fail-soft: per-company / per-proposal errors are logged and
  skipped; one bad company never stalls the tick.
