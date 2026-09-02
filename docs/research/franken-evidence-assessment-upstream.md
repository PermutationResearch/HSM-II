# `franken-evidence` 0.4.9: upstream assessment

**Assessment date:** 2026-08-31
**Scope:** published crate `0.4.9`, checked against the crate archive and its recorded upstream commit `9eb0600e6ef4d17633dff3dc43ad99c64e72adbe`. This is a source assessment, not legal advice.

## Bottom line

The useful part of `franken-evidence` is a small, opinionated **decision-evidence envelope**: record the action selected, posterior probabilities, expected losses for alternatives, calibration, whether a fallback fired, and influential features; validate the numeric invariants; then render or export the record. That vocabulary could improve Company OS admission, dispatch, delegation, policy, and refusal receipts by making “why this decision?” quantitatively inspectable.

The crate is **not an integrity or provenance ledger** in the strong sense. Its persistence layer is a local append-mode JSONL file with rotation. It has no event identity, actor/model/policy/input references, causal links, tenant/task correlation, cryptographic digest, signature, hash chain, durable transaction, access control, or database backend. Company OS should therefore treat it as a schema/UI reference or edge format, not replace its authoritative Postgres/event ledger with it. [Core schema](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/franken_evidence/src/lib.rs) · [Exporter](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/franken_evidence/src/export.rs)

There is also a blocking adoption issue: the published package uses `LicenseRef-MIT-OpenAI-Anthropic-Rider`. The repository license denies rights to OpenAI, Anthropic, their affiliates, and parties acting for their benefit or under their direction; its definition of use expressly includes executing, testing, analyzing, and incorporating the software into automated systems. Given Company OS's agent/provider context, do **not** add the crate or copy its implementation without counsel and, where applicable, express permission from the rightsholder. [Manifest](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/franken_evidence/Cargo.toml) · [License](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/LICENSE)

## What the crate actually provides

### Core abstraction and semantics

`EvidenceLedger` is one decision record, with compact Serde field names for JSONL:

| Meaning | Rust field | JSON key | Semantics |
|---|---|---:|---|
| time | `ts_unix_ms: u64` | `ts` | Unix time in milliseconds |
| producer | `component: String` | `c` | producing subsystem |
| selected decision | `action: String` | `a` | chosen action |
| predicted distribution | `posterior: Vec<f64>` | `p` | unlabeled probability vector |
| alternatives | `expected_loss_by_action: BTreeMap<String, f64>` | `el` | expected loss per named action |
| selected loss | `chosen_expected_loss: f64` | `cel` | loss attributed to the chosen action |
| calibration | `calibration_score: f64` | `cal` | scalar in `[0, 1]` |
| fallback disclosure | `fallback_active: bool` | `fb` | primary model versus fallback heuristic |
| explanation hints | `top_features: Vec<(String, f64)>` | `tf` | feature names and weights |

