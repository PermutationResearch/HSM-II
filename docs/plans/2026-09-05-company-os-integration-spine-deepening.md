# Company OS Integration Spine Deepening

Owner: requesting repository maintainer

Status: implementation-ready architecture decision

Related decision: [ADR-0001](../adr/0001-split-mcp-tool-and-result-authority.md)

## Objective

Increase locality and leverage across the Company OS integration spine without changing its observable contracts. Completion means duplicated ownership is deleted: governed execution settles in one module, outbound trust decisions use one implementation, MCP tool metadata and result-envelope authority are singular, and every retained provider-broker mode is typed.

## Step 0: Constraints and evidence

| Item | Decision |
|---|---|
| Unit of analysis | Four deepening candidates in the recently hot integrations and typed-command spine |
| Success metric | Duplicated lifecycle, trust, contract, and broker ownership is removed rather than relocated |
| Compatibility | Preserve command paths, HTTP/MCP behavior, receipt action names, reason codes, status mappings, permission checks, schemas, and bounded/redacted evidence |
| Safety | Preserve admission, idempotency, credential isolation, DNS pinning, receipts, and human accountability |
| Rollback | Land small behavior-preserving slices; use commit-level rollback; retain the broker shell implementation as a parity oracle until its final deletion gate |
| Current evidence | Recent commits `f6de7f73`, `7ec70cc2`, and `b3cb0df6`; scoped code and tests; `CONTEXT.md`; Company OS native-spine, integration-discovery, world-model, and command-registry contracts |
| Current worktree | Shared and dirty; implementation must attribute unrelated edits before each slice and must not overwrite them |

No `docs/adr/` record existed before this review. The MCP ownership trade-off is now recorded as ADR-0001.

## Current system map

```text
Company OS tool catalog
  -> integration_executor prepares and routes
    -> OpenAPI adapter -----------\
    -> Executor MCP adapter -------+-> each settles execution state and receipts
    -> Registry MCP adapter -------/

OpenAPI / Registry MCP / Executor
  -> three endpoint-validation implementations
    -> HTTP and MCP transport

MCP registration definitions
  -> separately named client handlers
    -> presentation implementation
      -> handwritten Zod output + canonical JSON Schema + defensive console model

compatibility command
  -> command runner
    -> shallow typed provider-broker process adapter
      -> 2,401-line shell implementation
        -> provider adapters
```

## 1. Make requirements less dumb

| Requirement | Evidence | Finding | Decision |
|---|---|---|---|
| Every adapter is “transport only” | Provider protocol translation and response validation necessarily vary | The phrase is too narrow if it excludes protocol-specific behavior | Rewrite: adapters own external protocol translation and I/O, but never Company OS settlement |
| One module owns governed execution | Three adapters repeat terminal state and receipt behavior | Real leverage across three adapters | Keep |
| One uniform endpoint policy | OpenAPI, registered MCP, configured Executor, and OAuth have intentionally different trust postures | Uniformity would erase safety semantics | Delete; use explicit policy profiles in one implementation |
| Create a new endpoint-trust module | `src/tools/security.rs` already owns URL, IP, DNS, and pinned-client behavior | A sibling module would fail the deletion test | Delete now; deepen the existing module |
| One static manifest owns the entire MCP contract | Contextual confirmation and local handlers are executable behavior; the result envelope is cross-language | A single representation would make one side less truthful | Rewrite: executable TypeScript owns tool behavior; JSON Schema owns the result envelope |
| Add MCP generators immediately | Definitions are still moving and no generator exists | Automation would freeze unsettled assumptions | Delete from initial slices; add parity checks first |
| Migrate every provider path | Current support is not proof of current use | Under-evidenced work may preserve waste | Challenge; rank provider paths by observed use and delete unused paths when safe |
| Add feature flags for each internal refactor | All initial slices preserve observable behavior and have commit rollback | Dual paths would add state and test burden | Delete; the broker shell oracle is the sole temporary dual path |
| Preserve external contracts | Existing callers, receipts, grants, and recovery depend on them | Evidence-backed safety constraint | Keep |

## 2. Delete before simplifying

