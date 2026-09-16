# Company OS next milestone: research synthesis

Date: 2026-09-12
Question: What should follow the committed revision-bound handbook, typed
execution outcomes, revision-safe publication, benchmark admission, pinned
context, and PostgreSQL hardening?
Evidence labels: **FINDING** is stated by a cited primary source;
**INFERENCE** is the Company OS engineering conclusion. Paper results were not
independently reproduced.

## Recommendation

Build one executable **governed knowledge-to-action qualification path** before
adding another memory mechanism or integration.

The milestone should prove, in one replayable acceptance scenario, that Company
OS can:

1. propose and human-approve handbook revision `R`;
2. atomically publish and index the exact approved bytes, recording source
   revision/hash, approval, chunk identities, and indexer/version parameters;
3. dispatch a `required_current` worker and persist the exact retrieved chunks
   and prompt-delivery receipt;
4. crash and recover at each important boundary while remaining bound to `R`;
5. inject a lost-response external side effect and settle it as `unknown` until
   reconciliation proves its disposition, never by blind retry;
6. revoke `R` and prove new and recovered execution fails closed;
7. replay a fixed candidate-versus-control evaluation and promote only when
   hard invariants plus quality, latency, cost, and safety budgets pass; then
   exercise a small canary and rollback path.

This is an **INFERENCE**, not a result established by one paper. The sources
jointly support its parts: bounded working context with a separate durable
memory path, durable replay without pretending remote effects are exactly once,
explicit provenance over versioned entities, and multi-metric staged promotion.
The repository already contains most component contracts; the missing product
proof is that they compose into one enforceable guarantee.

## What the retrieval and memory evidence says

- **FINDING — sliding windows are a strong simple baseline, not durable
  memory.** *Sliding-window beats linear attention* reports that sliding-window
  attention (SWA) with sinks matched or exceeded the tested post-trained
  linear-attention retrofits and achieved 2–10x their performance on the tested
  Needle-in-a-Haystack and BABILong tasks, without post-training.[R1] This is a
  very new arXiv v1 model-inference study. It does not test agent compaction,
  retrieval governance, recovery, or evidence receipts.
- **FINDING — the local window and long-term mechanism must be co-designed.**
  *Short window attention enables long-term memorization* finds, in its trained
  hybrid SWA+xLSTM and local/global architectures, that larger local windows can
  hurt long-context performance because the model relies less on the long-term
  mechanism; windows that are too small hurt short-context tasks, and stochastic
  window sizes improve both.[R2] It does not prove that an external store or the
  Company OS sink scheme is correct.
- **FINDING — memory quality is more than recall.** LongMemEval evaluates five
  abilities: extraction, multi-session reasoning, temporal reasoning, knowledge
  updates, and abstention. Its 500-question benchmark reports about a 30%
  accuracy drop for commercial assistants and long-context models in sustained
  interactions, and decomposes memory into indexing, retrieval, and reading.[R3]
- **FINDING — retrieval makes knowledge explicit but does not itself govern
  it.** The original RAG paper combines parametric memory with a dense,
  non-parametric index and explicitly frames provenance and knowledge updating
  as open problems.[R4]

**INFERENCE:** treat conversational context as a bounded working cache. Keep
critical objectives, decisions, constraints, and receipts in a typed durable
lane; use stable recall handles for evicted content. Benchmark multiple window
sizes and summary/eviction strategies. For the milestone, grade all five
LongMemEval abilities—especially update/revocation and abstention—rather than
only exact recall. Do not make a linear-attention retrofit a prerequisite.

## What durable-workflow evidence says

- **FINDING — replay restores workflow progress, not external-effect
  exactly-once.** Temporal persists workflow Event History and uses replay to
  resume after the last recorded event. Its own activity documentation says
  activities may execute more than once, recommends idempotent writes, and
  distinguishes an activity being *observed as completed exactly once* from it
  being *executed* multiple or partially multiple times.[R5]
- **FINDING — idempotency needs caller intent and atomic state.** AWS recommends
  a unique caller-provided request identifier so duplicates are recognizable
  and auditable. It says recording that token and the associated mutations must
  be one ACID operation where possible, and discusses the ambiguous case where
  the service created a resource but its response never reached the caller.[R6]

**INFERENCE:** retain the committed typed `unknown` outcome. Every external
effect in the vertical proof should carry a stable operation ID, arguments
digest, tenant/principal binding, attempt history, disposition, and a specific
reconciliation query. Couple the local mutation and receipt atomically where
Company OS owns both. Where it does not, a timeout must park or reconcile the
run; it must not authorize an ordinary retry or downstream continuation.

## What provenance and governance evidence says