The builder requires timestamp, component, action, posterior, chosen expected loss, and calibration; fallback defaults to false, while the loss map and feature list can remain empty in the implementation. The builder documentation's claim that all fields except fallback are required is therefore broader than the code. The record's fields are public and serializable; deserialization is custom so it validates before returning a value. [Crate docs](https://docs.rs/franken-evidence/0.4.9/franken_evidence/) · [`lib.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs)

Validation checks:

- the posterior is nonempty, finite, nonnegative, and sums to one within `1e-6`;
- calibration is in `[0, 1]`;
- expected losses and chosen expected loss are finite and nonnegative;
- when the action-loss map is nonempty, it contains the chosen action and agrees with `chosen_expected_loss` within `1e-12`;
- feature weights are finite, and component/action are nonempty.

Using `BTreeMap` gives stable lexical ordering for the action-loss map. Rejection of non-finite feature weights is explicitly motivated by avoiding distinct values collapsing to the same downstream JSON/content hash, but the crate itself does not compute or store such a hash. [`EvidenceLedger::validate`](https://docs.rs/franken-evidence/0.4.9/franken_evidence/struct.EvidenceLedger.html#method.validate) · [`ValidationError`](https://docs.rs/franken-evidence/0.4.9/franken_evidence/enum.ValidationError.html)

### Persistence and replay

`JsonlExporter` opens a local file with OS append mode, buffers writes, emits a first-line `{"_schema":"EvidenceLedger","_version":"1.0.0"}` header, writes one compact JSON object per line, and rotates at a configurable approximate byte threshold (100 MiB by default). Rotation filenames use an injectable `RotationClock`, and collisions are disambiguated with numeric suffixes. `read_jsonl` reads the whole file, skips header/blank lines, deserializes and validates records, and silently drops lines that do not parse or validate. [`export.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs) · [`JsonlExporter`](https://docs.rs/franken-evidence/0.4.9/franken_evidence/export/struct.JsonlExporter.html) · [`read_jsonl`](https://docs.rs/franken-evidence/0.4.9/franken_evidence/export/fn.read_jsonl.html)

That is convenient for offline replay and crash-tolerant telemetry, but “append-only” here is a file-opening behavior, not tamper evidence or immutability. `flush()` only flushes the buffered writer; there is no exposed sync-to-disk guarantee. The reader also ignores the header version, accepts unknown future versions if their fields happen to deserialize, and drops corrupt/invalid lines anywhere in the file—not only a partial tail. The upstream integration tests explicitly allow losing entries under concurrent writers as long as recovered entries are valid. [`comprehensive.rs`, concurrent writer and schema tests](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/franken_evidence/tests/comprehensive.rs)

### Human-facing output

The renderer supplies:

- Level 0 plain and ANSI one-liners;
- Level 1 ANSI/plain summaries;
- Level 2 text cards with probability/loss/feature/calibration visuals;
- stateful Level 3 JSON plus a per-component diff from the previous record;
- inline-CSS HTML and GitHub-flavored Markdown cards.

The HTML path escapes strings. The Markdown path interpolates component, action, feature, and action names without Markdown escaping, so untrusted values can alter a PR/comment's structure. `DiffContext` is only an in-memory last-entry map, not a persisted causal history. [`render.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/render.rs) · [public API index](https://docs.rs/franken-evidence/0.4.9/franken_evidence/all.html)

### Dependency and platform profile

The runtime dependency surface is only `serde` (derive) and `serde_json`. There are no feature flags. Development dependencies are `proptest`, `tempfile`, and `insta`; unsafe code is forbidden. The package uses Rust edition 2024 and declares no explicit `rust-version`. Docs.rs built only the listed `x86_64-unknown-linux-gnu` target, which is build evidence rather than a stated portability restriction. [Cargo manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig) · [feature page](https://docs.rs/crate/franken-evidence/0.4.9/features) · [Docs.rs package page](https://docs.rs/crate/franken-evidence/0.4.9)

## Maturity signals

Positive signals:

- version `0.4.9`, published 2026-08-20, is the latest of 24 releases shown by Docs.rs between 2026-02-15 and 2026-08-20;
- the official crates.io API reported 273,408 total and 154,533 recent downloads on the assessment date, while the upstream commit API exposed 53 commits touching `franken_evidence` since its February introduction;
- Docs.rs reports 100% API documentation;
- the published source contains 100 `#[test]` cases across unit/integration files, including property tests, JSON round trips, renderer checks, rotation collisions, schema tolerance, and concurrency probes;
- `#![forbid(unsafe_code)]`, compact dependencies, deterministic-map choice, injected rotation time, and collision-safe rotated filenames show useful engineering care.

Caution signals:

- it remains pre-1.0 and changed rapidly (ten `0.4.x` releases in twelve days); release `0.2.0` is yanked;
- it has one crates.io owner listed and lives as a subdirectory of the unrelatedly named `asupersync` monorepo rather than a dedicated repository;
- there is no declared MSRV and no feature isolation;
- the local independent `cargo test --offline` probe for this assessment did **not run to completion**: the host failed while copying a build script with `No space left on device (os error 28)`. This report therefore does not claim the published tests passed in-session.

[Docs.rs release history](https://docs.rs/crate/franken-evidence/latest/menus/releases/franken_evidence/all.html) · [crates.io metadata API](https://crates.io/api/v1/crates/franken-evidence) · [upstream path commit API](https://api.github.com/repos/Dicklesworthstone/asupersync/commits?path=franken_evidence&per_page=100) · [0.4.9 API index and owner/dependency metadata](https://docs.rs/franken-evidence/0.4.9/franken_evidence/all.html) · [published VCS metadata](https://docs.rs/crate/franken-evidence/0.4.9/source/.cargo_vcs_info.json)

## Important limitations for Company OS

1. **Not a provenance graph.** It cannot identify the task/workspace/tenant/actor/model/prompt/policy/tool/run or evidence artifacts that produced the decision, and has no parent/causal links.
2. **Not tamper-evident.** No entry ID, canonical hash, previous hash, signature, Merkle root, seal, or external checkpoint exists.
3. **No authoritative durability.** Local JSONL, buffered flush, silent invalid-line skipping, and acknowledged concurrent-write loss are unsuitable for closeability, audit, billing, or refusal-accountability truth.
4. **Probabilities are under-specified.** Posterior indices have no labels; calibration has no method, population, sample window, or version; feature weights have no declared semantics. The docs call features “sorted by importance,” but neither the builder nor validation sorts or enforces that ordering.
5. **Schema evolution is permissive rather than governed.** The reader ignores header versions and unknown fields, and missing/invalid records disappear rather than returning structured diagnostics.
6. **Validation is bypassable at write time.** Public fields allow direct construction or post-build mutation, while `JsonlExporter::append` serializes without calling `validate`; validation is recovered only on read.
7. **Operational gaps.** No async API, backpressure, batching contract, database/object-store sink, query/index API, retention policy, encryption, authorization, redaction, or size/cardinality bounds.
8. **Rendering boundary risk.** Markdown output is not safe for arbitrary untrusted names without another escaping/sanitization layer.
9. **License risk is unusually material.** Direct dependency, vendoring, testing, or derivative implementation may be unavailable to relevant parties under the rider; get a legal/rightsholder decision before technical adoption.

## Sensible integration modes

### Recommended: adopt the evidence *concept*, strengthen it in Company OS's native ledger

Extend existing decision/refusal/gate event payloads with optional, versioned fields analogous to `candidate_actions`, `posterior_by_outcome`, `expected_loss_by_action`, `chosen_expected_loss`, `calibration`, `fallback`, and `feature_attributions`. Add what this crate lacks: event and task IDs, decision kind, actor/agent/model/policy versions, input/evidence artifact references, causal parents, reason code, content hash/signature, sensitivity/redaction metadata, and explicit schema-version handling. Keep Postgres/event transactions authoritative; generate concise/expanded Console cards from the stored record.

This preserves the best idea—quantified, inspectable decision rationale—without downgrading Company OS's existing ledger semantics or taking a dependency with a problematic license.

### Conditional: compatibility adapter at the edge

If Company OS must interoperate with FrankenSuite and legal permission is obtained, translate authoritative Company OS decision events into `EvidenceLedger` only at an export boundary. A sidecar JSONL file can support offline replay, and HTML/Markdown/text renderers can inform Console/PR prototypes. Never treat successful JSONL export as the authoritative receipt, and report dropped/invalid lines rather than silently accepting them.

### Not recommended: make `JsonlExporter` the system ledger

This would lose transactional correlation, queryability, provenance, refusal-receipt guarantees, concurrency reliability, and tamper evidence. The crate's own scope is closer to a decision trace DTO plus presentation/export helpers than to Company OS's governance ledger.

## Company OS fit

Company OS would benefit from the *decision-telemetry vocabulary*, but it already implements much of the hard substrate more rigorously:

| Company OS surface | Current state | Useful delta suggested by `franken-evidence` |
|---|---|---|
| Agent Flywheel selector | Persists the chosen task, bounded candidate slate, score components, feature digests, labeled propensities, policy/context hashes, fallback reason, and receipt-backed/censored outcomes in the same authoritative database flow. | Add explicitly versioned predicted outcome/loss semantics and cohort-bound calibration artifacts; do not replace the existing slate, propensity, lineage, or admission boundaries. |
| Flywheel dynamics | Already distinguishes observed outcomes from censored outcomes and labels counterfactual regret as score-only rather than observed outcome regret. | Compute Brier/log-loss/calibration and realized decision regret only after enough exact settled outcomes exist. |
| Outcome Radar | Exposes evidence references and five visible ranking factors (`impact`, `urgency`, `confidence`, `effort`, `risk`), then records accept/dismiss decisions through the canonical path. | This is the clearest gap: persist the alternative slate, labeled predicted outcomes, expected loss/utility, fallback reason, and later operator/business outcome so ranking confidence can be calibrated rather than remaining a heuristic scalar. |
| Workflow economics | Uses typed known/unknown values, units, provenance classes, source IDs, derivation references, formula versions, observation windows, confidence, and digests. | Preserve this richer evidence contract. A generic float-only evidence DTO would be a regression here. |
| Prompt/review/governance receipts | Bind exact inputs, artifacts, tenant/task/run identity, authorship, idempotency, and transactional state. | Optionally expose a common read-only decision card, but keep the existing domain ledgers authoritative. |

Local evidence:

- [`src/company_os/flywheel_dynamics/exploration_persistence.rs`](../../src/company_os/flywheel_dynamics/exploration_persistence.rs) seals candidate slates and persists feature digests, labeled propensities, policy/context hashes, fallback reason, and decision metadata transactionally.
- [`src/company_os/flywheel_dynamics.rs`](../../src/company_os/flywheel_dynamics.rs) explicitly distinguishes receipt-backed observed outcomes, censored outcomes, and score-only counterfactual regret.
- [`src/company_os/outcome_radar.rs`](../../src/company_os/outcome_radar.rs) has explainable ranking factors and evidence references but no calibrated decision/outcome envelope yet. This file is currently an untracked working-tree addition, so it is candidate integration evidence rather than committed-`HEAD` architecture.
- [`src/company_os/workflow_economics.rs`](../../src/company_os/workflow_economics.rs) already has the typed provenance, units, unknown-value, derivation, and versioning semantics that `franken-evidence` lacks.

### Dependency finding

Company OS does not directly depend on the crate, but `Cargo.lock` already resolves `franken-evidence 0.3.9`. The root manifest's optional `asupersync 0.3.9` feature brings it in through both `asupersync` and `franken-decision`; an in-session `cargo tree --features asupersync-runtime -i franken-evidence --locked` confirmed the path. Default-feature `cargo tree` did not include it, consistent with `asupersync` being optional. The user-linked latest crate is `0.4.9`, so the lockfile is also one minor line behind the assessed API.

- [`Cargo.toml`](../../Cargo.toml) declares `asupersync` as optional because of its nightly/toolchain floor.
- [`Cargo.lock`](../../Cargo.lock) contains `franken-evidence 0.3.9` and `franken-decision 0.3.9`.

Because `asupersync` itself imports and emits `franken_evidence::EvidenceLedger`, enabling that optional runtime feature is not merely retaining an inert lockfile entry. The rider therefore deserves an explicit dependency/license review even if Company OS never imports `franken-evidence` directly.

## Recommended bounded path

1. **Legal/dependency gate first.** Do not add, upgrade, vendor, copy, compile, test, or distribute the crate as a Company OS component until counsel/rightsholder permission resolves the rider. Audit the existing optional `asupersync-runtime` path separately.
2. **Define a native read model, not a new authority.** Introduce a Company OS-owned `company_os.decision_evidence.v1` projection over existing ledger data. Start by projecting already-sealed Flywheel decisions, which requires no new decision authority.
3. **Use labeled and provenance-bound fields.** Include company/decision/task/run IDs, decision kind, chosen action, complete/truncated candidate slate, `posterior_by_outcome` or labeled propensities, expected loss/utility by action with units, fallback reason, typed features with source IDs, policy/model/scorer versions, context/evidence digests, authorship, and sensitivity metadata.
4. **Treat calibration as a cohort artifact.** A per-decision scalar is not self-proving calibration. Bind calibration to a versioned scorer, observation window, cohort, sample count, artifact digest, and metrics such as Brier score/log loss/expected calibration error. Missing or unsettled outcomes remain censored, never zero or success.
5. **Instrument Outcome Radar next.** Persist its recommendation slate and later operator/business outcomes, render a concise/expanded decision card in the Console, and measure fallback rate, override/acceptance, calibration, and realized regret. Keep it advisory and route accepted work through existing admission/governance.

The acceptance gate should prove that the new projection is lossless with respect to its authoritative source IDs/digests, cannot authorize execution, labels every probability, rejects non-finite or unnormalized values, fails closed on missing calibration provenance, and keeps unknown/censored outcomes explicit.

## Primary sources

- [Rustdoc crate overview, 0.4.9](https://docs.rs/franken-evidence/0.4.9/franken_evidence/)
- [Rustdoc complete public API](https://docs.rs/franken-evidence/0.4.9/franken_evidence/all.html)
- [Published `lib.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/lib.rs)
- [Published `export.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/export.rs)
- [Published `render.rs`](https://docs.rs/crate/franken-evidence/0.4.9/source/src/render.rs)
- [Published integration tests](https://docs.rs/crate/franken-evidence/0.4.9/source/tests/comprehensive.rs)
- [Published manifest](https://docs.rs/crate/franken-evidence/0.4.9/source/Cargo.toml.orig)
- [Published VCS metadata](https://docs.rs/crate/franken-evidence/0.4.9/source/.cargo_vcs_info.json)
- [Upstream source at the published commit](https://github.com/Dicklesworthstone/asupersync/tree/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/franken_evidence)
- [Upstream license at the published commit](https://github.com/Dicklesworthstone/asupersync/blob/9eb0600e6ef4d17633dff3dc43ad99c64e72adbe/LICENSE)
- [Docs.rs release history](https://docs.rs/crate/franken-evidence/latest/menus/releases/franken_evidence/all.html)
- [Official crates.io metadata API](https://crates.io/api/v1/crates/franken-evidence)
- [Official upstream commits for the crate path](https://api.github.com/repos/Dicklesworthstone/asupersync/commits?path=franken_evidence&per_page=100)
