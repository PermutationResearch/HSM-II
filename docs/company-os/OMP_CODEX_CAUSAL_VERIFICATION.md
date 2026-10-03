# Company OS → OMP → Codex causal verification

This verification pack tests the governed composition:

`Company OS → company-os-provider-broker → omp acp --model openai-codex/<model>`

Run it with:

```bash
bash scripts/company-os-omp-codex-causal.test.sh
```

## Mechanistic claims

These are intervention tests over known causal boundaries, not correlations
learned from opaque input/output samples.

| Intervention | Predicted downstream effect | Behavioral evidence |
| --- | --- | --- |
| Principal authorization is rejected | Policy lookup, admission, and provider launch do not occur | The mock Company OS request ledger contains only the principal-session request |
| Active policy denies OMP | No `POST /agent-runs`; therefore no broker grant can be minted | The request ledger stops after authorization and policy lookup |
| Codex subscription login is removed or malformed | The real broker exits before OMP starts; no ambient-profile fallback | The temporary test executable named `omp` is not invoked |
| Picker selects `openai-codex/gpt-5.5` | The same model appears in admission metadata and the OMP launch argument | Company OS captures the admission body; the temporary test executable captures `--model openai-codex/gpt-5.5 acp` |
| Provider adapter exits nonzero | The broker preserves the exit status and diagnostic instead of manufacturing success | A synthetic provider transport failure exits 42 with its stderr intact |
| Turn receipt write fails | A would-be completed ACP turn becomes `DoneStatus::Errored` | `governed_turn_outcome` is exercised against an unavailable ledger |
| Terminal settlement write fails after a successful session | The terminal event is errored; governed success is not left green | The settlement failure mapping emits `Error` plus `DoneStatus::Errored` |
| Positive path remains intact | Admission precedes one nonterminal turn receipt and one terminal settlement | The captured request sequence is GET authorization, GET policy, POST admission, PATCH turn, PATCH settlement |

Credential assertions are structural and behavioral: the synthetic OAuth file
is mode 0600, the temporary OMP store is removed, `CODEX_HOME` is absent from
the adapter, Company OS bearer/principal tokens are absent from the provider
environment, and grant fields are consumed before ACP launch.

The broker test uses a temporary executable named `omp` only to observe whether
the real broker invokes ACP and which arguments it passes. It does not start the
installed OMP binary or qualify a real OMP ACP session; that remains a separate
runtime release gate.

## Feedback and system dynamics scope

The governed runtime has balancing (negative) feedback: authorization, policy,
credential, provider, and receipt failures stop downstream execution or remove
a success state. It also has reinforcing (positive) progression: admitted
model selection drives provider execution, which drives a turn receipt and,
when the persistent ACP session ends, terminal settlement.

The suite verifies those mechanisms by removing or faulting one link at a time.
It does **not** claim that a one-shot provider launch is itself a stock-and-flow
model, nor infer causality from black-box prompt/output scores. Overshoot and
collapse require repeated dynamics such as retry pressure, queue growth,
resource depletion, or delayed settlement. Those multi-run dynamics need a
separate time-series test with an explicit retry/idempotency key and bounded
capacity; they are not manufactured from a single ACP turn.

`runtime-composition-contract.test.mjs` remains useful supporting evidence for
static wiring, but it is labeled separately because source-shape assertions do
not establish runtime causality.
