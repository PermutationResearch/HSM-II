# Trace-To-Skill Promotion Contract

The governed path is:

```text
trace -> inert proposal -> verification -> separate review -> explicit activation
      -> signature trust -> worker retrieval -> observed rollout -> manual rollback
```

[Decision-trace curation](DECISION_TRACE_CURATION.md) precedes promotion when an
operator interprets a canonical decision episode. Exceptions stay context;
reusable decisions become evaluation cases; system-change curations require
separate human review before an explicit handoff to proposed learning. That
handoff does not satisfy or replace the verification and activation gates below.

## Runtime path and authority

The existing proposal and exact rerun routes remain unchanged. `POST
.../trace-skill-promotions/{id}/verify` validates the exact successful rerun,
three successful distinct-task observations, attributable regression evaluation,
and proposer/verifier separation. Approval records `status=verified`; **it
creates neither a catalog skill nor recalled memory**. Rejection is terminal.
Verified candidate content and cited evaluation are immutable; changes require a
successor proposal.

`POST .../{id}/review` requires an authenticated owner/admin or delegated human
approver distinct from the proposer and verifier. Supply
`expected_skill_content_digest`, `expected_generation`, and a nonempty `reason`.
Review remains inert.

`POST .../{id}/activate` requires a fourth distinct authenticated human identity
and revalidates all verification evidence. Its request includes:

- `expected_skill_content_digest` and `expected_generation`;
- the exact verified `regression_eval_run_id`;
- distinct `held_out_eval_run_id` and `canary_eval_run_id`;
- a nonempty `rollback_reason` describing the manual retirement plan.

Both release evaluations must be passing server-recorded runs for this company,
skill slug, exact body digest, attributed scorer and **current** company dataset.
Their summaries must explicitly classify `promotion_domain=trace_skill`,
`evaluation_kind=held_out|bounded_canary`, `candidate_digest`, and
`baseline_digest=absent`. A dataset hash alone does not prove held-out evaluation.
Canary summaries additionally require `bounded=true`, `rollback_ready=true`,
`rollback_target_digest=absent`, and `max_runs` from 1 to 100 bounding the observed
sample count. This lane deliberately refuses an existing skill slug rather than
silently replacing its baseline. Evaluation classification is persisted evidence;
these fields do not create provider execution proof or independent signatures.

Activation creates the immutable promoted catalog contract and increments its
activation generation. It preserves the original verifier identity/time and
records reviewer, activator, evaluation references, rollout plan and catalog
content digest separately. The catalog item is **reviewed**, not automatically
trusted: existing detached-signature verification is still required before
runtime selection. Tool admission and permissions remain authoritative.

Optional generated memory still uses canonical `RequireReview` admission. A
quarantine/refusal does not bypass memory review or partially activate the skill.
A merged/shared memory cannot become rollback-owned memory. Newly admitted
memory receives the exact `trace-skill-promotion://{id}` source URI.

`POST .../{id}/monitor` accepts the expected digest/generation and 1–100 distinct
`trace_ids`. It reads outcomes from company-scoped traces observing the exact
skill slug/body after activation; caller-supplied metrics are not accepted.
Observations are retained with a governance event. An error observation **never
automatically changes active behavior**.

`POST .../{id}/rollback` requires an authenticated human approver, exact
candidate/generation and a reason. It locks and retires only the bound catalog
skill, disables enablement, and preserves its history. Optional memory must
still match the exact company/id/source URI/title/body; only an unverified owned
projection can expire. Later verified or changed memory blocks the entire
rollback and requires the canonical separately reviewed withdrawal path.
Neither stale generations nor foreign-tenant substitutions can retire a skill.

All transition refusals retain reason-coded governance receipts. Historical
promoted rows are not retroactively assigned invented verifier identities or
rollout observations.

## Routes

Under `/api/company/companies/{company_id}`:

- `GET /trace-skill-promotions` and `/trace-skill-promotions/reflex-queue`;
- `POST /traces/{trace_id}/skill-proposals`;
- `POST /trace-skill-promotions/{id}/re-run`, `/verify`, `/review`, `/activate`,
  `/monitor`, and `/rollback`.

The legacy direct `/skills/proposals/promote` endpoint remains fail-closed. The
console Verify candidate action performs only verification and labels it inert.

## Reflex loop (failure path)

When `HSM_TRACE2SKILL_REFLEX=1` (default on), failed execute-worker traces auto-propose patches:

1. Trace flush stores `skill_snapshot_slug`, `skill_snapshot_body_hash`, and `error_taxonomy` on `agent_run_traces`.
2. `trace2skill_bridge` creates a **proposed** row with `source_outcome != success` and structured taxonomy (missing_script, missing_file, stale_endpoint, shell_nonzero_exit, …).
3. Operator **re-runs** the task: `POST .../trace-skill-promotions/{id}/re-run` with `{ "task_id": "..." }`.
4. When the re-run trace flushes, `re_run_outcome` is set on the promotion.
5. **Approve** always requires an exact successful re-run, three matching
   successful traces from distinct tasks, and `regression_eval_run_id` pinned
   to the exact skill body, scorer, and dataset revisions. The legacy
   `require_re_run_success` flag cannot disable the gate.

Console: `/workspace/quality/reflex` (Reflex queue panel).

## SkillOpt / SkillClaw adaptation

HSM-II uses the same core idea as SkillOpt and SkillClaw, but routes it through
Company OS governance:

- **SkillOpt-style artifact:** the trainable state is a compact `SKILL.md` /
  `company_skills` document, not model weights.
- **SkillOpt-style update:** proposals should be bounded add/delete/replace
  edits derived from scored traces, rejected-edit history, and validation
  evidence.
- **SkillClaw-style capture:** real interaction traces feed the proposal lane,
  but background capture never mutates live skills directly.
- **Company OS gate:** every evolved skill must remain inert in
  `trace_skill_promotions` until verification, separate review, explicit activation, and re-run/eval evidence.

Local playbook: `skills/skillopt-skillclaw/SKILL.md`.
