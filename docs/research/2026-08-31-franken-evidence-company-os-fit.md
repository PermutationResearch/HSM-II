# Franken Evidence: Company OS Fit Assessment

Date: 2026-08-31

## Research preflight

```text
Goal:    Determine, from primary sources, whether and where `franken-evidence` merits a bounded Company OS integration spike.
Risk 1:  Rustdoc implies stronger guarantees than source code -> if this happens: distinguish documented API intent from enforced invariants and cite source.
Risk 2:  Similar vocabulary hides mismatched semantics -> if this happens: compare concrete types, persistence, trust, and verification boundaries rather than names.
Risk 3:  Repository drift makes file references stale -> if this happens: cite current canonical docs/code paths and identify integration points as candidates, not implemented facts.
Abort if: Primary crate sources cannot establish the core evidence and verification semantics well enough to support a responsible recommendation.
```

## Executive conclusion

`franken-evidence` 0.4.9 could help Company OS as a **small, standard decision-telemetry DTO**: it captures a chosen action, a posterior, expected loss by candidate action, a calibration score, fallback use, and influential features; validates several numeric invariants; exports JSONL; and renders compact/expanded human explanations. That is useful for answering “what did the router choose, on what quantitative basis, and how uncertain was it?” in traces and the quality cockpit.

It is **not an evidence ledger in the Company OS meaning** and must not replace the canonical Postgres event, receipt, claim, or replay boundaries. It does not identify the company, task, run, decision, actor, principal, model, prompt, policy, inputs, sources, verifier, or outcome; it has no content hash, previous-hash link, signature, or trust calculation. Its JSONL reader silently discards bad records, and its own concurrency test explicitly permits lost entries. Direct production adoption is therefore **no-go today**. A bounded, non-authoritative shadow spike is reasonable only after license and MSRV review.

## What the crate actually provides

