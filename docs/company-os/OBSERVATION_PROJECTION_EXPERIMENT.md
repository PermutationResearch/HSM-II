# Observation projection experiment

Status: live, guardrail-selected Company OS policy. The sealed
`require_read_receipts` guardrail selects `verified_evidence_receipt` for the
agent-chat executor; a contract without that requirement retains
`immediate_preview` compatibility behavior.

The exact output is journaled and persisted to the tenant/run-scoped spill
store before reduction. Live reduction crosses a separate `EvidenceReducer`
seam. Company OS installs the zero-provider-cost
`DeterministicEvidenceReducer`; it proposes diagnostic lines only. The
transport independently verifies every quote as a complete exact source line
and binds it to the source digest, byte count, execution status, and scoped
locator. Reducer errors or invented quotes fall back to the independently
derived exact-line receipt. Credential-shaped content never crosses the
reducer seam and falls back to the bounded preview.

This deliberately avoids another LLM call. A governed smaller-model adapter
can later occupy the same seam, but reducer output can never become evidence
authority.

The experiment compares three model-visible projections after an oversized
tool result has already been journaled and persisted by the governed spill
store:

| Policy | Model-visible behavior |
|---|---|
| `immediate_preview` | Existing behavior: bounded head/tail preview plus the scoped recall locator and source digest on every continuation. |
| `full_for_two_model_calls` | Exact output on the first two model continuations, then the same bounded preview. The committed transcript remains compact. |
| `verified_evidence_receipt` | Compact JSON containing the source digest, tool-execution status, original byte size, recall locator, and exact diagnostic lines. It falls back to the preview unless the receipt is exact-source-verifiable and smaller. |

The receipt selector is deterministic. It recognizes diagnostic lines such as
errors, failures, warnings, test results, panics, assertions, exit codes, and
pass counts. It is not an LLM summary and makes no semantic completeness claim.
The exact source remains the authority and is recoverable through the governed
locator.

If the source contains a credential-shaped marker—such as a bearer token, API
key, access token, client secret, password assignment, private-key header, or
common hosted-service token prefix—the receipt path is refused and the existing
bounded preview is used. This prevents the selector from pulling a sensitive
middle line into view when the preview would have omitted it.

Run the byte-level fixture comparison:

```bash
cargo run -q -p hsm-agent-transport \
  --example observation_projection_experiment
```

Or compare a captured text result:

```bash
cargo run -q -p hsm-agent-transport \
  --example observation_projection_experiment -- \
  path/to/tool-output.txt 12288 3 failure
```

Arguments after the optional path are preview bytes, continuation count, and
`failure` or any other value for success. Output schema:
`hsm.observation_projection_comparison.v1`.

The report measures visible bytes only. It does not establish token savings,
cache economics, task quality, latency, or promotion eligibility. A runtime
candidate must still pass a Company eval pack, the fixed-budget release matrix,
and human review before activation.

The governed artifact workflow for running that research is documented in
[`GOVERNED_RUNTIME_MECHANISM_RESEARCH.md`](./GOVERNED_RUNTIME_MECHANISM_RESEARCH.md).

Current scope is fresh synchronous registered-tool results that pass through
the governed spill store. Durable journal replays and detached-result landings
retain their existing behavior. The grace policy intentionally exposes the
exact result to the selected model for its configured window; it must not be
enabled where model disclosure policy permits only the bounded preview.
