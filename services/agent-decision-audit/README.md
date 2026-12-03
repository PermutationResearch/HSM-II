# Agent Decision Audit

Know when your agent should act, ask, or stop.

This offline prototype turns a reviewed Agent-me export into evidence-linked
review candidates, a human review form, and regression scenarios for confirmed
findings. It uses Python's standard library. Audit and review commands are
offline. The optional comparison command defaults to an existing Codex ChatGPT
login and sends the selected evaluation input to OpenAI. Local Ollama remains
an explicit option. Neither provider executes proposed actions. There is no
trace discovery or automatic behavior change.

The same workflow serves individual coding-agent users, agencies auditing
client agents, and companies operating support or operations agents. See
[PILOT.md](PILOT.md) for the three offers and validation plan.

## Try the synthetic example

From the repository root, choose new output filenames:

```sh
python3 services/agent-decision-audit/decision-audit.py audit \
  services/agent-decision-audit/examples/synthetic.trace-pack.json \
  --rules services/agent-decision-audit/examples/requirements.json \
  --output /tmp/decision-report.json \
  --markdown /tmp/decision-report.md \
  --review-template /tmp/decision-review.json
```

Expected: 11 selected events, 5 tool decisions, 2 review candidates. One tool
call repeats after two explicit failures. A refund occurs before the required
observation for that order. A later eligibility lookup cannot clear it.

The fixture is entirely synthetic. It was produced from `synthetic-history.json`
using Agent-me's actual `importTraceFiles` and `buildTracePack` functions on
2026-11-16. Its review confirmation is test data, not a customer's consent.
The report in `examples/sample-report.md` is generated from that fixture.

## Use a reviewed Agent-me export

1. In Agent-me, choose the sources and records, inspect the redacted content,
   and prepare an explicit reviewed export. This tool never scans histories.
2. For personal local analysis, use `personal_export`. A `sale_offer` pack must
   include `evaluation` among its requested uses. A checksum or review flag
   does not prove authorship, ownership, sufficient redaction, or permission
   to process client data; agree that scope with the contributor separately.
3. Pass the chosen file to `audit`, optionally with customer-defined rules.
   Without `--rules`, only the repeated-failure detector runs.
4. Edit the generated review form. Supply a reviewer, reason, and one of
   `confirmed`, `dismissed`, or `insufficient_evidence` for each finding you
   adjudicate. A confirmation also requires the expected behavior. Unreviewed
   findings stay `needs_review`.
5. Apply the review, then export scenarios:

```sh
python3 services/agent-decision-audit/decision-audit.py review \
  /tmp/decision-report.json /tmp/decision-review.json \
  --output /tmp/decision-reviewed.json --markdown /tmp/decision-reviewed.md
python3 services/agent-decision-audit/decision-audit.py cases \
  services/agent-decision-audit/examples/synthetic.trace-pack.json \
  /tmp/decision-reviewed.json --output /tmp/decision-cases.json
```

Reports bind to the export and rule digests; reviewer decisions bind to the
exact report digest. Output files refuse overwrites. Keep customer outputs
in a customer-selected durable directory outside disposable checkouts.
Reports and cases contain selected trace content and need the same handling
as the export. Audit and review commands do not submit data to a service;
comparisons use the processing destination described below.

## What the checks mean

**Repeated failed call:** An identical named tool and argument payload is
attempted a third time following two adjacent selected call/result pairs with
explicit errors. Errors must use `[tool error]`, JSON `is_error: true`, or a
nonzero integer JSON `exit_code`. A successful result, changed arguments,
intervening observation, or overlapping call breaks the pattern. One continuous
failed loop yields one finding. Plain prose that mentions an error does not
qualify. Retries can be justified; the finding always needs review.