| Candidate | Value | Risk | Dependency / safety check | Decision |
|---|---:|---:|---|---|
| Proposed sibling endpoint-trust module | Avoids a second owner immediately | Low | Existing `src/tools/security.rs` is reusable | Delete now |
| Adapter-owned terminal SQL, receipt assembly, and public response mapping | High locality and one test surface | Medium | Shared cross-adapter outcome tests must pass first | Delete during Governed Integration Execution cutover |
| Copied URL/IP/DNS algorithms in OpenAPI and registry MCP | High security locality | Medium | Profile parity matrix and DNS-rebinding tests | Delete during Outbound Trust cutover |
| Hand-maintained copies of MCP tool metadata/classification | Medium drift reduction | Medium | Runtime registration and remote-scope parity checks | Delete only after the TypeScript definitions stabilize |
| Shallow Rust-to-Bash provider-broker process hop | Removes an interface that hides no behavior | Medium | Typed implementation must own every retained mode | Delete during broker cutover |
| `scripts/provider-broker-implementation` | Removes 2,401 lines of shell-owned authority and provider behavior | High | Per-mode parity, live smoke, rollback artifact, and provider-retention decision | Delete last |
| Unused provider-specific paths | Avoids porting waste | Variable | Query current usage evidence; deprecate when external callers need a window | Delete or deprecate based on evidence |
| Old tests of deleted settlement/trust implementations | Reduces layered test maintenance | Low | Equivalent interface behavior is already covered | Delete in the same slice as implementation removal |

The public `scripts/company-os-provider-broker` compatibility path is not a deletion target. Its pre-admission identity derivation occurs before command-runner admission and remains temporarily necessary under strict compatibility. Do not invent a generic runner extension for this single case without a second real variation.

## 3. Simplify what remains

### Program 1 — Governed Integration Execution

**Owned interface**

One Company OS execution interface accepts an admitted catalog call and returns the existing public outcome. Callers and tests do not learn adapter settlement rules.

**Implementation ownership**

- `src/company_os/integration_executor.rs` owns preparation, dispatch coordination, result bounds, redaction, terminal transition, receipt action selection, and public response assembly.
- Adapters own provider-specific request/response translation, protocol validation, and I/O.
- An internal closed outcome model carries only the provider-neutral facts needed for settlement. Provider detail remains bounded, redacted evidence.
- Keep the external seam private to the implementation unless a non-Company-OS caller appears.

**Files initially in scope**

- `src/company_os/integration_executor.rs`
- `src/company_os/governed_effect.rs`
- `src/company_os/executor_bridge.rs`
- `src/company_os/openapi_connector.rs`
- `src/company_os/mcp_registry.rs`
- `src/company_os/tool_catalog.rs`

**Deletion gate**

No concrete integration adapter may write the terminal execution state, choose a Company OS receipt action, or assemble the public execution response.

**Test surface**

- Add one terminal-outcome matrix at the Governed Integration Execution interface covering success, provider rejection, protocol-invalid response, transport failure, timeout, oversized result, pre-dispatch refusal, and settlement conflict.
- Assert exact existing status, reason code, receipt action, state fence, redaction, and response structure.
- Retain adapter tests for protocol translation and I/O.
- Delete adapter settlement tests once the interface matrix covers the same observable behavior.

**Rollback**

No data migration. Revert the slice while preserving existing execution rows and receipts.

### Program 2 — Outbound Trust

**Owned interface**

One trust decision interface evaluates an endpoint under an explicit policy profile and produces the vetted origin/address evidence required by a transport adapter.

**Implementation ownership**

- Deepen the existing `src/tools/security.rs` implementation; do not add a sibling generic module.
- Represent the current policies explicitly: public-internet OpenAPI, registered MCP with exact exceptions, and trusted configured infrastructure for the loopback Executor.
- Compose OAuth’s HTTPS and same/allowlisted-origin rule with outbound trust rather than weakening either rule.
- Keep `mcp_transport` policy-neutral: it transports using an already-vetted configuration.

**Files initially in scope**

- `src/tools/security.rs`
- `src/company_os/openapi_connector.rs`
- `src/company_os/mcp_registry.rs`
- `src/company_os/executor_bridge.rs`
- `src/company_os/mcp_transport.rs`
- `src/company_os/credential_service.rs`
- `src/tools/mcp_bridge.rs`

**Deletion gate**

The scoped callers contain no copied IP classifier, DNS safety algorithm, or pinned-client construction. Policy-specific configuration remains visible; security algorithms do not.

**Test surface**

- Add one profile matrix for scheme, userinfo, literal IP, mixed DNS answers, redirect posture, exact origin allowlist, private-network exceptions, and trusted loopback.
- Retain profile-specific cases where policies deliberately differ.
- Preserve the existing DNS-rebinding proof: any blocked DNS answer refuses the public path before authority is consumed.
- Delete copied validator tests only after the same case passes through the Outbound Trust interface.

**Rollback**

No data migration. Revert caller migration one profile at a time; never relax a policy to make parity green.

### Program 3 — MCP Tool Contract

**Owned interface**

The MCP server exposes one coherent contract interface. Internally, executable TypeScript definitions own tool behavior and checked-in JSON Schema owns the cross-language result envelope, as recorded in ADR-0001.

