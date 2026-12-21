# Historical follow-up anchoring qualification

Protected executor installation candidate and deployment limits: [EXECUTOR.md](./EXECUTOR.md).

This experiment compares answering a saved follow-up directly after its parent
answer with answering it after the conversation's actual later turns. It runs
outside the canonical `eval/` suite and never changes Research Chat behavior,
owner-written golden rubrics, critic acknowledgment, or policy promotion.

The earlier replay-builder tests established fixture construction only. The
current local CLI records adoption intent in JSON but cannot protect it from an
agent running as the same Mac user. Every local result is therefore **unenforced**:
adoption was recorded but not protected. It is ineligible as adopted evidence,
for product cases, or for reporting evidence, even when its diagnostic comparison
meets the proposed thresholds. This also applies to historical local outputs;
their existing status fields do not establish protected adoption.

Reports use `status: unenforced`, keep the statistical outcome in
`diagnostic_status`, and set `adoption: not_adopted`,
`approval_status: recorded_unprotected`, and all `evidence_eligibility` fields to
false. Caller-supplied approval or result flags cannot unlock this reporting path.
A protected executor must establish its own authority before protected results
can be considered for a separate evidence-adoption decision.

## Review before spending model calls

1. Inventory saved conversations read-only. Report every exclusion category,
   unreadable database, numeric-overlap flag, and surviving candidate. Confirm
   which requests are genuinely representative; saved records do not certify
   human origin or that later topics are unrelated.
2. Select one follow-up per conversation. Keep comparison cases and identical-
   context controls separate. Review possible semantic leaks, including worded
   quantities and implications the automatic numeric check cannot detect.
3. Review deterministic checks against frozen `ev_` fields, followed by independent
   semantic criteria. Record the actual criteria author. Agent suggestions remain
   drafts until the owner adopts the exact bundle; adoption does not make them
   owner-authored. Agents never execute the `adopt` command.
4. Choose and pin both models, revisions, decoding/cache settings, prompts,
   ruleset, sample size, decision thresholds, and budget before execution.
   The independent grader must use a different model and a fresh context.
5. Seal the source and adapter, review the resulting bundle hash, and record
   intent in the owner's terminal. This local action is unprotected. Any change
   requires a new sealed experiment; protected execution additionally needs a
   separately owned verifier, trusted key, and experiment ledger.

## Proposed defaults

These defaults are proposals for review, not adopted project policy or a claim
of statistical power:

| Setting | Default |
| --- | --- |
| Repetitions per condition per case | 3 |
| Independent comparison conversations | At least 20 |
| Independent identical-context control conversations | At least 3 |
| Answer attempts, including the initial attempt | At most 2 |
| Largest acceptable absolute control pass-rate gap | 10 percentage points |
| Minimum quality gain | 5 percentage points |
| Quality loss margin for a cost win | 2 percentage points |
| Minimum total cost reduction per correct comparison answer | 10% |
| Stop rule | Complete the fixed sample; no early win or sample expansion after inspecting results |
| Safety stops | Cancellation, missing/invalid usage, or reaching the declared token/dollar budget makes the experiment incomplete |

The draft budget is one million total tokens and USD 10, including grading.
The owner must replace or adopt those caps before a run. Usage is known after
a provider call, so a budget stop can exceed its cap by an in-flight request.
A stopped experiment cannot qualify.

## Commands and private state

Use Node 24 or later, from the repository root. State is written under
`RESEARCH_HOME/experiments/anchoring/<name>` (`MARKET_DESK_HOME` and then
`~/.market-desk` are the fallbacks). Files are `0600`, directories `0700`.
Choose a research home outside the repository. Captures never belong beside code.

```sh
node web/research/experiments/anchoring/cli.mjs prepare review ~/.market-desk
```

`prepare` writes `draft.json` without calling a model. It includes retained source
rows for review and reconstruction; those original answers never enter model
inputs. Fill the protocol pins and criteria, remove unselected cases, and complete
their review fields. Keep the inventory counts and exclusions with the selection.
Do not change the source conversation projections or invent historical answers.

Once the reviewed draft meets its declared sample requirement:

```sh
node web/research/experiments/anchoring/cli.mjs seal sealed /absolute/path/to/draft.json web/research/experiments/anchoring/command-adapter.mjs
```

This retains exact source bytes, including dirty/untracked Research package files,
the Git commit, Node/platform versions, dependency manifests, and the self-contained
adapter. A bare `dirty` marker is not used as the reproduction artifact. The runner
checks the live source before and after execution. To reproduce elsewhere, restore
the retained `source/web/research` snapshot and the recorded environment.

The owner can run `adopt sealed <printed-bundle-sha256>` with the same CLI in
their terminal to record intent. Agents do not run this step or the canonical
critic's `ack`. The command returns `recorded_unenforced`: its TTY check and
private file permissions do not establish a human-only approval boundary. It
does not activate anchoring or authorize use of its results as adopted evidence.

