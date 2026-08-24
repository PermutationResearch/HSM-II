# Trace-To-Skill Promotion Contract

This is the live Company OS bridge for:

```text
task trace -> skill proposal -> verifier -> company skill/memory promotion -> worker retrieval
```

## Runtime path

1. `agent_run_traces` records the evidence from a task or chat run.
2. `POST /api/company/companies/{company_id}/traces/{trace_id}/skill-proposals` records a proposed skill and optional memory row.
3. The proposal is inert while `trace_skill_promotions.status = proposed`.
4. A verifier calls `POST /api/company/companies/{company_id}/trace-skill-promotions/{promotion_id}/verify`.
5. On `decision = approve`, Company OS upserts `company_skills` with `source = trace2skill` and optionally writes shared `company_memory_entries`.

The legacy `POST /api/company/companies/{company_id}/skills/proposals/promote`
compatibility endpoint is fail-closed. Task snapshots and caller-supplied skill
content cannot directly activate a skill; they must enter this inert proposal,
exact re-run, attributable eval, and independent-verifier lane.
6. Worker context already reads `company_skills`, so the promoted skill appears in the next worker prompt.

## Safety gates

- A trace must belong to the same company.
- A proposed skill does not change worker behavior.
- Approval writes governance event `trace_skill_promoted`.
- Rejection writes governance event `trace_skill_rejected`.
- Promotion preserves `trace_id` through `trace2skill://{trace_id}` in `company_skills.skill_path`.

## Current implementation

Schema:

- `trace_skill_promotions`

Routes:

- `GET /api/company/companies/{company_id}/trace-skill-promotions`
- `POST /api/company/companies/{company_id}/traces/{trace_id}/skill-proposals`
- `POST /api/company/companies/{company_id}/trace-skill-promotions/{promotion_id}/verify`

This closes the first production loop. The offline CASS/dream/trace2skill generators should now target this proposal endpoint instead of writing artifacts that humans must remember to inspect.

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
  `trace_skill_promotions` until verifier approval and re-run/eval evidence.

Local playbook: `skills/skillopt-skillclaw/SKILL.md`.