**Implementation ownership**

- Move tool identity, description, Zod input shape, authority classification, and handler binding into one executable definition module consumed by `createCompanyOsMcpServer`.
- Preserve contextual confirmation such as `company_os_call_tool` when `dry_run=false`; do not compress it into a false static boolean.
- Keep `schemas/company_os_result.v1.json` authoritative for the result envelope.
- Keep the console model defensive: schema authority does not remove redaction, link-safety, size, or malformed-input handling.
- Start with parity checks. Generate remote scopes and cross-language grant ceilings only after the definition shape is stable.

**Files initially in scope**

- `services/company-os-mcp-server/src/mcp-server.ts`
- `services/company-os-mcp-server/src/client.ts`
- `services/company-os-mcp-server/src/mcp-presentation.ts`
- `services/company-os-mcp-server/src/remote-mcp-config.ts`
- `services/company-os-mcp-server/src/http-mcp-server.ts`
- `schemas/company_os_result.v1.json`
- `crates/company-os-run-capability/src/lib.rs`
- `scripts/provider-broker-implementation`
- `web/company-console/app/lib/company-os-result-model.ts`

**Deletion gate**

- Tool metadata/classification has one authoritative TypeScript declaration per tool.
- The full advertised result schema is proven equivalent to the checked-in JSON Schema, not merely equal at the discriminator.
- Repeated remote/grant inventories are either generated from or mechanically checked against the authoritative definitions.

**Test surface**

- Extend the real MCP `tools/list` contract test across all registered tools.
- Check name, description, input shape, output shape, and exposure classification.
- Add full result-schema equivalence after normalization.
- Retain handler behavior tests through injected `fetch` and local-module seams.
- Preserve the distinct remote HTTP default and its explicit mutation escape hatch.

**Rollback**

Definitions are moved without renaming tools. Revert the definition module as one slice; generated artifacts, once introduced, must be reproducible from the prior source revision.

### Program 4 — Provider Broker

**Owned interface**

The typed Provider Broker module owns every retained broker mode behind the existing command-runner interface. Vendor executables remain real adapters because multiple providers vary at that seam.

**Migration order**

1. Move pure argument, grant, provider-selection, and credential-allowlist logic into typed implementation with characterization parity.
2. Move read-only readiness and batch readiness.
3. Move the credential-free MCP sidecar path.
4. Measure provider-specific use from current receipts and operational evidence.
5. Migrate retained ACP provider adapters one at a time in usage order.
6. Deprecate or delete unused provider paths with an explicit rollback window where external callers exist.
7. Delete the Rust-to-Bash pass-through and `scripts/provider-broker-implementation` only after every retained mode passes parity and live smoke evidence.

**Files initially in scope**

- `crates/company-os-provider-broker-cli/src/main.rs`
- `scripts/provider-broker-implementation`
- `scripts/company-os-provider-broker`
- `scripts/company-os-provider-broker.test.sh`
- `scripts/company-os-run-capability-grant.test.sh`
- `scripts/company-os-provider-evidence-broker.test.sh`
- `scripts/company-os-omp-codex-causal.test.sh`
- `config/company-os-command-registry.v1.json`

**Deletion gate**

- `crates/company-os-provider-broker-cli` no longer launches `/bin/bash`.
- Every retained invocation mode is implemented and tested through the typed interface.
- `scripts/provider-broker-implementation` is absent.
- The compatibility script contains only the pre-admission and argument/environment adaptation still required by the stable command path.

**Test surface**

- Run exact output/exit/status parity against the shell oracle during each slice.
- Preserve signed grant, credential isolation, environment clearing, idempotency identity, MCP scope, readiness, and provider wire behavior.
- Keep the current full broker test until the last shell-owned behavior is gone; then replace it with typed interface plus adapter tests.

**Rollback**

Before final deletion, switch the typed target back to the shell oracle without changing the public command path. After deletion, use the reviewed pre-deletion commit as the rollback point; do not keep dormant production code.

## 4. Accelerate cycle time

| Bottleneck | Evidence | Move | Guardrail |
|---|---|---|---|
| Failures appear only after several adapter paths diverge | Settlement and trust tests are distributed | Land characterization matrices before movement, then migrate one adapter/profile at a time | Exact compatibility assertions |
| Full repository gates are expensive | Root Rust and market-readiness checks cover far more than one slice | Use focused interface tests during each slice; run broad gates at program milestones | Broad gates remain mandatory before final cutover |
| Large migration batches obscure causality | Broker implementation is 2,401 shell lines | Move one admitted mode or pure behavior cluster per slice | Shell oracle stays executable until the final gate |
| Contract edits require repeated manual review | 75 MCP registrations plus multiple allowlists/grants | Establish one executable definition module and an all-tools parity test | Do not generate until definitions stabilize |
| Shared-tree collisions waste verification | Current checkout has unrelated modified files | Run attribution before and after every slice; stage only owned files | Abort a slice on overlapping ownership |