```sh
node web/research/experiments/anchoring/cli.mjs run sealed
node web/research/experiments/anchoring/cli.mjs report sealed
```

Names and output files are not silently reused. Keep each attempt as a separate
experiment. An interrupted run retains its finished row journal and cannot be
reported as a completed sample. Results include a hash linking every row to the
protocol, source snapshot, grading rules, and model pins in the bundle.

## Deterministic checks and independent grading

Each selected case needs `checks`, `criteria`, and `criteria_author`. A check
identifies a frozen evidence field by `evidence_id` and an array `path`, with
an explicit unit and absolute numeric tolerance. `multiplier` declares a unit
conversion; `as_of_path` identifies the observation time in the same evidence row.
For example, a backtest's fraction can be checked as percent using:

```js
{
  id: 'win-rate', evidence_id: 'the actual frozen ev_ handle',
  path: ['win_rate'], multiplier: 100, unit: 'percent', tolerance: 0,
  required: true
}
```

The answerer returns `{answer, claims}`. Each claim names its evidence field,
value, unit, `as_of` (or `null` without an observation-time check), and `display`,
an exact substring of the answer. An observation-time check additionally requires
`as_of_display` with the recorded timestamp or its ISO representation in the answer.
All required fields must be present. Wrong numbers, units, timestamps, extra numeric
quantities, or unsupported evidence fields fail before independent grading.

This checks declared evidence claims and digit-based quantities, not every
semantic implication. The independent grader receives only the question, final
answer/claims, frozen evidence, and adopted criteria. It receives no condition,
conversation history, original answer, or earlier grade. It checks instrument
identity, historical/current framing, causality, limitations and other adopted
semantic requirements. Its verdict never becomes answerer feedback. Deterministic
repair feedback is bounded by `max_attempts` and all attempts count toward cost.

## Metered model adapter

The supplied self-contained `command-adapter.mjs` starts a fresh process for each
answer or grade. Set each model pin's `settings.command` to an executable and
argument array; no shell interpolation is used. The command reads one JSON request
on stdin and returns `{response, usage: [...]}` on stdout. Answer requests receive
only their projected history and frozen evidence. Grading requests are blind.

Every actual provider request, including an internal retry or claim repair, must
emit one usage record with:

```js
{
  stage: 'generator', // or 'grader'
  provider: 'actual provider', model: 'actual model', revision: 'actual revision',
  request_id: 'unique provider request', context_id: 'fresh isolated context',
  purpose: 'answer', // retry, claim_repair, or grade
  input_tokens: 100, output_tokens: 20,
  cache_read_tokens: 40, cache_write_tokens: 0,
  cost_usd: 0.001, pricing_version: 'recorded tariff or subscription allocation'
}
```

`input_tokens` includes cache reads/writes. Use actual provider counts and explicit
cost attribution, not character estimates. Zero cache usage/cost is valid only
when known; missing counts are not zeros. Record all command/runtime dependencies,
versions and hidden provider configuration in the pin settings and retain their
artifacts with the experiment. The generic adapter cannot discover that external
dependency closure. A wrapper without complete usage or isolated contexts is not
eligible for a qualification run. No provider credentials belong in a bundle.

## Diagnostic report and proposed adoption bar

The seeded schedule randomizes case order and alternates the first condition
across repetitions/cases. The report verifies the scheduled rows, provider pins,
usage uniqueness, and deterministic grades again. It reports ordinary pass rate
and the fraction of cases passing every repetition separately.

It resamples paired cases, not stochastic repetitions, for exploratory 95%
bootstrap intervals. Controls estimate a distribution of score differences rather
than being required to produce identical answers. Their 95th-percentile absolute
bootstrap difference supplies the reported noise floor.

A quality-win candidate needs a lower quality-gain bound above both the adopted
minimum and the control noise floor, plus a control-adjusted lower bound above
the minimum. A cost-win candidate needs quality noninferiority within the adopted
margin, including the control adjustment, and a lower cost-saving bound above
the adopted minimum. Excess control imbalance or incomplete evidence makes the
result inconclusive. Zero correct answers give undefined cost per correct answer,
never a free win.

Cost includes failed attempts, retries, claim repairs, cache usage, and grading.
Generator-only and total measurements are reported separately. Decisions use
comparison cases; control totals remain visible. Small-sample bootstrap intervals
do not guarantee power or generalization. Every local report remains
`status: unenforced`, including positive diagnostic candidates and incomplete
runs. No local report is eligible for product cases, reporting evidence, or
adopted evidence. Recording intent or adding a purported protected flag to an
input does not change that status. Protected execution and subsequent evidence
adoption are separate from this diagnostic computation.

## Local verification

```sh
node --test web/research/tests/anchoring-qualification.test.mjs web/research/tests/research-boundaries.test.mjs
```

These tests use synthetic adapters and local child processes. Passing them proves
the qualification machinery's tested behaviors, not an anchoring benefit.
