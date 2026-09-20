# Governed runtime-mechanism research

Status: artifact pipeline implemented; no runtime policy is activated by this
pipeline. Real search, held-out, release-matrix, canary, review, verification,
and activation evidence are still required for each candidate.

This lane extends the Company OS meta-harness beyond prompt/source mutations.
It proposes typed runtime mechanisms as versioned, inert
`RuntimePolicyDelta` artifacts. The first candidate family is oversized tool
observation projection.

## Invariants

- Search and held-out task identifiers are disjoint, canonicalized, and
  SHA-256 sealed before candidate generation.
- Quality and economic metrics plus their tolerances are frozen in the sealed
  contract. A candidate cannot replace them after seeing results.
- Runtime proposals never edit TypeScript or Rust and cannot use the
  proposer's `--apply` path.
- Search and held-out summaries must report quality, success rate, visible
  output bytes, input tokens, cost, activation count, and failure tags.
- A candidate record is review-eligible only when both partitions pass the
  frozen contract, the 18-cell fixed-budget release matrix passes, and rollback
  evidence says it was tested.
- `eligible_for_human_review` is not activation authority. Proposal and record
  artifacts always carry `activation_authorized: false`.
- The promotion command only creates a pending RuntimePolicyDelta. Separate
  Company OS verification, human approval, held-out and bounded-canary rows,
  and the activation endpoint remain mandatory.

## Artifact flow

```text
sealed research contract
  -> proposer runtime-policy candidate
  -> search-set Company eval summary
  -> untouched held-out Company eval summary
  -> fixed-budget release-matrix report
  -> rollback evidence
  -> digest-bound candidate record
  -> pending RuntimePolicyDelta for human review
```

Schemas are identified in the artifacts themselves:

- `hsm.runtime_policy_research_contract.v1`
- `hsm.runtime_policy_research_proposal.v1`
- `hsm.runtime_policy_delta.v1`
- `hsm.runtime_policy_eval_summary.v1`
- `hsm.runtime_policy_research_candidate.v1`

Candidate lineage records the parent candidate, generation, and deterministic
mechanism ordinal. The current observation-projection search space cycles
through verified evidence receipts with 4, 8, and 12 quote lines; one- and
two-call full-output grace; and the current immediate-preview control.

## Commands

Create a frozen-metrics JSON object with exactly these rules:

```json
{
  "quality_score": {"minimum_delta": 0.0},
  "success_rate": {"maximum_drop": 0.01},
  "visible_output_bytes": {"maximum_ratio": 0.75},
  "input_tokens": {"maximum_ratio": 0.8},
  "cost_usd": {"maximum_ratio": 1.0}
}
```

Seal the research contract before running any candidate:

```bash
python3 scripts/meta-harness/runtime_policy_research.py seal-contract \
  --search-task-id search_tool_failure \
  --search-task-id search_long_output \
  --held-out-task-id held_out_tool_failure \
  --held-out-task-id held_out_long_output \
  --frozen-metrics runs/runtime-research/frozen-metrics.json \
  --out runs/runtime-research/contract.json
```

Generate a typed candidate through the existing proposer. `--generation`
selects the next deterministic policy candidate. `--apply` is deliberately
refused for this proposal kind.

```bash
python3 scripts/meta-harness/proposer.py \
  --taxonomy runs/runtime-research/failure_taxonomy.json \
  --proposal-kind runtime-policy \
  --research-contract runs/runtime-research/contract.json \
  --candidate-id receipt-v1 \
  --parent-candidate-id preview-control \
  --generation 0 \
  --output runs/runtime-research/receipt-v1.proposal.json
```

Run the Company eval pack separately on the sealed search and held-out task
sets and run `eval_release_gate.py` on the candidate's fixed-budget matrix.
Each eval summary must bind the corresponding `task_set_sha256` and contain
the candidate id, the exact eval-pack SHA-256, and `candidate` and `baseline`
metric objects. The release report must carry the digest-bound candidate and
baseline matrix artifacts; rollback evidence must carry its own SHA-256. Then
bind all evidence:

```bash
python3 scripts/meta-harness/runtime_policy_research.py record \
  --proposal runs/runtime-research/receipt-v1.proposal.json \
  --search-summary runs/runtime-research/receipt-v1.search.json \
  --held-out-summary runs/runtime-research/receipt-v1.held-out.json \
  --release-matrix-report runs/runtime-research/receipt-v1.release-report.json \
  --rollback-evidence runs/runtime-research/receipt-v1.rollback.json \
  --out runs/runtime-research/receipt-v1.record.json
```

Only a record whose decision is `eligible_for_human_review` can enter the
governance inbox:

```bash
python3 scripts/meta-harness/company_os_promote_runtime_policy.py \
  --company-id "$HSM_COMPANY_ID" \
  --research-record runs/runtime-research/receipt-v1.record.json \
  --title "Verified evidence receipt candidate" \
  --post
```

Without `--post`, the last command is a dry run. With `--post`, it creates only
a pending review record under the existing RuntimePolicyDelta contract.

## Executed research loop

`runtime_policy_research.py execute` closes the artifact-only gap without
granting the harness activation authority. It invokes one operator-selected
driver, without a shell, for four mandatory stages: sealed search evaluation,
sealed held-out evaluation, the fixed 18-cell release matrix, and rollback.

Each stage must write its real artifact to the requested path. The orchestrator
hashes stdout, stderr, and output bytes into
`hsm.runtime_policy_research_execution.v1` receipts, validates task seals,
candidate identity, activation counts, frozen economics/quality gates, release
matrix, and rollback evidence, then emits the same review-required candidate
record. A non-zero driver exit, timeout, absent output, mismatched digest, or
fabricated task partition fails the run. The driver receives `--stage`,
`--proposal`, `--contract`, optional `--task-set`, and `--out`.

```bash
python3 scripts/meta-harness/runtime_policy_research.py execute \
  --proposal runs/runtime-research/receipt-v1.proposal.json \
  --driver ./company-runtime-eval-driver \
  --output-dir runs/runtime-research/receipt-v1 \
  --out runs/runtime-research/receipt-v1.record.json
```

The driver launches the real candidate and baseline runtimes. The orchestrator
proves what ran and whether it passed; it still cannot post, approve, verify,
or activate a RuntimePolicy.