The published schema contains nine fields: millisecond timestamp, free-text component, chosen action, an **unlabelled** `Vec<f64>` posterior, a string-keyed expected-loss map, chosen expected loss, calibration score, fallback flag, and feature/weight pairs ([published source, lines 58–100](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#58-100); [crate rustdoc](https://docs.rs/franken-evidence/0.4.9/franken_evidence/)).

Its useful capabilities are:

- `EvidenceLedgerBuilder` and validated deserialization. `validate()` checks non-empty component/action/posterior, posterior finiteness/non-negativity/normalization, calibration range, finite non-negative losses, chosen-loss agreement when a map is present, and finite feature weights ([builder](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#452-567); [validation](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#166-412)).
- `JsonlExporter` with a schema header, buffered append, size rotation, and an injectable rotation clock; collision suffixes avoid overwriting same-second rotated files ([export API](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs#84-268)).
- Human renderers: terminal levels 0–2, level-3 JSON plus an in-memory previous-decision diff per component, HTML, and Markdown ([render module](https://docs.rs/crate/franken-evidence/0.4.9/source/src/render.rs#1-17); [diff context](https://docs.rs/crate/franken-evidence/0.4.9/source/src/render.rs#392-449)). This is the most immediately differentiated part for Company OS.
- A small dependency surface (`serde`, `serde_json`) and `forbid(unsafe_code)` ([manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig#1-17); [crate source](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#44)).

I ran the published 0.4.9 artifact's own `cargo test --all-targets` in this session: **85 unit tests and 15 integration tests passed; 0 failed**. That supports implementation quality for its stated scope, not audit-ledger suitability.

## Semantic comparison with Company OS

| Concern | `franken-evidence` | Company OS contract | Assessment |
|---|---|---|---|
| Evidence model | One decision-explanation record with probability/loss/calibration/features. | Evidence is traces, runs, governance rows, promotion ledgers, and verified artifacts; operational truth remains Postgres ([knowledge layers](../company-os/knowledge-representation.md#four-knowledge-layers-recommended-policy)). | Complementary telemetry, not the same object. |
| Provenance and trust | Only a free-text `component` and timestamp. | Tenant and entity IDs, actors/principals, causation/correlation/idempotency, source/run/trace links, separate verifiers, and promotion provenance ([world model](../company-os/world-model-and-intelligence.md#task-state-event-sourcing-boundary); [`event_provenance.rs`](../../src/company_os/event_provenance.rs)). | The crate cannot establish who produced a claim or what inputs it describes. |
| Verification | Structural/numeric validation of caller-supplied values. | Exact validation-request fingerprints and reusable passed proofs bind workspace, dependencies, toolchain, policy, environment, and artifact identity ([eval guide](../EVAL_AND_META_HARNESS.md#validation-claims-serializing-expensive-evals-and-reusing-exact-proof); [`validation_broker.rs`](../../src/company_os/validation_broker.rs)). | A range-checked `calibration_score` is not verification or calibrated trust. |
| Persistence | Local buffered JSONL described as append-only. | Immutable Postgres event streams, transactional projections, replay/drift checks, and repair/checkpoints ([company-wide replay](../company-os/world-model-and-intelligence.md#company-wide-replay-boundary)). | Never make the crate's file the system of record. |
| Receipts/refusals | `fallback_active: bool`; no refusal or reason-code model. | Reason-coded governance/task events, prompt receipts, admission receipts, and refusal receipts. Prompt receipts bind exact bytes and instruction components with SHA-256 ([`prompt_receipts.rs`](../../src/company_os/prompt_receipts.rs)). | It can describe fallback use, but cannot receipt authority, admission, refusal, or input identity. |
| Claim integrity | No claim ID, subject, evidence source, outcome, verifier, digest, or signature. | Validation proofs and workflow-economics snapshots bind source digests, request digests, evidence digests, exclusions, and as-of boundaries ([`workflow_economics/evidence.rs`](../../src/company_os/workflow_economics/evidence.rs)). | A Franken record may be an artifact *referenced by* a Company OS proof; it is not proof itself. |
| Replay/evals | `read_jsonl()` returns validated records; render diff keeps one prior record per component in memory. | Event folds reconstruct state; eval artifacts retain raw traces, manifests, baselines, results, digests, promotion gates, and review-only deltas ([eval artifacts](../EVAL_AND_META_HARNESS.md#where-artifacts-go)). | Useful for offline inspection, not deterministic state replay or eval reproduction. |

## Best-fit integration points

### 1. Trace router / decision instrumentation — good fit, if the semantics are real

The crate is best treated as the quantitative **decision-diagnostics body inside an existing Company OS envelope**. A routing or stopping decision that already has explicitly named candidate actions, a genuine posterior, an explicit loss model, a historically measured calibration method, fallback status, and feature attribution could emit it alongside the normal trace. The outer envelope must retain `company_id`, task/run/decision IDs, actor/principal, causation/correlation, model/prompt/policy versions, candidate labels, source digests, and schema version.

This is closest to the existing [`trace_router`](../../src/company_os/trace_router.rs): `TraceRouterDecision` already carries `decision`, `confidence`, features, risk/escalation state, and router version; `log_decision` persists it and mirrors it into `agent_run_traces`. The lane trains from production traces, binds candidate/baseline digests during promotion, and gates low-confidence/high-risk/novel cases to the frontier ([canonical lane](../company-os/trace-router-lane.md)). Franken telemetry could add a standardized loss/posterior/calibration view, but it must remain nested in that richer, versioned record.

Do not manufacture the required fields from unrelated scores. In particular, an arbitrary relevance score is not a posterior, a quality score is not expected loss, and an in-range scalar is not evidence that predictions are calibrated.

### 2. `model_governance` — promising shadow telemetry

[`src/company_os/model_governance.rs`](../../src/company_os/model_governance.rs) already makes evidence-sensitive model decisions: candidates without current eval evidence fail closed, parity gates compare scores, and selection considers quality and price. A shadow adapter could explain a future probabilistic model-choice policy with candidate actions, loss terms, fallback, and top contributing features. Today, however, the module stores point scores rather than a normalized posterior and calibration model, so direct mapping would overclaim.

### 3. Flywheel selector / router — structurally close, semantically incomplete

[`FlywheelRecommendation`](../../src/company_os/flywheel_selector.rs) already records a server-recomputed score, named score components, capability fit, Beads evidence, context digest, selector version, and an advisory-only flag. The selection route persists both a governance receipt and `company_flywheel_selection_decisions` in the canonical transaction. Franken-style diagnostics could later sit inside that persisted recommendation and make near-tie/exploration decisions more legible.

The current deterministic additive score is **not** a posterior, expected-loss model, or calibration estimate. Preserve the existing score components and receipt as truth; add Franken telemetry only after a separately specified and back-tested probabilistic policy exists.

### 4. Agent quality cockpit and eval artifacts — strongest near-term presentation value

Company OS wants run stories that explain an agent's plan, tools, evidence, result, and failure reason, plus trace-backed promotion records ([quality cockpit](../company-os/agent-quality-observability-product.md#run-stories)). The crate's stable one-line, detailed, Markdown, HTML, and prior-decision diff renderers could turn properly grounded routing diagnostics into a readable “why this action?” card. Emit the raw Company OS envelope to the normal trace/eval artifact and render from it; do not persist only rendered text.

## Gaps and operational risks

### Validation and schema gaps

- Public fields let callers construct and serialize an invalid `EvidenceLedger`; `JsonlExporter::append()` serializes without calling `validate()` ([public struct](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#58-100); [`append`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs#164-183)). Company OS would need a validated wrapper before every write.
- Expected-loss entries and top features may be empty even though the builder documentation says all fields except fallback are required. Validation does not require the chosen action to minimize loss, and does not enforce the documented feature ordering ([builder](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs#452-567)).
- Posterior entries have no candidate labels, so the vector cannot be interpreted without an external ordered label list. Calibration has no sample count, window, method, target, or model/version binding.
- Schema headers are informational: `read_jsonl()` skips a line if it contains `"_schema"` and never validates the version. The test suite intentionally accepts version `99.0.0` when the record shape still parses and ignores unknown fields ([reader](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs#271-298); [schema tests](https://docs.rs/crate/franken-evidence/0.4.9/source/tests/comprehensive.rs#351-417)).

### JSONL is not an audit ledger

- `read_jsonl()` silently skips corrupt, partial, unparseable, and semantically invalid lines anywhere in the file; it returns neither rejected-line counts nor errors ([source](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs#271-298)). This crash-recovery choice can hide evidence loss or tampering.
- The integration test named `concurrent_writers_no_corruption` explicitly allows fewer than the expected 500 entries and says entries “may be lost to interleaving” ([test source](https://docs.rs/crate/franken-evidence/0.4.9/source/tests/comprehensive.rs#167-239)). Multiple exporters are therefore unacceptable for a Company OS audit path.
- `flush()` calls only buffered writer flush, not `sync_all`; append-only behavior is a process convention, not filesystem immutability or tamper evidence ([export source](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs#164-188)). There is no file lock, transaction, hash chain, signature, or corruption receipt.

### Maturity, compatibility, and licensing

- The crate is pre-1.0 (`0.4.9`) and has changed rapidly since its first 2026 release; this argues for an exact version pin and schema compatibility tests ([official crates.io metadata](https://crates.io/api/v1/crates/franken-evidence); [0.4.9 package page](https://docs.rs/crate/franken-evidence/0.4.9)). Download counts are not proof of production adoption.
- The manifest declares Rust edition 2024 and no `rust-version`, while HSM-II's root manifest declares edition 2021 and MSRV 1.84 ([crate manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig#1-17); [HSM-II `Cargo.toml`](../../Cargo.toml)). Edition 2024 requires a newer toolchain than the declared HSM-II MSRV, so adoption requires an explicit MSRV decision.
- The declared license is the custom `LicenseRef-MIT-OpenAI-Anthropic-Rider`, and the published crate contains no LICENSE file ([manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig#1-17); [published source root](https://docs.rs/crate/franken-evidence/0.4.9/source/)). That is **not a routine MIT dependency approval**. Legal/maintainer review of the exact rider text and redistribution/use implications is a blocking prerequisite; the package artifact alone does not provide enough text to resolve it.

## Smallest bounded shadow spike

Do not change production persistence or routing. Time-box an eval-only spike around one decision family (prefer model selection or Flywheel near-tie selection):

1. Clear the license rider and decide whether raising the workspace MSRV is acceptable. If either fails, stop and borrow only the generic design ideas through an independently authored Company OS schema.
2. Define `CompanyOsDecisionEvidenceV1`, an outer envelope containing tenant, task/run/decision, actor/principal, causation/correlation, model/prompt/policy versions, ordered candidate labels, source/artifact digests, calibration method/window/sample count, and an embedded 0.4.9 `EvidenceLedger`.
3. Feed it only frozen, pre-decision fixtures whose posterior, losses, calibration, fallback, and feature weights have explicit documented origins. Refuse missing or fabricated values. Pin `franken-evidence = "=0.4.9"` in the isolated spike.
4. Validate before append; write through a single owner to a disposable eval artifact; hash and register that artifact through existing Company OS validation-proof machinery. Count and fail on every rejected/skipped record. Do not use the crate's JSONL as canonical persistence.
5. Render level 0 and Markdown/HTML cards for the quality cockpit and compare them with the existing raw recommendation/receipt for operator usefulness. No runtime decision may consume the shadow output.

### Go criteria

- License and MSRV are explicitly approved.
- Every probability, loss, calibration, and attribution value is reproducible from recorded pre-decision inputs; candidate labels exactly match posterior order.
- The Company OS envelope round-trips with stable schema/version tests and retains all existing provenance, receipt, and artifact-digest links.
- Invalid records are rejected before persistence; the spike reports zero silent drops and demonstrates deterministic render/replay from the Company OS artifact.
- Operators find the card materially clearer than existing score components without hiding constraints, refusal reasons, or raw evidence.

### No-go criteria

- Adoption requires treating a heuristic score as probability/loss, accepting self-asserted calibration, or dropping Company OS provenance fields.
- The JSONL exporter would become canonical, concurrent, or security/audit-sensitive storage.
- The crate would replace governance events, receipts, validation proofs, Postgres event streams, replay/drift checks, or separate-verifier gates.
- The custom license rider or Rust 1.84 compatibility remains unresolved.

## Recommendation

**No-go for direct Company OS dependency or ledger replacement. Conditional go for a test-only shadow spike after license/MSRV clearance.** The product idea worth adopting is a compact, validated, renderable decision-explanation object. Company OS should keep ownership of identity, provenance, authority, verification, durable persistence, receipts, replay, and promotion—and treat any Franken record as one diagnostic artifact inside that stronger system.
