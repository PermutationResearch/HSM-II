# Decision engine: governed decision intelligence

Company OS is the substrate a decision engine runs inside, not the engine.
This document records what the `company_decision_solve` seam provides, which
decision problems have a real engine behind them, and how the remaining
catalog problems attach without a second governance model.

## Catalog entry (use this wording)

> **Decision-intelligence engines** — hostable as governed adapters through
> `company_decision_solve`: caller inputs recorded as assumptions, deterministic
> uncertainty sampling, every candidate evaluated, proposed actions tagged with
> the approval action type they need (`spend`), replayable `input_digest`.
> Shipped engines: inventory / service-level policy (#1) and rolling-horizon
> re-optimization with forecast calibration (#18). The other sixteen catalog
> problems have no engine yet; they attach by adding a `ProblemKind`.

## What the seam guarantees

| Property | Mechanism |
|---|---|
| Assumptions are visible | Every caller field is echoed in `proof.assumptions` with `source: caller_assumption`; the rolling loop marks fields it updated as `caller_assumption_updated_by_observations`. The engine never reads company data itself. |
| Replayable | `proof.input_digest` is SHA-256 over canonical JSON of the problem; identical inputs produce an identical proof (sampling is SplitMix64 seeded from the digest, or stratified inverse-CDF). |
| Reviewable | `proof.candidates` lists every policy evaluated, not only the winner; `proof.sensitivity` re-scores the chosen policy at ±10 % demand; `proof.decision.flags` names `capacity_bound` / `target_service_level_unmet`. |
| Proposes, never executes | `proof.proposed_actions[*].executed` is always `false`; each carries `approval_action_type` (`spend` for purchase orders) so the run raises the matching approval request instead of acting. |
| Read-only tool | `company_decision_solve` is classified `read_only` in `src/tools/mod.rs`; it needs no mutation scope and writes nothing. The run's tool-call receipt is the record. |

## Engines

### `inventory_policy` — demand, inventory and service-level (#1)

Input: per-period demand model (`normal`, `log_normal`, or `empirical`
samples), lead time, review period, unit cost, holding and shortage cost per
unit, optional `target_service_level`, on-hand / on-order, optional
`capacity_max_units`.

Method: order-up-to (base-stock) level over the protection interval
(lead time + review period). Demand over the interval is sampled
deterministically; candidates on a service-level grid plus the critical
fractile `p/(p+h)` are scored by sample average for expected holding units,
expected shortage units, cycle service level, fill rate, and cost. The
lowest-cost candidate wins, or the cheapest meeting the target when one is set.

Output decision: `order_up_to`, `order_quantity_now`, service level, fill
rate, expected cost, `working_capital_at_policy`, and one proposed
`purchase_order` when the inventory position is below the policy.

Verified: `crates/company-os-decision-engine` tests pin the normal quantile,
check the chosen level against the analytic newsvendor solution, and cover
target override, capacity cap, determinism, log-normal and empirical models.

### `rolling_horizon` — autonomous re-optimization (#18)

`start` makes the first decision and places the order in a pipeline. Each
`observe(realized_demand)` scores the forecast the last decision rested on
(mean, p10, p90), advances arrivals and consumption, records shortage, updates
the demand model (exponential smoothing for parametric models; window append
for empirical), re-solves, and returns the next proof with `calibration`:
observation count, mean absolute percentage error, bias, and 80 % interval
coverage. The state is a JSON value (`company_os.decision_rolling_state.v1`)
the caller carries between calls; it round-trips and replays identically.

Calibration is the evidence a reviewer uses to decide whether the loop should
keep being trusted; a persistently positive bias or low coverage is the signal
to stop auto-proposing and escalate.

## Not shipped

Production planning and scheduling, procurement and supplier mix,
multi-echelon network flows, maintenance policy, workforce allocation,
portfolio and capex prioritization, experiment selection, order allocation,
working-capital coordination, pricing and promotion, clinical and energy
dispatch, and investment sizing have no engine. Each needs its own model and
usually a solver; they attach by adding a module and `ProblemKind` to
`crates/company-os-decision-engine` so the proof shape, digest, and
proposed-action contract stay the same.

## Adding a problem

1. Add a module with a `Problem` type (`deny_unknown_fields`, a `validate`),
   a deterministic sampler seeded from `input_digest`, and a `solve` that
   fills `DecisionProof` — every candidate, flags, sensitivity, proposed
   actions with an approval action type.
2. Add the `ProblemKind` variant and a branch in
   `src/tools/decision_engine_tools.rs`.
3. Prove at least one analytic case and a determinism case in the crate.
