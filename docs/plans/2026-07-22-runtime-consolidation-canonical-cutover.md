# Runtime Consolidation and Canonical-Path Cutover

Beads epic: `hsm-th1`

## Outcome

Company OS has one dependency-light runtime kernel and one supported execution
path. Product concerns remain above the kernel, provider and tool behavior enters
through narrow adapters, and superseded loops are removed or explicitly isolated.

The target ownership model is:

| Layer | Ownership |
|---|---|
| `hsm-agent-core` | Agent lifecycle, `Turn`, typed events, cancellation, and executor-facing contracts |
| `hsm-agent-context` | Context budgeting, truncation, and admitted compaction |
| `hsm-agent-tools` | Tool contracts, schemas, and registry facade |
| `hsm-agent-transport` | Provider-neutral request and streaming transport |
| `hsm-executor` | Governed code and tool execution |
| `company-os-core` | Tenancy, tasks, runs, memory, governance, validation, and receipts |
| `company-os-api` | HTTP and worker orchestration |
| `company-console` | Operator product and API client |
| `hsm-eval` | Evaluation, comparison, and promotion evidence |

Names for the two Company OS crates are target ownership boundaries. Their exact
package split is decided by Gate 5 after the inventory and dependency contract,
not assumed before evidence.

## Runtime expansion freeze

Until `hsm-th1.3` closes, major new runtime features must be represented by a
Bead labeled `runtime-expansion` and depend on `hsm-th1.3`.

The freeze covers new execution modes, provider protocols, language bindings,
alternate agent loops, protocol servers, and structured-runtime promotion. It
does not block crash recovery, sandboxing, validation, security repairs, defect
fixes, test coverage, observability, documentation, or consolidation work.

`br` dependencies are the authority. `bv` and Agent Flywheel must respect ready
work and must not bypass the dependency with priority, chat instructions, or an
advisory score.

## Gates

| Bead | Gate | Completion condition |
|---|---|---|
| `hsm-th1.1` | Reviewed worktree baseline | Runtime changes are inventoried and organized into coherent reviewed commits with scoped verification. |
| `hsm-th1.2` | Runtime inventory | Every loop, entrypoint, adapter, store, shim, and binary is classified; duplicates have a migration decision. |
| `hsm-th1.3` | Minimal kernel | `hsm-agent-core` exclusively owns lifecycle/turn/events and mechanically excludes product and concrete adapter dependencies. |
| `hsm-th1.4` | Strict adapters | Provider, tools, context, memory, persistence, governance, and execution cross narrow tested interfaces. |
| `hsm-th1.5` | One execution path | Console, CLI, eval, native workers, and external workers share one runtime API and terminal contract. |
| `hsm-th1.6` | Company OS layering | Company state and HTTP orchestration are above, not inside, the reusable kernel. |
| `hsm-th1.7` | Retirement and decomposition | Superseded loops/stores/shims are removed or isolated; oversized modules are split by responsibility. |
| `hsm-th1.8` | Cutover | Canonical docs and launch paths agree; full gates, independent review, and rollback evidence pass. |

The gates are sequential. Safety and recovery Beads may advance in parallel and
become prerequisites of the final cutover.

## Existing work reused

- `hsm-nanocodex-embeddable-agent-core-9nj` supplies the extracted kernel,
  transport, context, tools, code-mode, binding, and review work already underway.
- `hsm-exact-provider-turn-recovery-e4q` and
  `hsm-semantic-compaction-resume-qcu` remain the authoritative recovery and
  no-replay contracts.
- `hsm-executor-kernel-sandbox-http-linux-nk0`, VCS broker, Hashline, file-lease,
  and validation Beads remain the security boundary; consolidation must not
  weaken them.
- `docs/company-os/ARCHITECTURE_EXTRACTION_LEDGER.md` remains the source ledger
  for root-crate, storage, research, and binary extraction.

## Verification contract

Each gate records focused tests plus:

1. `br lint`
2. `br dep cycles`
3. `br ready --json`
4. `bv -robot-next -format json` and `bv -robot-triage -format json`
5. `node scripts/beads-verification-gates.mjs drift <bead-id>`
6. `bash scripts/agent-red-squigglies.sh`

The final cutover additionally requires the canonical Company OS smoke suites,
all extracted-crate tests, entrypoint conformance, recovery and sandbox proofs,
Console production build, independent architecture/security review, and a
tested rollback point.
