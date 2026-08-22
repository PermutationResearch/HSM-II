# Flywheel Anti-Lock-In Contract

Status: canonical safety target for `hsm-agent-flywheel-operator-rollout-bat.1`.

Company OS is a system-dynamics controller. Models, selectors, memories, skills,
operators, and the ledger are all inside the feedback system. A deterministic
recommendation can therefore shape future evidence even when it has no direct
mutation authority. Calling a score `advisory` is necessary, but not sufficient.

## Current causal map

| Link | Current status | Authority |
|---|---|---|
| Task dependencies → ready frontier | Enforced transactionally | Primary Postgres task ledger |
| Latest exact Beads claim settlement → execution | Enforced transactionally | Primary Postgres outbox observation + receipt |
| Declared task skill refs + declared agent capabilities → selector score/filter | Implemented | Advisory only |
| Selector decision → guided claim preparation | Implemented, but coupled | Prepares an intent; never grants execution |
| Outcome → calibration | Implemented | Read-only shadow observation |
| Trace → skill proposal → promotion | Implemented with promotion gates | Proposal is inert until governed promotion |
| Promoted skill → selector weights/capabilities | **Not connected** | Must remain absent without a separately approved policy |
| Learned self-improvement rule → worker prompt | Opt-in only | Advisory evidence; instruction authority is `none` |
| Operator hold → transactional admission | Required invariant | Primary Postgres override ledger |
| External close settlement → every terminal task writer | Open blocking follow-up | Must land before end-to-end settlement is called closed |
| `company_os.control.v2` → live routes | Pre-live contract | Must not be described as the live boundary yet |

The historical root CASS/personal-agent loop is not the canonical Flywheel. It
does contain a reinforcing top-k/centrality/confidence loop and remains a Gate
6/7 migration-only surface. Canonical crates must not import it, and remaining
composition edges are shrink-only.

## Constitutional separation

Authority and advice are different data planes:

1. The primary database computes legal state transitions from tasks,
   dependencies, human gates, holds, leases, budgets, policy, and settled
   receipts.
2. Selectors, skills, memory, calibration, replicas, dashboards, and
   counterfactual models may explain or rank already-eligible choices.
3. Advice cannot mint an action offer, acquire a lease, prepare an external
   mutation, change a task, lower a human gate, or change selector weights.
4. A server-issued offer is necessary but insufficient: execution rechecks
   current primary-database truth transactionally.
5. Missing, stale, censored, and reconciliation-required evidence stays
   explicit. It is never converted into success.

Read replicas may serve dashboards and bounded analytical projections. They do
not serve admission, claim, lease, hold, receipt, completion, or offer-consume
decisions.

## Scaling without changing the dynamics

Performance work must preserve the causal boundary instead of quietly making a
stale projection authoritative:

- Measure the ready-frontier, admission, reference-count, selector, and memory
  queries with `pg_stat_statements`/`auto_explain` before changing indexes,
  memory settings, or partition layouts.
- Connection pooling may absorb agent connection bursts, but every governed
  transition remains one primary-database transaction. Pooling cannot split a
  task lock, mutation, and receipt across sessions.
- Company/time partitioning is an operational optimization only if tenant
  pruning, composite foreign keys, append-only evidence, and task lock order
  remain intact.
- Replicas may serve memory retrieval, selector projections, dashboards, and
  historical dynamics windows when their lag is explicit. The current ready
  frontier, read-after-write traffic, and every legal-action decision stay on
  the primary.

The rollout order is evidence first, then query/index tuning and pooling, then
partitioning and replicas. No capacity optimization is allowed to bypass the
ledger or turn advisory latency into execution authority.

## Stocks, flows, and measurements

The operator surface tracks the system as stocks and rates, not as a single
accuracy number.

Stocks:

- eligible and unselected work;
- active, held, unsettled, completed, and reopened work;
- pending, promoted, rejected, rolled-back, and model-visible skills;
- memory volume by provenance and age;
- observed, missing, censored, and negative outcomes.

Flows:

- ready-frontier arrival and selection rates;
- admission, claim, completion, reopen, and reconciliation throughput;
- skill proposal, promotion, exposure, and rollback rates;
- memory ingest/expiry and spend rates.

Anti-lock-in measures are tenant-scoped and reported over bounded 7- and
30-day windows:

- complete candidate-slate exposure coverage, including unselected candidates;
- Shannon entropy and Herfindahl-Hirschman Index (HHI);
- top-agent and repeated agent-task-pair share over normalized,
  case-insensitive agent keys;