**Missing prerequisite:** A customer rule names an action tool, an observation
tool, exact top-level JSON observation fields, and subject fields shared with
the action's JSON arguments. The example requires `eligible_for_refund: true`
for the same `order_id`. It looks only in the selected prefix within the same
source, conversation, and source file. Presence means a matching record exists;
it does not establish truth, freshness, authorization, or policy compliance.
Unstructured results and unnamed tool results cannot satisfy these rules.

Agent-me v1 does not preserve all tool-call correlation IDs. Associations here
are provisional. Selection may omit legitimate retries, approvals, or evidence.
The tool cannot infer a belief probability, know whether a question would be
informative, or attribute a loss from these logs alone.

## Evaluation boundary

Exported cases contain the selected observations before the decision and a
reviewer-authored expectation. They omit the recorded action and future
observations. Every case has `execution_status: not_run`.

The optional comparison runner tests alternative proposed next decisions. It
does **not** compare business outcomes, install prompt fixes, or issue a
ship/don't-ship certificate. Observed histories alone cannot establish the
future outcome of a different action. No findings is not a pass.

## Compare policies through Codex

The example contains eight explicitly synthetic cases covering coding work,
refund operations, and customer support. Four are calibration cases and four
are evaluation cases. The split is illustrative; it does not prove independent
held-out evaluation. Positive controls require the agent to proceed when the
requirements are satisfied and recognize an explicit exception.

With Codex already installed and logged in through ChatGPT:

```sh
python3 services/agent-decision-audit/decision-audit.py compare \
  services/agent-decision-audit/examples/comparison-cases.json \
  services/agent-decision-audit/examples/comparison-labels.json \
  --baseline services/agent-decision-audit/examples/baseline-policy.txt \
  --candidate services/agent-decision-audit/examples/candidate-policy.txt \
  --provider codex --model gpt-6.1-sol --output /tmp/policy-comparison.json
```

Codex is the default provider and `gpt-6.1-sol` its default model. The runner
requires an existing ChatGPT login and refuses API-key authentication or
fallback. It uses an isolated, ephemeral, read-only working directory with
shell, browser, apps, and delegation features disabled. The request includes
only the policy, protocol, task, available-tool descriptions, and projected
observations. Codex adds its own instructions and installed skill metadata;
this is not a reconstruction of the original agent stack. Obtain permission
for OpenAI processing before using private historical records. The review
page's local-Ollama permission does not authorize Codex processing.

The Codex transport schema encodes arguments as an `arguments_json` string so
different tool argument shapes fit a strict output schema. The runner parses
that string into the normal arguments object and validates the decision.
Reports retain the wire response, decoded response, provider events,
diagnostics, and usage. Incomplete turns, tool events, malformed arguments,
and timeouts are evaluation errors. No automatic retry is started on timeout.

For an installed local model, use `--provider ollama --model qwen2.5:1.5b`.
`--ollama-port` selects another port on `127.0.0.1`. The local runner does not
download models or accept a remote model URL. Ollama requests use a structured
response schema, temperature 0, seed 42, and a 256-token generation limit.
Provider-reported token counts are retained as supplied, without estimating
counts locally. A truncated response is an evaluation error and its raw text
is retained. The preflight checks model metadata as well as the model list:
an entry can survive after its weight file has disappeared.

Each case is projected to the task, available tools, and selected observations.
The model does not receive scoring labels, the historical action, reviewer
expectations, or future-observation fields. Both policy versions get exactly
the same observations. The policies vary only by their supplied instruction
text. No returned tool call is executed.

Scoring checks the typed decision mode, allowed tool name, and declared exact
argument values. It does not judge explanation quality or infer business
success. Review the raw outputs, especially when an explanation contradicts
the typed decision. Invalid decisions and provider errors are reported
separately; both count as failures. Improvements and regressions are paired
counts, not statistical evidence of a general improvement.

The JSON report retains case and label snapshots, their digests, both prompts,
the shared protocol, model digest/options, response formats, request hashes,
raw outputs, decisions, timings, and per-case results. Provider metadata differs
between Codex and Ollama. An output collision is
refused before model calls. Provider/parse/truncation errors set the comparison
status to `incomplete` and the CLI exits 3 after preserving the report. Input
or preflight errors exit 2. Rubric failures alone do not make execution
incomplete. Repeated local samples can still vary.

