# Anti-Rust-Slop: research and implementation design

Date: 2026-08-16

Upstream studied: [`dmmulroy/anti-slop` at `446268e`](https://github.com/dmmulroy/anti-slop/tree/446268e5d15baa968eaec669ff65358d36ae6259)

Status: design recommendation, not an implemented or verified tool

## Executive finding

Yes: the anti-slop model can be adapted usefully for Rust, but it should not be a line-by-line port of the TypeScript rules. The valuable upstream pattern is a **vendored, inspectable policy pack plus an agent installation skill**, with named checks, focused rule tests, a central registry, deterministic CI, and an explicit invitation for each repository to tune the vendored policy. The Rust version should keep that delivery model while delegating semantic checks to the Rust compiler, rustfmt, Clippy, Cargo, and rustdoc before adding any custom analyzer. [U1][U2][U3][U5][U7]

The proposed product is `anti-rust-slop`, defined narrowly as a system that rejects low-evidence Rust changes: code that evades the type system, hides unfinished work, adds unjustified unsafe or lint suppression, erases useful domain/error information, or claims completion without proportionate compile/test/doc evidence. It must not become a taste enforcer. The API Guidelines explicitly say they are recommendations rather than a mandatory standard, and Clippy warns that its `restriction` lints are not intended to be enabled wholesale and can conflict with one another. [R4][R27]

The design therefore has two channels:

1. **Gates**: reproducible, tool-backed facts that may block a change.
2. **Review signals**: contextual evidence that prompts an agent or reviewer to inspect a choice but does not fail CI by itself.

That distinction is the core false-positive control.

## What upstream actually does

### Mechanism

- Upstream is a repository-local Oxlint JavaScript plugin. `src/index.ts` registers fifteen named AST rules through `@oxlint/plugins`; its package script runs lint, per-rule tests, TypeScript type checking, and a synchronization check. [U2][U5]
- Each rule owns a diagnostic and, where needed, scope/name resolution logic. Tests use Oxlint's `RuleTester` with explicit valid and invalid fixtures; this is more valuable than merely grepping source text. [U6]
- The canonical `src/` tree is copied into the install skill's assets. A sync script and CI fail when the canonical and vendored copies diverge. [U5][U7]
- The install skill inspects the target repository, copies rather than remotely loads the plugin, refuses an existing destination unless explicitly forced, merges configuration, installs compatible tooling, runs checks, and reports remaining findings. [U3][U4]
- The README says the project is intentionally vendored: adopters should read and alter the rules to match their standards. It is not presented as a universal style standard. [U1]

### Extension points worth preserving

| Upstream seam | Rust adaptation |
|---|---|
| One rule registry | One policy manifest mapping rule IDs to commands/lints, severity, scope, rationale, and source |
| Per-rule valid/invalid fixtures | Small Rust fixture crates covering accepted and rejected code, target kinds, features, and exception behavior |
| Oxlint semantic AST | rustc/Clippy semantic diagnostics first; a custom stable analyzer only for gaps |
| Vendored plugin | Vendored `tools/anti-rust-slop/` policy/runner owned by the adopting repository |
| Install agent skill | `install-anti-rust-slop` skill that detects Cargo layout, MSRV/toolchain, existing lint policy, generated code, and feature matrix |
| Config merge | Merge `[workspace.lints]`, `clippy.toml`, toolchain components, CI commands, and package-level `lints.workspace = true` |
| Copy synchronization | A source-to-skill asset sync check, if this is published as a reusable skill |
| Oxlint JSON diagnostics | Normalized rustc JSON diagnostics plus command/toolchain/feature evidence [R19][R20] |

### What should not be copied

- Do not translate TypeScript rules mechanically. Rust has no equivalent of `unknown`, type assertions, runtime `typeof`, or structural dictionary widening; the compiler already rules out many analogous failures.
- Do not make all opinionated checks errors. Some upstream rules, such as banning all module mocks or broad naming terms, encode a team's architecture preferences rather than language correctness. Rust's equivalent choices are similarly contextual.
- Do not build the first version on unstable `rustc_private` internals. A stable Cargo subcommand orchestrating official tools is easier to install and maintain; broadly useful missing semantic lints can later be proposed to Clippy.
- If upstream skill/script text is copied, retain its MIT license and attribution. [U8]

## Definition and taxonomy of Rust slop

“Slop” here means **implementation that has less evidence, precision, or operational clarity than the task requires**. It does not mean “code another engineer would format differently.” rustfmt and the official Style Guide should settle formatting, while architecture choices remain contextual. [R2][R3]

### Objective checks: eligible to gate

| Rule family | Observable condition | Suggested default | Official basis |
|---|---|---:|---|
| `format` | `cargo fmt --all -- --check` reports a diff | error | rustfmt is the canonical automated formatter and documents CI checking. [R2][R3] |
| `compile` | selected workspace/package/target/feature set fails `cargo check` | error | Cargo check compiles without final code generation and reports compiler errors. [R16] |
| `clippy-baseline` | pinned-toolchain Clippy emits configured correctness/suspicious/style/complexity/perf findings | error after baseline | Clippy defines lint groups and command-line lint levels. [R4][R5][R7] |
| `unfinished-code` | `todo!`, `unimplemented!`, or `dbg!` remains in owned production scope | error; tests/examples configurable | Clippy exposes `todo`, `unimplemented`, and `dbg_macro` lints. [R5] |
| `unsafe-contract` | unsafe block lacks a specific safety comment, unsafe function lacks safety documentation, or forbidden unsafe is present | error within declared crate policy | Unsafe syntax acknowledges proof obligations; it does not make the operation sound. Clippy provides `undocumented_unsafe_blocks` and `missing_safety_doc`. [R5][R10][R11] |
| `unsafe-in-unsafe-fn` | unsafe operation is not inside an explicit unsafe block | error | `unsafe_op_in_unsafe_fn` keeps the call site's proof boundary explicit. [R10][R22] |
| `lint-evasion` | a new `allow` lacks a reason, has unnecessarily broad scope, or an expected lint no longer fires | error for reason/staleness; scope review | rustc supports lint levels and `#[expect]`; Clippy provides `allow_attributes_without_reason`. [R5][R9] |
| `must-use` | a must-use result is discarded | error | rustc's `unused_must_use` lint identifies ignored results whose value is expected to be used. [R8][R9] |
| `tests` | selected unit/integration/doctest command fails | error | Cargo defines target selection and doctest behavior for `cargo test`. [R12][R23] |
| `rustdoc` | documentation build fails or intra-doc links are broken | error for public library surfaces | Cargo builds docs; rustdoc defines documentation lints such as broken intra-doc links. [R13][R14] |
| `lock/reproducibility` | an application/locked workspace cannot run required commands with `--locked` | error where lockfile policy applies | Cargo documents `--locked`; libraries and applications may intentionally have different lockfile policies. [R12][R16] |
| `diagnostic-integrity` | runner hides a failed command, truncates away the cause, or reports a skipped check as passed | error | This is a tool contract: the normalized result must preserve command exit status and rustc diagnostics. [R20] |

“Objective” means the observation is reproducible, not that every observation is universally forbidden. For example, the presence of `unsafe` is objective; whether a crate may use unsafe is a declared profile decision.

### Contextual checks: review signals, not universal gates

| Signal | Why it can indicate slop | Why it cannot be universally banned |
|---|---|---|
| `unwrap` / `expect` / `panic` in non-test code | May erase a recoverable failure path or leave a production crash | Panics are appropriate for violated internal invariants, examples, and some initialization paths; Rust's Book asks authors to choose based on whether recovery is possible and to document contracts. [R15] |
| Repeated `.clone()`, `to_owned`, `Arc`, `Mutex`, `Box`, or `'static` changes | May be an agent escaping ownership/lifetime design without understanding it | Ownership, shared state, trait objects, and stable addresses are often the correct design; `redundant_clone` can gate only the provably redundant cases. [R5] |
| Primitive/stringly domain values | Newtypes or enums may preserve invariants and make invalid states harder to express | Boundary protocols and intentionally generic libraries sometimes require strings or maps; type choice depends on the owner contract. [R1] |
| `Box<dyn Error>`, `anyhow`, or conversion to strings at a public boundary | May erase structured errors callers need | Applications often benefit from context-rich erased errors; reusable libraries more often need stable typed errors. API surface is decisive. [R1] |
| Large functions, enums, type signatures, or argument lists | Can reveal mixed responsibilities or missing domain objects | FFI, generated code, data-oriented layouts, builders, parsers, and state machines can justify them. Clippy thresholds are prompts, not architecture proofs. [R5][R6] |
| Trait/dynamic-dispatch proliferation | Can be speculative abstraction added to satisfy a hypothetical future | Real substitution seams, plugin boundaries, testing, and code-size tradeoffs can justify it. Count alone is not evidence. |
| Mocks/fakes | Over-mocking can test implementation choreography instead of behavior | Deterministic unit tests sometimes require fakes; integration boundaries and cost determine the right seam. [R23] |
| Async locks, blocking work, detached tasks | May cause deadlocks, starvation, leaks, or lost cancellation | Some guards are async-aware and some workloads are intentionally isolated; Clippy's `await_holding_lock` is a strong signal but still requires type/runtime context. [R5] |
| New dependencies/features | Can add compile time, supply-chain surface, duplicate capabilities, or accidental defaults | A well-maintained crate may be safer and clearer than bespoke code. Cargo features are intended to be additive, but real workspaces can require an explicit feature matrix. [R18] |
| Public API naming/module layout | Inconsistent APIs create friction and semantic-versioning risk | Domain vocabulary can override generic preferences. Review against the Rust API Guidelines rather than a private naming aesthetic. [R1] |
| Comments/doc volume | Generated prose may restate code without preserving decisions | Safety invariants, public contracts, panic/error behavior, and surprising constraints do require documentation. Signal is information value, not line count. [R1][R11][R14] |

### Not “slop” by itself

- Compiler errors during an in-progress edit.
- A Clippy `pedantic`, `nursery`, or `restriction` finding that the project has not adopted.
- An `allow` with narrow scope, a concrete reason, and a test or invariant that makes the exception reviewable.
- Unsafe code with a valid need and audited safety invariants.
- Imperative code, loops, indexing, allocation, cloning, or dynamic dispatch when evidence supports the tradeoff.
- Code that differs from a reviewer's personal preferred pattern but meets the owner contract, Rust's safety requirements, and project policy.

## Ideal Rust behavior for coding agents

These are candidate operating rules, not language laws.

1. **Discover the build contract first.** Read the nearest agent instructions, workspace manifests, `rust-version`, toolchain pin, lint configuration, feature declarations, target kinds, generated/vendored boundaries, and repository-specific Cargo wrapper before editing. Cargo makes MSRV, features, targets, and workspace scope part of the build contract. [R18][R21]
2. **State the affected package/targets/features.** Do not use `--all-features` reflexively: verify that features are additive/compatible or run the repository's explicit matrix. [R18]
3. **Model invariants in types at owned boundaries.** Prefer owner-defined structs/enums/newtypes and validated constructors when they prevent invalid states; avoid converting structured values to strings/maps and reconstructing them later. Apply the API Guidelines to public surfaces. [R1]
4. **Let ownership errors teach the design.** Before adding clones, global/shared ownership, interior mutability, `'static`, or boxing, identify the actual owner and lifetime. Use Clippy for provably redundant clones, and treat the rest as a reasoned tradeoff rather than a count-based failure. [R5]
5. **Make failures explicit.** Propagate recoverable errors with useful context; reserve panic/unwrap/expect for demonstrated invariants or unrecoverable contracts, and document public panic behavior. [R1][R15]
6. **Keep unsafe proof local.** Minimize unsafe scope; put each unsafe operation in an explicit block; write a nearby `SAFETY:` explanation of the invariant and why it holds; document a public unsafe function's caller obligations under `# Safety`. Run targeted dynamic checking such as Miri when the code is in its supported scope, but do not treat one Miri run as a soundness proof. [R5][R10][R11][R22][R24][R25]
7. **Do not launder diagnostics.** Never add `allow`, broad boxing, cloning, casts, dummy defaults, ignored results, or weaker types merely to make a check green. Fix the cause or record the smallest justified exception with a reason. Prefer `#[expect(..., reason = "...")]` when the lint is deliberately expected so stale exceptions can surface. [R9]
8. **Test behavior at the right boundary.** Reproduce bugs with a failing focused test when practical; use unit tests for local invariants, integration tests for public behavior, and doctests for public examples. Do not claim a filter tested code until the output shows tests actually ran. [R12][R23]
9. **Validate proportionately and faithfully.** At minimum run format checking plus the narrow compile/test command for changed Rust. Run workspace/target/feature Clippy, broader tests and separate doctests, rustdoc, a code-generating build/release lane, Miri, or platform matrices when the risk warrants them. `cargo check` is fast but explicitly skips final code generation, so it cannot replace every build. Report every command, scope, skip, warning, and failure accurately. [R12][R16]
10. **Protect public compatibility.** For exported libraries, check naming, common traits, conversions, error semantics, documentation, panic behavior, safety contracts, extensibility, and SemVer-sensitive surface changes against the Rust API and Cargo compatibility guidance. [R1][R26]
11. **Prefer minimal, reviewable change.** Avoid unrelated refactors, dependency additions, feature expansion, and public API growth unless they are necessary for the requested outcome.
12. **Preserve repository-specific exceptions.** Existing thresholds and test allowances may encode measured costs. Tighten them through a reviewed ratchet with evidence, not by silently replacing configuration.

## Recommended architecture

```text
install-anti-rust-slop skill
        |
        v
vendored tools/anti-rust-slop/
  policy.toml        rule IDs, profiles, severities, scopes, source links
  run                stable orchestrator / Cargo subcommand
  fixtures/          pass/fail crates and expected diagnostics
  README + LICENSE
        |
        +--> cargo fmt / rustfmt
        +--> cargo check + rustc JSON
        +--> cargo clippy + rustc JSON
        +--> cargo test
        +--> cargo doc + rustdoc lints
        +--> optional profile tools (Miri, feature/platform matrix)
        |
        v
normalized evidence.json + human summary
  hard gates | advisory signals | justified exceptions | skipped scope
```

### Components

1. **Installation skill.** Detect Cargo workspace topology via metadata, preserve existing policy, identify MSRV/toolchain and project wrappers, copy assets, offer a dry-run diff, refuse overwrite by default, then run an explicitly selected baseline. This mirrors upstream's safest extension point. [U3][U4][R19]
2. **Stable runner.** Prefer a small executable named `cargo-anti-rust-slop` (invoked as `cargo anti-rust-slop`) or a repository script. Cargo officially supports external subcommands. It should orchestrate existing tools, not link to rustc internals. [R17]
3. **Policy manifest.** Every rule has: stable ID, category, `gate|advisory`, default level, applicable profiles, command/lint source, rationale, exceptions, and official source URL. Profiles should include at least `library`, `application`, `proc-macro`, `ffi/unsafe`, `test/example`, and `generated/vendor`.
4. **Diagnostic adapters.** Capture exact command, toolchain, packages, targets, feature set, exit code, and JSON diagnostics. Preserve stderr and explicitly represent `not-run`, `unsupported`, and `timed-out`; never convert them to pass. [R20]
5. **Exception contract.** Use narrow `#[expect]` or `#[allow(..., reason = "...")]`, configuration entries with file/profile scope, owner, rationale, and optional expiry. An exception is evidence, not invisibility. [R9]
6. **Fixture corpus.** Each hard rule needs minimal compile/pass and fail fixtures, including legitimate counterexamples. Test the runner itself for partial failures and skipped commands, like upstream tests both valid and invalid cases. [U6]
7. **Optional custom analysis.** Add only after native-tool coverage and measured corpus evidence. A syntactic analyzer must label uncertain findings advisory; a semantic lint that is generally valid should be proposed upstream to Clippy. Miri remains an optional dynamic signal for unsafe code, not a universal gate. [R24]

## Phased implementation

### Phase 0 — policy discovery and baseline

- Inventory the target repository's toolchain/MSRV, Cargo wrappers, workspace members/exclusions, targets, feature combinations, CI, generated/vendor code, lint attributes, and current diagnostics.
- Classify every proposed rule as gate or advisory before enabling it.
- Record existing findings without changing source. Establish a reviewed baseline so adoption does not trigger a mass lint-cleanup refactor.

Exit: a policy document and fixture plan; no code is blocked yet.

### Phase 1 — skill and native gate runner

- Implement the vendored install skill and stable runner.
- Run rustfmt, check, Clippy, focused tests, and rustdoc using target-repository commands.
- Normalize evidence and fail faithfully on command failure.
- Enable only formatting, compile, existing Clippy policy, selected unfinished-code/unsafe rules, and existing tests/docs as hard gates.

Exit: deterministic results on a pinned CI toolchain; idempotent dry-run installation; no custom AST.

### Phase 2 — workspace policy and exception hygiene

- Merge `[workspace.lints]` and package `lints.workspace = true` where appropriate.
- Add reasoned, narrow lint exceptions and a baseline/ratchet mechanism.
- Add explicit profiles for production vs tests/examples, public libraries, generated code, FFI, and intentionally unsafe crates.
- Add feature/platform matrices based on real supported combinations rather than a blind universal command.

Exit: zero unexplained hard-gate findings in owned changed code; every suppression is reviewable.

### Phase 3 — advisory Rust-quality review

- Emit non-blocking signals for panic paths, clone/ownership escape patterns, type erasure, large/complex interfaces, async lock/blocking risks, mock-heavy tests, and dependency/feature growth.
- Require the agent to answer each signal with either a change or a concrete justification; measure reviewer acceptance/rejection.
- Promote a signal to a gate only after fixture coverage, low false-positive evidence, and a stable semantic detector exist.

Exit: measured precision/recall on representative changes, with no automatic blocking from unproven heuristics.

### Phase 4 — custom or upstream semantic rules

- Implement only gaps with demonstrated value.
- Prefer Clippy contributions for broadly valid lints; keep domain rules repository-local.
- Version rule behavior and migration notes. Re-baseline only through review.

Exit: each custom rule has pass/fail/counterexample fixtures, diagnostic stability tests, a source-backed rationale, and an explicit removal path.

## False-positive and misuse safeguards

- **No blanket Clippy restriction group.** Select individual restriction lints because Clippy documents that the group is not intended to be enabled as a whole. [R4]
- **Pinned gate toolchain.** `-D warnings` is reproducible only when Clippy/rustc are pinned and upgrades include lint cleanup; Clippy's CI documentation calls out this tradeoff. [R7]
- **Profiles, not one universal policy.** Tests/examples may allow print, panic, unwrap, or indexing; FFI and low-level crates may permit reviewed unsafe; generated/vendor code is excluded by declared ownership, not a broad dot-directory ignore.
- **Feature matrix, not reflexive `--all-features`.** Treat all-features as valid only when combinations are supported. Record each tested feature set. [R18]
- **Changed-code rollout.** Baseline legacy findings, block new findings in touched/owned scope, then ratchet deliberately. Do not make adoption contingent on a repository-wide rewrite.
- **Reasoned local exceptions.** Require lint ID, smallest possible scope, concrete reason, and preferably `#[expect]` so obsolete suppressions are detectable. [R9]
- **Advisories cannot block.** Counts of clone/Arc/Mutex/Box, function size, traits, mocks, comments, or dependencies are evidence requests only.
- **No silent autofix.** rustfmt is deterministic formatting; other machine suggestions must be reviewed. Clippy notes that `--fix` applies suggestions, but applicability does not prove the design is appropriate. [R4]
- **Generated diagnostics remain visible.** The runner reports excluded profiles and skipped commands, exact exit codes, and truncated-output locations. A failed or unrun check is never “pass.”
- **Public API vs application policy.** Missing public docs and typed stable errors are stronger library concerns; contextual error aggregation and CLI output are application concerns. [R1][R14]
- **Tool limits are explicit.** Clippy and Miri increase evidence but do not prove absence of logic bugs, races, undefined behavior, or API-design problems. [R5][R24]

## Concrete starter configuration

This is a conservative template to merge, not overwrite. `<PINNED_TOOLCHAIN>` and the supported feature matrix must be discovered from the target repository.

```toml
# rust-toolchain.toml
[toolchain]
channel = "<PINNED_TOOLCHAIN>"
profile = "minimal"
components = ["clippy", "rustfmt"]
```

```toml
# Root Cargo.toml
[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"
unused_must_use = "deny"

[workspace.lints.clippy]
# Broad groups run first; named policy rules below override them.
all = { level = "warn", priority = -1 }
dbg_macro = "deny"
todo = "deny"
unimplemented = "deny"
undocumented_unsafe_blocks = "deny"
missing_safety_doc = "deny"
allow_attributes_without_reason = "deny"

# Review signals initially. Promote only with corpus evidence and project policy.
unwrap_used = "warn"
expect_used = "warn"
panic = "warn"
redundant_clone = "warn"
await_holding_lock = "warn"
```

Each participating member merges:

```toml
[lints]
workspace = true
```

Cargo defines workspace lint inheritance; Clippy defines its groups and configurable lint behavior. Verify exact lint availability on the pinned toolchain before committing configuration. [R4][R5][R6][R8]

Conservative CI command set:

```bash
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --all-targets --locked
cargo test --workspace --doc --locked
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
```

Adjust package, target, and feature selection to the repository's supported matrix. `--all-targets` can compile examples/benches with extra system requirements and does **not** include doctests, which is why the doc-test command is separate; `--all-features` is deliberately absent until compatibility is established. Add an actual build/release command in release CI because `cargo check` omits final code generation. Cargo's command references define these selectors and doctest behavior. [R12][R13][R16][R18]

Suggested rule profiles:

```toml
# tools/anti-rust-slop/policy.toml (proposed schema)
[policy]
baseline = "anti-rust-slop-baseline.json"
changed_code_only = true

[profiles.production]
deny = ["format", "compile", "clippy-baseline", "unfinished-code",
        "unsafe-contract", "lint-evasion", "must-use"]
advise = ["panic-path", "ownership-escape", "type-erasure",
          "async-boundary", "complex-interface", "dependency-growth"]

[profiles.test]
inherit = "production"
allow = ["print", "unwrap", "expect", "panic", "dbg"]

[profiles.unsafe_core]
inherit = "production"
unsafe = "allowed-with-contract"

[profiles.generated]
gate = false
reason = "Generated output is checked at its generator/source contract."
```

## Candidate install skill text

```markdown
---
name: install-anti-rust-slop
description: Install or tune a vendored Rust quality policy that uses rustfmt,
  rustc, Clippy, Cargo tests, and rustdoc; distinguish hard evidence gates from
  contextual review signals. Use for anti-slop Rust setup or migration.
---

1. Read repository instructions and inspect the dirty tree. Preserve unrelated work.
2. Discover workspace members/exclusions, rust-version/toolchain, Cargo wrapper,
   targets, supported feature combinations, CI, existing `[workspace.lints]`,
   clippy/rustfmt config, generated/vendor paths, and unsafe/FFI crates.
3. Produce a dry-run install/config diff. Never overwrite an existing policy pack
   or replace thresholds/allowances without review.
4. Copy the vendored runner, policy, fixtures, README, and license.
5. Merge native lint configuration. Do not enable Clippy's entire `restriction`,
   `pedantic`, `nursery`, or `cargo` groups. Select named lints with rationale.
6. Baseline existing findings. Hard-gate deterministic native-tool failures;
   emit clone/ownership/error/complexity/mock/dependency observations as advisory.
7. Require narrow, reasoned exceptions; prefer `#[expect]` when a lint is
   intentionally triggered. Do not launder findings with casts, clones, boxing,
   weaker types, ignored results, or broad allows.
8. Run the repository's format, focused compile/test, Clippy, and documentation
   commands in the discovered target/feature scope. Preserve exact outputs.
9. Report copied/changed files, toolchain, commands and scope, passes, failures,
   warnings, skipped checks, baseline findings, and justified exceptions.
```

## Candidate repository rules for Rust-editing agents

```markdown
- Before Rust edits, identify the affected package, targets, features, MSRV/toolchain,
  nearest instructions, and repository Cargo wrapper.
- Treat rustfmt/compiler/test failures and configured Clippy/rustdoc diagnostics as
  evidence. Never report an unrun or failed check as passed.
- Do not add `allow` merely to green a check. Use the narrowest scope and a concrete
  reason; prefer `expect` for an intentional diagnostic.
- Do not solve borrow/lifetime errors by reflexively cloning, boxing, leaking,
  globalizing, or adding Arc/Mutex. State the owner/lifetime need first.
- Keep unsafe blocks small. Document the invariant for every unsafe block and the
  caller obligations of every unsafe function; use the crate's declared unsafe policy.
- Use panic/unwrap/expect only for a demonstrated invariant or unrecoverable contract;
  return useful errors for recoverable failures and document public panic behavior.
- Model owned domain invariants with precise types and validated boundaries. Do not
  erase structured values/errors and reconstruct them later without a stated reason.
- Add focused behavioral regression coverage. Use unit, integration, and doctests at
  their appropriate boundary; confirm the test command actually selected tests.
- Run format plus focused compile/test after edits, then broader Clippy/docs/workspace
  checks in proportion to risk and according to the supported feature matrix.
```

## Acceptance criteria

### Installer and preservation

- Dry run shows every proposed file/config/CI change.
- Existing destination causes a safe refusal unless an explicit reviewed migration path is chosen.
- Re-running after installation is idempotent.
- Existing package manager, Cargo wrapper, workspace exclusions, lint levels, comments, thresholds, test allowances, and unrelated changes are preserved.
- Copied upstream material retains license and attribution. [U8]

### Rule correctness

- Every hard rule has at least one rejected fixture, one accepted fixture, and one legitimate counterexample or documented non-applicability case.
- Fixture coverage includes library, binary, test/example, proc-macro where relevant, FFI/unsafe, generated/vendor exclusion, workspace inheritance, and supported feature combinations.
- The selected pinned toolchain recognizes every configured lint.
- The runner distinguishes gate failures, advisory findings, allowed baseline findings, justified exceptions, unsupported checks, timeouts, and checks not run.
- A stale `#[expect]` is surfaced; a broad/new allow without a reason is rejected under the adopted profile. [R9]

### Evidence integrity

- Output records runner/policy version, toolchain, exact command, working package, targets, features, platform, exit code, and unmodified diagnostic payload or artifact pointer.
- Simulated rustfmt, Cargo, Clippy, test, and rustdoc failures all produce a nonzero gate result without suppressing later independent evidence where CI policy permits it.
- No success summary is possible when a required check failed or did not run.
- JSON output is deterministic apart from declared timestamps/paths, and the human summary is derived from the same result model.

### False-positive bar

- No advisory category blocks CI.
- No entire Clippy `restriction`, `pedantic`, `nursery`, or `cargo` group is enabled without an item-by-item adoption review. [R4]
- Production/test, library/application, generated/vendor, and unsafe/FFI profiles demonstrably differ where policy requires.
- A pilot on representative historical changes records which advisories reviewers accepted, rejected, or waived. Promotion to a gate requires a semantic detector and agreed precision target.
- Toolchain upgrades occur in an explicit change that shows new/removed diagnostics and baseline migration. [R7]

### Useful outcome

- A clean, representative Rust change passes format, selected compile targets, configured Clippy gates, focused tests, and applicable rustdoc checks.
- Seeded bad changes—unfinished macro, undocumented unsafe block, discarded must-use result, unexplained allow, formatting drift, failing test, and broken intra-doc link—are detected in their declared profiles.
- Seeded legitimate cases—test panic/unwrap, reviewed unsafe/FFI, justified narrow lint exception, supported dynamic dispatch/shared ownership, and excluded generated code—do not become unexplained hard failures.
- Runtime overhead is measured against the existing CI pipeline; fast local and comprehensive CI modes are separate.

## Fit with this repository

The current repository already demonstrates why merging and profiles matter:

- The root manifest declares a Rust 1.84 MSRV, a multi-crate workspace, explicit exclusions, many optional features, and target-specific requirements. A blind `--all-features --all-targets` rule would not be evidence-based. See [`Cargo.toml`](../../Cargo.toml).
- [`clippy.toml`](../../clippy.toml) deliberately permits unwrap/expect/indexing/panic/print/dbg in tests and records measured argument/type-complexity thresholds. An installer must preserve these decisions and propose ratchets separately.
- CI pins a Clippy toolchain and denies warnings for selected library/binary targets, while other jobs use stable and repository-specific scopes. See [`.github/workflows/ci-cognitive-infra.yml`](../../.github/workflows/ci-cognitive-infra.yml).
- The repository's [`scripts/cargo-reliable.sh`](../../scripts/cargo-reliable.sh) owns sandbox/macOS build settings. The anti-rust-slop runner should call or configure that wrapper instead of bypassing it.
- The canonical agent instructions already require faithful reporting, focused Rust commands, shared-tree safety, and post-edit drift checking. An anti-rust-slop pack should consolidate machine-readable evidence around those contracts rather than introduce a competing execution path.

A suitable first experiment here is therefore Phase 0 plus a read-only Phase 1 runner. Do not rewrite the existing Clippy thresholds or enable new workspace-wide denial groups during the experiment.

## Primary sources

### Upstream anti-slop

- **[U1]** [README: vendoring model, installation, rules](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/README.md)
- **[U2]** [Plugin registry](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/src/index.ts)
- **[U3]** [Install skill](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/skills/install-anti-slop/SKILL.md)
- **[U4]** [Install script and overwrite refusal](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/skills/install-anti-slop/scripts/install.mjs)
- **[U5]** [Package scripts and pinned tooling](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/package.json)
- **[U6]** [Representative valid/invalid rule fixtures](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/src/rules/no-object-parameters.test.ts)
- **[U7]** [Upstream CI](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/.github/workflows/ci.yml)
- **[U8]** [MIT license](https://github.com/dmmulroy/anti-slop/blob/446268e5d15baa968eaec669ff65358d36ae6259/LICENSE)

### Official Rust sources

- **[R1]** [Rust API Guidelines checklist](https://rust-lang.github.io/api-guidelines/checklist.html)
- **[R2]** [Rust Style Guide](https://doc.rust-lang.org/style-guide/)
- **[R3]** [rustfmt: checking formatting in CI](https://github.com/rust-lang/rustfmt#checking-style-on-a-ci-server)
- **[R4]** [Clippy usage and lint groups](https://doc.rust-lang.org/clippy/usage.html)
- **[R5]** [Clippy lint index](https://rust-lang.github.io/rust-clippy/master/index.html)
- **[R6]** [Clippy configuration](https://doc.rust-lang.org/clippy/configuration.html)
- **[R7]** [Clippy continuous integration guidance](https://doc.rust-lang.org/clippy/continuous_integration/index.html)
- **[R8]** [Cargo manifest lint configuration and workspace inheritance](https://doc.rust-lang.org/cargo/reference/manifest.html#the-lints-section)
- **[R9]** [rustc lint levels, `allow`, `expect`, and command-line levels](https://doc.rust-lang.org/rustc/lints/levels.html)
- **[R10]** [Rust Reference: the `unsafe` keyword and obligations](https://doc.rust-lang.org/reference/unsafe-keyword.html)
- **[R11]** [Rustonomicon: working with unsafe](https://doc.rust-lang.org/nomicon/working-with-unsafe.html)
- **[R12]** [`cargo test` reference](https://doc.rust-lang.org/cargo/commands/cargo-test.html)
- **[R13]** [`cargo doc` reference](https://doc.rust-lang.org/cargo/commands/cargo-doc.html)
- **[R14]** [rustdoc lints](https://doc.rust-lang.org/rustdoc/lints.html)
- **[R15]** [The Rust Programming Language: when to panic and when to return `Result`](https://doc.rust-lang.org/book/ch09-03-to-panic-or-not-to-panic.html)
- **[R16]** [`cargo check` reference](https://doc.rust-lang.org/cargo/commands/cargo-check.html)
- **[R17]** [Cargo external subcommands](https://doc.rust-lang.org/cargo/reference/external-tools.html#custom-subcommands)
- **[R18]** [Cargo features, including feature unification/additivity guidance](https://doc.rust-lang.org/cargo/reference/features.html)
- **[R19]** [`cargo metadata` reference](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html)
- **[R20]** [rustc JSON diagnostic output](https://doc.rust-lang.org/rustc/json.html)
- **[R21]** [Cargo `rust-version` field](https://doc.rust-lang.org/cargo/reference/rust-version.html)
- **[R22]** [Rust 2024 Edition Guide: explicit unsafe blocks within unsafe functions](https://doc.rust-lang.org/edition-guide/rust-2024/unsafe-op-in-unsafe-fn.html)
- **[R23]** [The Rust Programming Language: test organization](https://doc.rust-lang.org/book/ch11-03-test-organization.html)
- **[R24]** [Official Miri interpreter repository and limitations](https://github.com/rust-lang/miri)
- **[R25]** [Standard library developer policy for safety comments](https://std-dev-guide.rust-lang.org/policy/safety-comments.html)
- **[R26]** [Cargo SemVer compatibility guidance](https://doc.rust-lang.org/cargo/reference/semver.html)
- **[R27]** [Rust API Guidelines scope and non-mandatory status](https://rust-lang.github.io/api-guidelines/about.html)

## Bottom line

Build `anti-rust-slop` as a **Rust evidence policy pack**, not as an omnibus style linter. Keep upstream's vendored skill, central rule catalog, fixtures, safe installation, and CI synchronization. Use official tools for the first hard gates; keep architectural smells advisory; require narrow reasoned exceptions; and promote new gates only from measured repository evidence. That gives coding agents a strong Rust discipline without confusing personal taste with correctness.
