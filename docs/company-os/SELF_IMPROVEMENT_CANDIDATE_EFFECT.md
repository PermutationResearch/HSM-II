# Self-improvement candidate-effect gate

`trace_replay` and `candidate_effect` answer different questions:

- `trace_replay` checks that frozen target traces satisfy the configured stored-trace invariants.
- `candidate_effect` executes the inert proposed rule and a control on identical evaluation inputs, then requires attributable improvement before replay can pass.

Both stages must pass. Neither stage applies the proposal or grants it instruction authority.

## Execution contract

The first executable scope is intentionally narrow: enabled company eval-pack rows whose scorer is `answer_keywords`. That scorer is the only current company scorer whose outcome can be computed faithfully from a no-tool raw completion. Tool/state scorers fail closed until a governed, isolated tool-enabled shadow runner exists.

For each case and repetition, the evaluator constructs a pair:

1. **Baseline:** the customer-authored prompt under the fixed no-tool shadow system contract.
2. **Candidate:** the identical prompt, model, temperature, token cap, scorer, and repetition with the exact proposed rule added to the inert system context.

The order alternates across pairs to reduce fixed arm-order bias. The default is three repetitions per case. Raw outputs are scored in memory and discarded; persisted evidence contains only output SHA-256 digests, deterministic scores, and bounded error codes.

## Integrity bindings

Every report binds:

- the canonical digest of proposal ID, target surface, patch kind, and full proposed patch;
- `company_eval_dataset_content_hash(company_id)` captured before execution;
- evaluator version, model, case/input digests, temperature, and token cap.

Replay re-computes the candidate and dataset digests inside its final transaction. Candidate or eval-pack drift makes the report non-comparable and fails the gate. The authenticated HTTP path validates authority before provider spend, releases the transaction during model execution, then revalidates authority before persistence.

## Pass criteria

Candidate effect passes only when:

- both arms completed for every paired input;
- every pair has matching input/model identity;
- no candidate case regressed;
- every candidate case met its customer threshold; and
- the weighted candidate mean exceeded the baseline by more than the configured minimum delta.

Missing executable cases, missing providers, failed arm execution, flat results, drift, or malformed candidates remain `replay_failed`. No counterfactual success is inferred from stored traces.

## Configuration

| Variable | Default | Meaning |
|---|---:|---|
| `HSM_SI_CANDIDATE_EFFECT_MODEL` | self-improvement/default model | model used for both arms |
| `HSM_SI_CANDIDATE_EFFECT_RUNS` | `3` | paired repetitions per executable case (`1..10`) |
| `HSM_SI_CANDIDATE_EFFECT_MIN_DELTA` | `0.01` | strict weighted-mean improvement required (`0..1`) |

Evidence is written to `si_eval_runs` with `stage='candidate_effect'` and embedded in `self_improvement_proposals.replay_report.candidate_effect`.