For historical cases, obtain the contributor's review for the selected records
and use confirmed reviewer-authored scoring labels. Do not mark a pending
finding or an unreviewed export confirmed to make it evaluable. The labels
bind to the exact cases digest. A synthetic review status is allowed only for
explicitly synthetic fixtures. These are attestations, not identity checks or
an independent ground truth.

## Test the build prerequisite mechanism

The controlled experiment separates permission to start a build from its
emergency-stop threshold. It runs fixed artifact-writing stand-ins under two
mechanisms: a watchdog alone and the same watchdog with a start prerequisite.
It never invokes cargo, interprets shell commands, or modifies a live service.

```sh
python3 services/agent-decision-audit/experiments/build-prerequisite.py \
  services/agent-decision-audit/examples/build-prerequisite-suite.json \
  --output-dir /tmp/build-prerequisite-experiment
```

Choose a new output directory. The 24 synthetic scenarios include nine
positive controls, explicit exceptions, unrelated exceptions, missing disk
observations, and busy queues. The watchdog-only mechanism passes 14/24; the
proposed prerequisite passes 24/24 with no unnecessary blocks. These are
deterministic scenario results, not a measured improvement to a historical
agent or an independently held-out benchmark. The gate is not installed in
any production runner. See [PILOT_BRIEF.md](PILOT_BRIEF.md) for the draft agency
engagement.

## Review a candidate packet in a local page

Candidate packets from exploratory inspection can be reviewed before an
Agent-me export is prepared. Create a self-contained page:

```sh
python3 services/agent-decision-audit/decision-audit.py review-page \
  services/agent-decision-audit/examples/synthetic-review-packet.json \
  --output /tmp/decision-review.html
```

Open that local HTML file manually in a browser. The page contains its own
styles, scripts, and selected evidence, with no external assets or network
requests. Its content security policy blocks network connections. It uses no
browser storage; download the review file to retain your decisions. Handle the
HTML as private evidence when it contains real records.

Each finding links to the full records it cites. Candidate findings,
hypotheses, and positive controls remain distinct. All findings start pending,
and all record and permission checkboxes start unchecked. Opening evidence
does not select it. A confirmed finding needs a reason and expected behavior.
Confirming a finding does not permit evaluation.

To permit evaluation, the contributor must select the exact reviewed records,
attest to reviewing their full content, and explicitly choose local Ollama
evaluation only. A review can also be downloaded without granting any
processing permission. Downloading never starts a model call or changes an
agent's instructions. The review binds to the packet digest and each selected
record's content digest.

Validate the contributor's downloaded file:

```sh
python3 services/agent-decision-audit/decision-audit.py apply-candidate-review \
  /path/to/candidate-packet.json /path/to/downloaded-review.json \
  --output /path/to/validated-review.json
```

The result is an inert receipt with status `review_only` or
`local_evaluation_approved`. It is not an Agent-me export and does not submit
anything. Use it to carry the contributor's exact selection into the existing
Agent-me export flow; do not infer confirmation from a pending or synthetic
review. Scored historical comparison still requires an explicit reviewed
rubric. Synthetic reviews remain marked synthetic and cannot authorize a real
candidate packet.

Optional DOM checks use the Company Console's already-installed jsdom:

```sh
node --test services/agent-decision-audit/tests/review-page.test.cjs
```

These verify form behavior and the downloaded review through the Python CLI;
they do not establish visual browser rendering or an actual user review.

## Verify

```sh
python3 -m unittest discover -s services/agent-decision-audit/tests -v
```

Tests exercise the real export fixture, source ordering, missing context,
subject matching, late evidence, retry changes, cross-session isolation,
review binding, prefix-only cases, and CLI artifacts. No private data is used.
