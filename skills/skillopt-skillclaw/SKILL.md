---
name: skillopt-skillclaw
description: >-
  Adapt Microsoft SkillOpt and AMAP-ML SkillClaw ideas to HSM-II: optimize
  natural-language SKILL.md artifacts from traces, use validation-gated bounded
  edits, capture real interaction evidence, and promote only through Company OS
  trace_skill_promotions. Use when evolving skills, closing trace-to-skill loops,
  running Reflex/RLM/gepa skill improvement, or converting agent traces into
  reusable skills.
license: MIT
compatibility: HSM-II Agent Skills, Company OS trace2skill/reflex queues, meta-harness, and skills catalog.
metadata:
  category: agent-platform
  tags: "skillopt,skillclaw,trace2skill,skill-evolution,reflex,validation-gate,company-os"
  related-skills: "company-os-closed-loops,context-engineering/harness-engineering,gepa-optimize-anything"
---

# SkillOpt + SkillClaw Adaptation

Use this when a trace, eval failure, or repeated workflow should become a better
skill document rather than a one-off fix.

## Core Contract

HSM-II treats the skill file as the trainable artifact:

- **Trainable state:** `SKILL.md` or a proposed `company_skills` body.
- **Rollout evidence:** `agent_run_traces`, task logs, eval packs, and tool-call telemetry.
- **Optimizer move:** bounded add/delete/replace edits to the skill body, never unbounded rewrites.
- **Validation gate:** held-out task/eval replay or targeted route/tool tests.
- **Promotion path:** `trace_skill_promotions` first; live `company_skills` only after verifier approval.

This borrows SkillOpt's validated text-space optimization and SkillClaw's
background experience capture, but keeps Company OS as the governance ledger.

## Procedure

1. Define the skill target:
   - Name the exact skill slug or new proposed slug.
   - State the operator/user behavior it should improve.
   - Keep the description trigger-specific; vague descriptions are a failed optimization.
2. Gather evidence:
   - Use failing traces, eval items, or repeated manual corrections.
   - Record tool errors, missing context, wrong selection, or bad finalization as structured evidence.
   - Prefer traces already stored in Company OS over pasted anecdotes.
3. Draft a bounded patch:
   - Add, delete, or replace one small section.
   - Preserve existing YAML frontmatter and compatibility notes.
   - Do not mix unrelated skill changes in the same proposal.
4. Validate before promotion:
   - Re-run the smallest eval, route test, or smoke that exercises the changed behavior.
   - If no automated test exists, create a focused replay prompt and capture expected tool/skill selection.
   - Reject patches that only sound better but have no verification evidence.
5. Promote through Company OS:
   - Insert or update a `trace_skill_promotions` proposal.
   - Attach evidence, verifier, source trace ID, and intended next-run effect.
   - Approve only after verifier notes and re-run evidence are present.

## HSM-II Mapping

| Upstream idea | HSM-II implementation |
| --- | --- |
| SkillOpt `best_skill.md` | Approved `company_skills` row or committed `skills/<slug>/SKILL.md` |
| SkillOpt rollout -> reflect -> aggregate -> select -> update -> evaluate | Trace/eval capture -> Reflex/RLM proposal -> bounded skill edit -> route/eval verification -> approval |
| SkillOpt held-out validation gate | Company OS eval pack, meta-harness candidate score, route test, or smoke proof |
| SkillClaw proxy session capture | `agent_run_traces`, `run_execution_events`, task trail, and tool telemetry |
| SkillClaw evolve server | Company OS background/reflex lane; never bypasses `trace_skill_promotions` |
| Collective skill library | `skills/`, `company_skills`, and shared memory with provenance |

## Promotion Checklist

- [ ] Proposed skill has a concrete trigger in YAML `description`.
- [ ] Evidence cites trace IDs, eval IDs, or task IDs.
- [ ] Patch is bounded and reviewable.
- [ ] Validation shows improvement or fixes the named failure.
- [ ] Proposal is inert until approved.
- [ ] Approval writes governance/memory provenance.

## Pitfalls

- Treating every trace as a skill; many failures are tool, data, or policy bugs.
- Accepting a skill because it is more verbose.
- Mutating live skills silently from background capture.
- Optimizing on train traces only; require a held-out or replay check.
- Creating overlapping skills with confusing descriptions.

## Verification

Minimum local proof for a skill evolution patch:

```bash
bash scripts/cargo-reliable.sh test trace_skill --lib
bash scripts/cargo-reliable.sh test -p hyper-stigmergy --test company_os_routes
```

When a concrete eval pack exists, also run the relevant `hsm_meta_harness` or
Company OS smoke and record mean score/finalize/tool-call deltas.