## 5. Automate last

### Automate now as verification

- Cross-adapter terminal-outcome contract test.
- Outbound Trust policy-profile matrix.
- All-tools MCP registration/exposure parity test.
- Full result-envelope schema equivalence check.
- Provider mode parity harness while the shell oracle exists.

These checks automate stable safety contracts, not architectural choices.

### Automate after stabilization

- Generate remote MCP exposure lists from authoritative tool classifications.
- Generate or mechanically verify cross-language run-capability ceilings.
- Generate MCP-facing result artifacts from the checked-in JSON Schema if repeated manual drift remains after parity enforcement.
- Add command-registry ratchets that reject a provider-broker “typed implementation” if it still delegates its retained behavior to shell.

Every generator must have a deterministic check mode, reviewed output, a human owner, and a manual rollback to the prior checked-in artifact.

### Do not automate

- Provider-retention decisions without reviewed usage evidence.
- Policy-profile selection from untrusted endpoint input.
- Receipt or reason-code changes hidden inside generation.
- Deletion of the shell oracle before live parity evidence.

## Program order

1. Governed Integration Execution
2. Outbound Trust
3. MCP Tool Contract
4. Provider Broker

The order is sequential for architectural learning. Candidate 3 is technically independent, but it should reuse the testing and ownership discipline proven by the first two programs. The Provider Broker stays last because it carries the largest credential and process risk.

## Verification contract

Run focused checks in each slice, then the broad gate for its program.

| Program | Focused evidence | Program gate |
|---|---|---|
| Governed Integration Execution | New terminal-outcome matrix plus existing OpenAPI, Executor MCP, and registry MCP tests | `bash scripts/cargo-reliable.sh test --lib` |
| Outbound Trust | Profile matrix and existing DNS-rebinding/guarded-egress tests | `bash scripts/cargo-reliable.sh test --lib` |
| MCP Tool Contract | `npm --prefix services/company-os-mcp-server test` and full schema/exposure parity | Same package test plus `npm --prefix services/company-os-mcp-server run typecheck` |
| Provider Broker | `bash scripts/company-os-provider-broker.test.sh`, grant/evidence tests, and provider-specific smoke | `bash scripts/company-os-omp-codex-causal.test.sh` plus command-registry validation |
| Every edited slice | Scoped diff and ownership attribution | `node scripts/shared-tree-doctor.mjs --attribute` and `bash scripts/agent-red-squigglies.sh` |
| Final portfolio | All program gates and recorded rollback points | `bash scripts/company-os-market-readiness.sh` |

Do not claim a provider path is used, migrated, or safely deletable without current receipt or operational evidence. Do not claim a gate passed unless it runs in the implementation session and its output proves the claim.

## Risks and rollback

| Risk | Response | Rollback signal |
|---|---|---|
| Central settlement changes receipt/status semantics | Pin exact actions, codes, fences, redaction, and response structures before movement | Any parity difference not explicitly approved |
| Trust consolidation accidentally permits private egress or blocks Executor loopback | Explicit profiles; mixed-answer DNS tests; configured-infrastructure profile | Any policy-matrix regression or loss of DNS pinning |
| MCP canonicalization renames or reclassifies a signed capability | All-tools inventory and remote/grant parity before moving definitions | Any name, schema, or exposure delta |
| Broker port leaks credentials or changes grant identity | Environment-isolation and signed-grant characterization before provider execution moves | Any credential, idempotency, grant, exit, or wire mismatch |
| Shared-tree work is overwritten | Attribute ownership before/after every slice; never broadly stage | Any fatal shared-tree-doctor result or overlapping file owner |

## Next three actions

1. Add the Governed Integration Execution terminal-outcome characterization matrix without moving production behavior; prove it observes each current adapter’s terminal contract.
2. Move one adapter’s settlement into the deep module, delete its old settlement implementation and redundant tests, and run the focused plus broad Rust gates.
3. Repeat adapter-by-adapter until the first deletion gate is met, then begin the Outbound Trust policy matrix.

## Five-principles decision

**Pragmatic Partial.** Governed Integration Execution, Outbound Trust, and MCP Tool Contract are ready to implement safely. The shared Provider Broker migration can begin, but provider-specific retention remains deliberately conditional on usage evidence; porting every historical path would automate and preserve waste.
