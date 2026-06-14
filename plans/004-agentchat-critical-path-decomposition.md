# Plan 004: Split AgentChat Critical-Path God Files Behind Characterization Tests

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report; do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat 8051d41..HEAD -- web/company-console/app/components/console/WorkspaceRightRail.tsx web/company-console/app/lib/agent-chat-server.ts web/company-console/app/lib/agent-chat-stream-server.ts src/company_os/http_worker.rs src/tools/company_os_tools.rs src/company_os/http_api.rs src/company_os/http_tasks.rs`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on mismatch, stop and report.

## Status

- **Priority**: P2
- **Effort**: L
- **Risk**: HIGH
- **Depends on**: plans/002-agentchat-completion-contract.md
- **Category**: tech-debt
- **Planned at**: commit `8051d41`, 2026-06-13
- **Completed**: 2026-06-13

## Why this matters

The AgentChat path is business-critical and currently concentrated in very large files. That makes fixes slower and riskier: stream parsing, runtime event shaping, worker dispatch, health UX, evidence gating, and transcript persistence all live close together. The right move is not a heroic refactor; it is characterization tests first, then small extractions that keep behavior identical.

## Current state

Line counts from this review:

- `web/company-console/app/components/console/WorkspaceRightRail.tsx`: 3,954 lines.
- `web/company-console/app/lib/agent-chat-server.ts`: 3,520 lines.
- `web/company-console/app/lib/agent-chat-stream-server.ts`: 1,898 lines.
- `src/company_os/http_worker.rs`: 1,965 lines.
- `src/tools/company_os_tools.rs`: 4,144 lines.
- `src/company_os/http_api.rs`: 6,317 lines.
- `src/company_os/http_tasks.rs`: 2,495 lines.

Important current behavior to preserve:

- `WorkspaceRightRail.tsx` posts to `getAgentChatReplyStreamUrl()` at line 2405 and parses NDJSON stream events from lines 2476-2654.
- It converts stream `done` payloads into `replyJ` with `worker_evidence`, `execution_verified`, and `finalized` at lines 2640-2653.
- It skips note polling when the stream is finalized or terminal at lines 2704-2714 to avoid a stuck UI.
- `agent-chat-server.ts` enforces no-evidence rejection and high-value tool evidence at lines 2726-2795 and 2914-2983.
- `agent-chat-stream-server.ts` rejects finalized worker results without verified evidence at lines 1177-1187 and 1605-1615.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0, no TypeScript errors |
| AgentChat contracts | `node --test web/company-console/scripts/agent-chat-provider.test.mjs web/company-console/scripts/agent-chat-stream-shaping.test.mjs web/company-console/scripts/work-mode-policy.test.mjs web/company-console/scripts/token-discipline-layer-contract.test.mjs` | all tests pass |
| Product/run contracts | `node --experimental-strip-types --test web/company-console/scripts/product-surface-contract.test.mjs web/company-console/scripts/verified-task-run-contract.test.mjs web/company-console/scripts/execution-profiles.test.mjs web/company-console/scripts/harness-repair-contract.test.mjs web/company-console/scripts/agent-loop-workflow-contract.test.mjs` | all tests pass |

## Scope

**In scope**:
- Add characterization tests around stream event parsing and worker completion state classification.
- Extract pure TypeScript helpers from `WorkspaceRightRail.tsx` only after tests exist.
- Extract worker dispatch outcome classification helpers from `agent-chat-server.ts` / `agent-chat-stream-server.ts` only after tests exist.

**Out of scope**:
- Rewriting the UI layout.
- Changing the evidence policy.
- Splitting Rust `http_api.rs` or `company_os_tools.rs` in the same PR. Those deserve separate Rust-side plans after the AgentChat contract stabilizes.

## Steps

### Step 1: Add pure characterization tests

Create tests that exercise current behavior without React rendering:

- NDJSON `runtime`, `stream_event`, `error`, and `done` event shaping.
- `done` payload classification for verified worker completion, pending handoff, conversational final answer, and unverified rejection.
- Suppression/dedupe of dispatch-only tool events.

Use existing script-style tests under `web/company-console/scripts/` as the pattern.

**Verify**: AgentChat contract tests pass.

### Step 2: Extract stream parsing helpers

Move pure parsing/classification helpers from `WorkspaceRightRail.tsx` into a small module such as `web/company-console/app/lib/agent-chat-stream-client.ts`. Keep React state updates in the component; only move deterministic logic.

**Verify**: typecheck and the new characterization tests pass.

### Step 3: Extract worker outcome classification

Move repeated terminal/pending/rejected worker result classification into a shared server helper. Preserve the strict rule: no finalized worker success without verified non-dispatch/high-value evidence.

**Verify**: all AgentChat and product/run contract tests pass.

### Step 4: Stop before large Rust decomposition

Record follow-up findings for Rust file decomposition if still needed, but do not split Rust files in this same execution. The Rust side needs its own characterization suite and smaller blast radius.

**Verify**: `git status --short` shows only the intended TypeScript/test files plus `plans/README.md` status update.

## Test plan

- New tests must fail if a pending worker handoff is mistaken for verified completion.
- New tests must fail if a finalized worker run without evidence is accepted.
- New tests must fail if the client waits for a second persona note after a finalized stream `done`.
- Existing tests listed above must pass.

## Done criteria

- [x] Stream parsing/classification logic has focused tests.
- [x] `WorkspaceRightRail.tsx` loses meaningful line count without UI behavior changes.
- [x] Worker outcome classification is shared or clearly centralized.
- [x] Strict evidence semantics are preserved.
- [x] All listed commands pass.
- [x] `plans/README.md` status row updated.

## STOP conditions

Stop and report back if:

- A helper extraction changes public payload fields.
- Tests require a live OpenRouter call to pass.
- React stateful behavior cannot be represented as pure helper tests without a larger component rewrite.

## Maintenance notes

Review this as a risk-reduction PR, not a visual redesign. A good implementation should be boring: same UI, same endpoint behavior, smaller tested units.
