# Company OS script architecture: research review

**Research date:** 2026-09-03  
**Question:** How should a repository with roughly 114 Company OS-related scripts be organized?  
**Scope:** architecture boundaries, CLI/package design, test placement, dependency layering, and incremental migration.

## Executive conclusion

The sources do not establish that 114 scripts is inherently too many. They point to a different diagnosis: the repository needs explicit module boundaries, public interfaces, dependency rules, and test contracts. A large repository can work when its tooling and workflows make the structure legible; a small repository can still be unmaintainable when everything reaches into everything else.

**Recommendation for Company OS:** keep `scripts/` as a stable compatibility and command surface, but make the durable unit of ownership a **workflow capability/package**, not an individual script. Put reusable behavior behind typed package APIs or service/crate boundaries. Let Company OS manage the run—assignment, authority, budget, approval, retry, receipt, verification, and recovery—while the package performs bounded work.

The target is a modular monolith with explicit seams, not either one giant script or 114 independently deployed services.

## Repository context

The supplied `114 / 72 operational-helper / 42 test-contract / 101 top-level / 13 nested` breakdown is treated as the question’s working set. Its classification rule is not specified, so it should not be presented as a reproducible repository metric.

In the current checkout, using simple filesystem counts on 2026-09-03:

| Observation | Result | Method |
| --- | ---: | --- |
| All files below `scripts/` | 324 | `rg --files scripts` |
| Direct files below `scripts/` | 267 | `find scripts -maxdepth 1 -type f` |
| Nested files below `scripts/` | 57 | `find scripts -mindepth 2 -type f` |
| Filename matches for `company-os` or `company_os` | 128 | case-insensitive path filter; 105 hyphenated and 23 underscored |

These counts are not contradictory: “Company OS-related” is a semantic classification, while the last count is only a filename filter. Existing package-shaped areas include [`scripts/lib`](../../scripts/lib), [`scripts/meta-harness`](../../scripts/meta-harness), [`scripts/trace-router`](../../scripts/trace-router), [`services/company-os-*`](../../services), [`crates/company-os-*`](../../crates), and [`company-os-sdk/typescript`](../../company-os-sdk/typescript). The first architectural action should therefore be to publish a command/capability inventory rather than debate the raw number.

## What the primary sources support

### 1. Boundaries should hide change, not follow file count

**Source finding.** Parnas’s foundational paper says modularization can improve flexibility and comprehensibility, but that its effectiveness depends on the criteria used to divide the system into modules [1]. Google’s monorepo paper describes a common source of truth at very large scale and emphasizes the systems and workflows that make that model productive, along with its trade-offs [2]. Bazel defines a package as related files plus an explicit build/use specification, and a target as a named dependency unit [3].

**Recommendation.** Group scripts by business or platform capability—such as lifecycle, admission/governance, ledger/evidence, evaluation, integrations, and distribution—not by shell extension or historical filename. One capability may contain several commands and adapters; one command should not become its own package merely because it has its own file.

### 2. Shell should be a launcher or small utility

**Source finding.** Google’s Shell Style Guide says shell is for small utilities or simple wrappers, and recommends rewriting scripts that exceed 100 lines or use non-straightforward control flow in a more structured language [6]. It also requires a clear executable contract: errors on `STDERR`, documented function behavior, and ShellCheck for all scripts [6].

**Recommendation.** A Company OS shell entrypoint should primarily:

1. resolve the repository/runtime location and environment;
2. parse a small, stable command surface;
3. invoke one package/service command;
4. preserve structured output and exit status.

Business rules, provider routing, ledger mutation, retries, and complex data manipulation belong in a package or service. The 100-line rule is a review trigger from Google’s guide, not a new hard limit claimed for this repository.

### 3. Public package and CLI interfaces need enforcement

**Source finding.** Node defines a package as a folder tree described by `package.json`. Its `"exports"` field can define the allowed entry points and prevent consumers from importing undeclared subpaths, thereby making the public interface explicit [8]. Bazel’s visibility system similarly restricts which packages may depend on a target and is intended to distinguish public APIs from implementation details [4].

