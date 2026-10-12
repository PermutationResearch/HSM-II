# Model parity probe

`POST /api/company/companies/{company_id}/models/parity-probe` accepts
`{"model_id":"<exact candidate model identifier>"}` through the normal Company
OS transport and company-principal authorization. It measures raw completions;
it does not execute a company task, adopt a model, or activate runtime policy.

The bounded probe supports a complete enabled instrument of 1–20
`answer_keywords` packs. It refuses mixed scorers, malformed keyword sets,
provider failures, empty/oversized answers, and provider-reported model identities
that differ from the requested candidate. Every selected pack must produce a
response; successful responses cannot hide failed tasks by shrinking the sample.
Prompts are limited to 16 KiB each and 64 KiB in total. Keyword sets contain at
most 100 entries per pack, 256 bytes per keyword and 16 KiB across the instrument.
One probe may run at a time in an API process; a concurrent request is refused
without provider work. The entire measurement has a 120-second deadline.
These are bounded-probe controls, not a cross-process tenant billing-budget lease.
The score remains mean keyword coverage, with a 0.75 admission-probe threshold.
It is not a workflow-quality or general reasoning benchmark.

The instrument and canonical dataset hash are captured together before provider
work. Before recording, the route revalidates the principal and checks that the
instrument still matches while briefly fencing pack writers. Changed instruments
produce a conflict, with no evaluation row recorded. Completed measurements keep
the actual task count, exact dataset hash, scorer version, model/provider identity,
prompts, keyword sets, answers and answer digests in the evaluation summary.
The route appends `model_parity_probe_refused` governance receipts after its
inner transactions end, including authority revalidation failures after provider
work. Successful recording emits `model_parity_probe_recorded` atomically with
the evaluation row. As required by the common refusal contract, an unavailable
receipt store cannot replace the original refusal; append failures are logged.

This path uses a dedicated strict HTTP completion method on `LlmClient`, with
exactly one configured provider, one attempt per pack, no evaluation-cache reads
or writes, no provider/model fallback and no redirects. Each response must report
a complete final text answer and its actual model identity; truncated, tool-call,
reasoning-only or missing-terminal responses are refused. Each network attempt
has a 30-second deadline and answers are capped at 32 KiB.
A signed-in Codex
subscription is not an HTTP API credential and is not supported by this probe.
Attended Codex host bindings and operational run-quality signals cannot be
relabeled as model parity evidence. A governed candidate-evaluation subscription
transport remains separate implementation work.

Focused measurement behavior tests live in
`src/company_os/model_governance_probe.rs`. Root integration must also compile
and the freshly built route must be exercised before claiming live HTTP
verification. SQL-only checks or measurements using external-provider test
fixtures are not customer/provider maturity evidence.