- top required-skill selected-slate share (the denominator is selected decision
  slates, not total skill mentions);
- selected-versus-runner-up score gaps;
- ready-frontier age and hard-task starvation hazard;
- stale evidence and missing/censored outcome rates;
- shadow top-versus-selected score regret, labelled as an estimate rather than
  an observed counterfactual.

These measures raise questions; they do not automatically change weights,
ordering, admission, or exploration.

Observed outcomes are attributed only through an applied
selection-decision → claim-handoff → exact bead/task → completion-run chain.
Applied-claim intervals for the same task do not overlap, so one completion
cannot satisfy multiple decisions. The current claim-intent schema deliberately
does not carry a `run_id`; consequently this is the strongest exact join
available today. A future causal claim-to-run foreign key would remove the
remaining timestamp-boundary ambiguity, but requires a separately governed
schema/runtime change rather than an analytical guess.

## Model-facing freedom

Frontier models should receive a bounded set of genuinely distinct eligible
alternatives with provenance, freshness, omissions, uncertainty, holds, and
legal actions. The model may choose, decline, defer, request context, challenge
the plan, or request a human. It never claims identity or authority.

Showing only the deterministic top item creates a groove of habit even if the
underlying score is explainable. The canonical model contract therefore treats
ranking as an optional lens over an authoritative eligible frontier, not as the
definition of eligibility.

## Change gates

Exploration remains disabled. Enabling it, connecting promoted skills to
capability declarations or selector scores, or allowing calibration to change
weights requires all of:

1. a versioned runtime-expansion or policy Bead;
2. complete exposure/propensity evidence and a preregistered held-out test;
3. a bounded reversible rollout with concentration/starvation limits;
4. an operator approval and kill switch;
5. proof that the change cannot affect transactional authority;
6. rollback and post-rollout receipt evidence.

Until those gates pass, `explorationEnabled=false`,
`changesSelectorScore=false`, and `changesAdmission=false` are safety
properties, not missing features.

## Sealed exploration evidence

Every newly recorded selector decision now seals an immutable exploration
evidence envelope in the same tenant transaction as its selection slate. The
envelope records:

- the exact eligible candidate total and either the complete bounded slate or
  the explicit `top_k_score_desc_task_id_asc` truncation rule;
- versioned, canonical candidate feature payloads with explicit omissions and
  SHA-256 verification; the database also compares the complete feature object
  to the immutable slate candidate rather than accepting a self-consistent
  hash alone;
- the policy snapshot/version/hash, task-UUID action identity version,
  selected context digest, decision and expiry times, assignment mode, RNG
  state, and operator response;
- one fixed-precision propensity for every returned action, with a normalized
  sum and nonzero selected support enforced again by the database.

Exploration is still disabled. The live assignment is therefore an explicit
`deterministic_shadow` fallback with propensity 1 for the selected task and 0
for every other returned candidate, no RNG seed or draw, and operator response
`not_requested_shadow_only`. Malformed probabilities, cross-tenant policies,
expired policies, identity/schema drift, unverifiable hashes, or missing policy
input resolve to that same deterministic shadow mode. They never suppress the
underlying selector decision or acquire authority.

`sha256-counter-v1` is reproducible rather than a label-only RNG claim. Its
SHA-256 input binds the lowercase 256-bit seed to company UUID, selected task
UUID, ordered task-UUID slate, immutable selection context digest, and policy
hash. The first 56 digest bits are scaled with integer-floor arithmetic to one
canonical 18-place draw. Rust and PostgreSQL independently recompute that draw,
and the chosen task must own the draw's cumulative propensity bucket. Any
uppercase/noncanonical seed, changed binding input, contradictory draw, or
assignment mismatch falls back before randomized evidence is accepted.

The exploration evidence tables are append-only and protected by tenant RLS.
The runtime may insert but not update or delete them. The learner principal may
select only inside its signed tenant transaction and has no insert, update, or
delete privilege. These receipts remain incapable of changing selector score,
admission, claims, leases, tasks, budgets, tools, skills, or promotion. A later
operator-approved canary must use the same evidence boundary rather than
introducing a second exploration ledger.

Every sealing trigger reads explicitly from `public` under a fixed search
path. A runtime session's `pg_temp` relations therefore cannot hide a sealed
slate, fabricate candidate completeness, or substitute propensity evidence.