**Recommendation.** Every Company OS capability should expose a small public command/API and keep internals private. For JavaScript packages, use `"exports"` and reject deep imports in CI. For Rust crates, use crate boundaries and public items deliberately. If a build/dependency checker is introduced, use Bazel’s package/visibility model as a design reference; adopting Bazel itself is not required by the sources.

### 4. Tests should be classified by behavior and resource boundary

**Source finding.** Google’s testing guidance classifies tests by measurable constraints—network, database, filesystem, external systems, threads, sleep, and time—and requires tests to run in any order with high isolation so they can run consistently and in parallel [7]. Bazel’s normative test specification says tests should be hermetic, depend only on declared inputs/resources, and have a standalone exit status where zero means pass [5].

**Recommendation.** Use test tiers based on observable dependency, not the vague label “test”:

| Tier | Placement | Allowed boundary | Company OS use |
| --- | --- | --- | --- |
| Unit | With the capability/package | Pure code and declared fixtures | Domain rules, parsers, scoring |
| Contract | Beside the public command/API | Stable schemas, exit codes, envelopes | CLI/API compatibility and receipt shape |
| Integration | Capability `integration/` or service test area | Local database/processes explicitly provisioned | Ledger, worker, adapter behavior |
| End-to-end | Separate `e2e/` area | Live services/providers and explicit credentials | Full governed workflow |

The directory names are a Company OS recommendation; the source-backed rule is the isolation, declared-dependency, and resource classification. Unit and contract tests should be cheap and run on every change. Integration and end-to-end tests should be separately tagged, bounded, and never silently masquerade as hermetic tests.

### 5. Dependency direction matters more than directory depth

**Source finding.** Parnas provides the information-hiding rationale for boundaries [1]. Bazel provides enforceable visibility rules [4]. Node’s exports provide an enforceable public surface [8]. W3C Trace Context standardizes propagation of context that identifies a request across distributed components [11].

**Recommendation.** Use a dependency graph with inward dependencies:

```text
public CLI / Company OS command adapter
          ↓
workflow application service
          ↓
domain and policy rules   ←   ports/contracts
                                  ↑
                       DB/provider/fs/process adapters
```

The domain must not import provider, database, shell, or UI implementation details. Adapters implement ports; callers depend on the port or package API rather than on an adapter’s private path. Every cross-process run should carry a stable `company_id`, `task_id`, `run_id`, and idempotency key. Where transport is HTTP, use W3C trace context (`traceparent`/`tracestate`) for distributed trace correlation [11]; for local process boundaries, carry the same Company OS identifiers in the typed envelope or environment.

### 6. Migration should be incremental and reversible

**Source finding.** Fowler’s Strangler Fig guidance favors gradual modernization: clarify outcomes, break the problem into smaller parts, deliver those parts, and allow clear components to be replaced independently [9]. His Branch by Abstraction technique inserts an abstraction, moves callers behind it, introduces a new implementation, switches callers gradually, and deletes the old implementation only when it is no longer needed [10].

**Recommendation.** Do not rewrite `scripts/` in one pass. Migrate one high-value or high-risk workflow at a time:

1. Inventory the command, owner, callers, side effects, inputs, outputs, and current tests.
2. Freeze the existing executable as a compatibility entrypoint.
3. Extract pure rules and schemas into a capability package.
4. Put side effects behind ports and adapters.
5. Make the old script call the new package while preserving output, exit status, and idempotency.
6. Add contract fixtures and a replay/parity check before moving callers.
7. Register the command in Company OS with policy, authority, budget, timeout, retry, receipt, and verifier metadata.
8. Deprecate and remove the old implementation only after usage and replay evidence show that no caller depends on it.

Transitional wrappers are acceptable migration architecture when they reduce risk and preserve continuous operation [9][10].

## Proposed organization inside Company OS

This is a synthesis for this repository, not a structure prescribed by any one source:

