# Improvement Episode contract

An Improvement Episode is the Company OS attribution envelope for one bounded
attempt to learn from a mature decision outcome. It preserves the distinction:

```text
outcome ≠ learning proposal ≠ evaluation ≠ promotion ≠ inheritance ≠ effectiveness
```

The episode reports evidence from existing authoritative ledgers. It does not
evaluate a candidate, promote a skill, modify runtime policy, or grant execution
authority.

## Version 1 scope

Version 1 deliberately covers the existing governed skill-improvement lane:

```text
Decision Episode mature outcome
  → Decision Episode learning proposal
  → self_improvement_proposals
  → si_eval_runs
  → trace_skill_promotions
  → company_observed_si_cycles
```

The learning proposal ID must be the canonical `self_improvement_proposals` ID.
This keeps Improvement Episodes as cross-ledger attribution rather than creating
a second proposal or promotion mechanism. Policy, model-weight, evaluator, and
harness successors need source-specific canonical binding contracts before they
can join this interface.

## Root contract

The immutable root seals:

- company and Improvement Episode identity;
- the exact Decision Episode;
- one named mature outcome observation and its event hash;
- one later `learning_proposed` event and its event hash;
- the matching canonical self-improvement proposal;
- protected evaluator reference, version, and content digest;
- maximum trials and spend;
- the admitted actor and opening time.

PostgreSQL resolves and copies the decision event documents. Callers cannot
substitute outcome or learning content while retaining a source identifier.

## Evidence stages

### Evaluation binding

The caller supplies only an `si_eval_runs.id`. PostgreSQL requires that the run
belongs to the episode's learning proposal and derives the complete source
document and digest. Failed and inconclusive evaluations remain useful evidence;
they cannot support a promotion binding.

### Promotion binding

The caller supplies only a `trace_skill_promotions.id`. PostgreSQL requires:

- a previously bound passing evaluation;
- the same self-improvement proposal;
- `status = promoted`;
- a canonical promoted skill ID.

Binding that row records what another module promoted. It does not perform the
promotion.

### Successor binding

The caller supplies only a `company_observed_si_cycles.id`. PostgreSQL requires
that its proposal, evaluation, promotion, and promoted skill match the already
bound episode evidence. The observed-cycle finalizer remains responsible for
proving exposure and mature effectiveness.

`learning_loop_closed` therefore means that canonical observed-successor evidence
is linked. It does not claim general causality, transfer to other task
distributions, or recursive meta-improvement.

## HTTP interface

```text
GET  /api/company/companies/:company_id/improvement-episodes
POST /api/company/companies/:company_id/improvement-episodes
GET  /api/company/companies/:company_id/improvement-episodes/:episode_id
POST /api/company/companies/:company_id/improvement-episodes/:episode_id/evaluations
POST /api/company/companies/:company_id/improvement-episodes/:episode_id/promotions
POST /api/company/companies/:company_id/improvement-episodes/:episode_id/successors
```

Mutation routes require the normal Company OS admission, company binding,
task-scope authority lock and revalidation, idempotency key, and governance
receipt. Read routes require a company-scoped read principal.

The story projection always reports `has_promotion_authority: false`.

## Qualified consumption by later decisions

A completed Improvement Episode does not silently change future behavior. The
decision-learning consumer exposes it only when the bound evaluation passed,
the evaluation attestor and canonical promotion verifier are independent of
the episode opener, the promotion snapshot is `promoted`, and the successor
cycle names the exact evaluation, promotion, and promoted skill.

```text
GET /api/company/companies/:company_id/decision-learnings/qualified
```

The feed supplies the proposed `target_policy_ref`, hypothesis, change summary,
canonical evidence identities, and the source learning-document digest. It is
read-only and reports no policy, promotion, resolution, or execution authority.
Actual use is explicit on a later recommendation command and is preserved in
`company_decision_learning_influences`.

## Persistence and security

The root and three binding tables are append-only, tenant-scoped with forced
row-level security, and linked through composite company identities. Canonical
validation functions run as invokers with a fixed `pg_catalog, public` search
path. Source documents receive SHA-256 content identities after database-owned
resolution.

## Relation to recursive self-improvement

The Improvement Episode is the evidence carrier for an improvement loop, not a
claim of recursive self-improvement. It establishes which state was evaluated,
promoted, inherited, and observed. Demonstrating that the inherited change makes
future improvement itself more reliable or efficient requires repeated episodes,
fresh tasks, comparable evaluators, complete resource accounting, and protected
long-horizon evaluation.
