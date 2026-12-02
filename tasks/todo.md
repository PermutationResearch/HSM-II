# Task Plan Board

Rewritten on 2026-12-01 from 22,392 lines of session plans written between July and October 2026. Live work is in the Beads ledger: start with `br ready`. Do not store preflights or session logs here; `AGENTS.md` says to post preflights in commentary.

The full history is in git: `git show 12f8d1e11:tasks/todo.md`. Each item below quotes a phrase from its original heading so you can find it there.

## Still unfinished

- **Company OS pre-release remediation (R1 to R10).** The record is `plans/2026-10-02-company-os-pre-release-remediation.md`, which showed 7 open and 3 done boxes on 2026-12-01. ("Company OS pre-release remediation")
- **Large-file line budgets.** On 2026-12-01: `src/tools/registry.rs` 10,259 lines, `src/personal/enhanced_agent.rs` 5,234, `web/company-console/app/lib/agent-chat-server.ts` 4,816, `agent-chat-stream-server.ts` 3,350. The old plan also asked to split `ToolRegistry::execute` into staged phases and move Company OS worker policy out of `enhanced_agent.rs`. The `http_api.rs` split from the same plan is done. ("Create line-budget follow-ups")

## Tracked in Beads

These had sections here; the ledger is the record now.

- `hsm-th1` and `hsm-th1.8`: runtime consolidation and the Gate 7 cutover proof.
- `hsm-exact-provider-turn-recovery-e4q`: exact provider-turn recovery transcript.
- `hsm-first-observed-si-cycle-9soq`: first observed production self-improvement cycle.
- `hsm-denial-one-shot-grant-dwsc`: denied native action, approval, one-shot grant retry.

## Not confirmed either way

Named as open in the old file. Nobody checked on 2026-12-01 whether they were built. Confirm against the code before picking one up, then either open a Bead or delete the line.

- Adapt the embeddable executor, code-mode nested calls and extension-effect policy to the shared tool-decision contract, and persist the final allow decision as evidence. ("unified per-tool allow/prompt/deny decision contract")
- An enforceable fixed-budget eval release gate across tool surfaces, compaction rounds and model tiers. ("Runtime hardening gates continuation")
- Executable cloud provisioning, after deployment design approval. Image digests look pinned already. ("security audit remediation packet")
- Provider model matrix, and converging the supported product lanes on the canonical executor. ("Runtime hardening program from architecture audit")
- GPUiX self-serve desktop: packaging with a supervised database, the capability parity inventory, the onboarding wizard, signed update and uninstall. ("GPUiX self-serve Company OS implementation")
- Bounded pilot seams for instruction rules, prompt conflict and broker-backed worktree verification. The old file marked this deferred. ("patterns in Company OS")
- Blocker lists from 2026-08-31 and 2026-09-01 (leased resume claims, ACP refusal receipts, governed validator routing, direct daemon execution, invitation enrollment). Presumed replaced by the R1 to R10 plan above; not verified. ("close reviewed Company OS blockers"; "release remediation continuation")

## Dropped without a line here

- 916 sections with no open box.
- 25 sections whose open boxes sat under Beads the ledger shows closed.
- About 50 sections whose open boxes were session steps such as "run focused tests" or "inspect the scoped diff", left unticked when the session ended.
- Programs whose code now exists: Company Navigator, Investor Demo Mode, the five-loop proof harness, the MailOps verification pack, the operator CLI approval and receipt commands.