- **FINDING — provenance is a graph of entities, activities, and responsible
  agents.** W3C PROV-DM defines generation, use, derivation, revision, primary
  source, invalidation, and named bundles; bundles allow “provenance of
  provenance” to be represented.[R7]
- **FINDING — derived artifacts need verifiable production context.** SLSA
  defines provenance as verifiable information describing where, when, and how
  an artifact was produced, and distinguishes source from build provenance.[R8]

**INFERENCE:** model the handbook path as lineage, not mutable filenames:

```text
source bytes R -> proposal -> human approval -> publication -> index build
               -> retrieved chunk set -> delivered prompt -> governed action
```

Each node should be immutable and tenant-bound; each edge should identify the
activity, actor/principal, time, tool/version, inputs, parameters, and receipt.
Revocation is an invalidation event, not deletion of history. Treat the index
and chunk set as derived artifacts: their source digest and builder parameters
must be attestable. A mutable path or “latest” URL is insufficient identity for
recovery.

## What evaluation and deployment evidence says

- **FINDING — one aggregate quality score hides material trade-offs.** HELM
  standardizes scenarios and reports multiple metrics, including accuracy,
  calibration, robustness, fairness, bias, toxicity, and efficiency; it also
  publishes raw prompts and completions for inspection.[R9]
- **FINDING — promotion should be staged against a control.** Google SRE defines
  a canary as a partial, time-limited deployment plus evaluation that decides
  whether rollout continues, with the unchanged population serving as the
  control.[R10]

**INFERENCE:** pin the evaluation manifest, dataset/replay inputs, candidate and
control identities, evaluator version, raw outputs, and measurement receipts.
Make correctness invariants—tenant isolation, revision binding, revocation,
receipt continuity, and no continuation after `unknown`—non-compensable gates.
Measure quality, latency, cost, safety/refusal behavior, and reconciliation rate
separately. A high average answer score must never offset an invariant failure.
Use the sequence `offline replay -> shadow/canary -> explicit admit or rollback`.

## Acceptance criteria for the milestone

- The same evidence bundle can reconstruct which approved bytes and chunks
  reached the worker, which principal authorized them, and which action used
  them.
- Crash injection before and after publication, indexing, prompt delivery,
  external dispatch, and receipt commit produces deterministic recovery.
- A lost response cannot become success or safe retry without reconciliation.
- Revoked or superseded knowledge is refused according to an explicit policy;
  the old lineage remains auditable.
- Candidate and control run the same pinned cases, including knowledge update,
  temporal, multi-session, abstention, tenant-isolation, and recovery cases.
- Promotion emits a durable decision with the exact evaluation evidence;
  canary failure exercises rollback.

## Sources

- **[R1]** Alexia Jolicoeur-Martineau et al., “Sliding-window beats linear
  attention,” arXiv:2608.28444v1, 2026. <https://arxiv.org/abs/2608.28444>
- **[R2]** Loïc Cabannes et al., “Short window attention enables long-term
  memorization,” arXiv:2509.24552v3, revised 2026-05-04.
  <https://arxiv.org/abs/2509.24552>
- **[R3]** Di Wu et al., “LongMemEval: Benchmarking Chat Assistants on Long-Term
  Interactive Memory,” arXiv:2410.10813, 2024.
  <https://arxiv.org/abs/2410.10813>
- **[R4]** Patrick Lewis et al., “Retrieval-Augmented Generation for
  Knowledge-Intensive NLP Tasks,” arXiv:2005.11401, 2020.
  <https://arxiv.org/abs/2005.11401>
- **[R5]** Temporal, “Workflow Execution” and “Activity Definition,” official
  documentation. <https://docs.temporal.io/workflow-execution> and
  <https://docs.temporal.io/activity-definition>
- **[R6]** Malcolm Featonby, “Making retries safe with idempotent APIs,” AWS
  Builders’ Library. <https://aws.amazon.com/builders-library/making-retries-safe-with-idempotent-APIs/>
- **[R7]** W3C, “PROV-DM: The PROV Data Model,” W3C Recommendation, 2013.
  <https://www.w3.org/TR/prov-dm/>
- **[R8]** SLSA, “Provenance,” specification v1.2.
  <https://slsa.dev/spec/v1.2/provenance>
- **[R9]** Percy Liang et al., “Holistic Evaluation of Language Models,”
  arXiv:2211.09110, 2022. <https://arxiv.org/abs/2211.09110>
- **[R10]** Google, “Canarying Releases,” *The Site Reliability Workbook*.
  <https://sre.google/workbook/canarying-releases/>

## Limits

This is a focused synthesis, not a systematic review. The two 2025/2026
attention papers are recent preprints and should set benchmark hypotheses, not
architecture doctrine. None of the sources validates the complete Company OS
composition or its implementation. The acceptance scenario above is the
engineering synthesis that must now be tested locally.