```text
scripts/                         stable launchers and compatibility aliases
  company-os-<command>           thin CLI adapter

capability package/service       durable implementation boundary
  commands/                       public commands
  workflow/                       orchestration and state transitions
  domain/                         pure business/policy rules
  ports/                          provider, DB, filesystem, process contracts
  adapters/                       concrete side effects
  contracts/                      schemas, envelopes, exit/result semantics
  tests/unit/                     isolated pure behavior
  tests/contract/                 public boundary behavior
  tests/integration/              provisioned local dependencies
  tests/e2e/                      live governed workflows
  testdata/                       fixtures and golden inputs/outputs
```

In the current repository, this logical structure can be realized across the existing `services/`, `crates/`, SDK, packs, and nested script areas; it does not require creating a new top-level directory immediately.

The Company OS registry should treat each public command as a capability record containing at least: owner/DRI, capability and workflow IDs, version, runtime, public inputs/outputs, side effects, required authority, policy/approval class, timeout/retry limits, idempotency behavior, dependency list, test tier, result/receipt schema, and deprecation status. A governed run should look like:

```text
Company task
  → registered command and assigned worker
  → package/workflow with declared memory and tools
  → approved adapter call(s)
  → typed result plus receipt
  → independent verifier and readback
  → retry/recovery or escalation when needed
  → approved reusable memory/skill evidence
```

This makes the ledger—not the shell file—the durable recovery boundary. A script can be replaced without losing the task, run, evidence, or ownership history.

## Practical decision

For the next architecture pass, require every Company OS-related script to be classified as exactly one of: **public command, compatibility wrapper, reusable library, side-effect adapter, verifier/contract test, integration/e2e test, or one-off migration tool**. Track the classification in a small registry and enforce these gates:

- public commands may call capability APIs, not private paths in other capabilities;
- wrappers contain no new business logic;
- production packages do not import test/e2e code or concrete adapters inward;
- every side effect has an owner, authority/policy class, idempotency rule, and receipt;
- every public command has at least one contract test and a documented exit/result contract;
- every test declares its resource tier and can run independently within that tier.

That gives Company OS an architecture that is auditable and recoverable while retaining a fast local CLI. It also turns the current script count into a manageable inventory instead of a product claim or a reason for a risky rewrite.

## Sources

Sources were accessed on 2026-09-03. Source descriptions above are intentionally limited to claims supported by the linked material; the “Recommendation” sections are this report’s synthesis for Company OS.

1. D. L. Parnas, [“On the Criteria To Be Used in Decomposing Systems into Modules,” *Communications of the ACM*, 15(12), 1972](https://doi.org/10.1145/361598.361623). Metadata and abstract: [Crossref record](https://api.crossref.org/works/10.1145/361598.361623).
2. Rachel Potvin and Josh Levenberg, [“Why Google Stores Billions of Lines of Code in a Single Repository,” Google Research, *Communications of the ACM* 59, 2016](https://research.google/pubs/why-google-stores-billions-of-lines-of-code-in-a-single-repository/).
3. Bazel, [“Repositories, workspaces, packages, and targets”](https://bazel.build/concepts/build-ref).
4. Bazel, [“Visibility”](https://bazel.build/concepts/visibility).
5. Bazel, [“Test encyclopedia”](https://bazel.build/reference/test-encyclopedia).
6. Google, [“Shell Style Guide”](https://google.github.io/styleguide/shellguide.html).
7. Simon Stewart, [“Test Sizes,” Google Testing Blog, 2010](https://testing.googleblog.com/2010/12/test-sizes.html).
8. Node.js, [“Modules: Packages”](https://nodejs.org/api/packages.html), especially package entry points and `"exports"`.
9. Martin Fowler, [“Strangler Fig”](https://martinfowler.com/bliki/StranglerFigApplication.html).
10. Martin Fowler, [“Branch By Abstraction”](https://martinfowler.com/bliki/BranchByAbstraction.html).
11. W3C, [“Trace Context”](https://www.w3.org/TR/trace-context/).
12. Google SRE, [“Eliminating Toil”](https://sre.google/sre-book/eliminating-toil/). This supports prioritizing repetitive, automatable operational work; it is not evidence that any Company OS metric improved.
