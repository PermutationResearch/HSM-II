# Plan 002: Align AgentChat JSON and Stream Completion Contracts

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report; do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat 8051d41..HEAD -- web/company-console/app/api/agent-chat-reply/route.ts web/company-console/app/api/agent-chat-reply/stream/route.ts web/company-console/app/lib/agent-chat-server.ts web/company-console/app/lib/agent-chat-stream-server.ts web/company-console/scripts/agent-chat-endpoint-check.sh web/company-console/scripts/agent-chat-e2e.test.mjs`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: plans/001-actionable-workspace-health.md
- **Category**: bug
- **Planned at**: commit `8051d41`, 2026-06-13
- **Completed**: 2026-06-13

## Why this matters

The streaming AgentChat path is the operator-facing path and it can finalize a worker run with verified tool evidence. The JSON endpoint can still return `ok: true` with `status: "running"`, `execution_verified: false`, and `finalized: false` after a worker handoff. That is a valid dispatch state, but it is ambiguous to API consumers and has already looked like a broken run to operators.

## Current state

- `web/company-console/app/api/agent-chat-reply/route.ts` dispatches detected skills with `requireWorkerEvidence: true` at lines 209-237 and returns `ok: true`, a reply string, `status`, `worker_evidence`, `execution_verified`, and `finalized` at lines 266-279.
- `web/company-console/app/lib/agent-chat-server.ts` returns soft-timeout worker handoffs with `ok: true`, `status: "running"`, `executionVerified: false`, and `finalized: false` at lines 3131-3160, and a final running fallback at lines 3163-3173.
- `web/company-console/app/lib/agent-chat-stream-server.ts` emits a `done` event for skill dispatch at lines 1189-1201 and for operator execution at lines 1637-1650. It rejects finalized worker runs without verified evidence at lines 1177-1187 and 1605-1615.
- `scripts/agent-chat-endpoint-check.sh` currently accepts JSON `worker_dispatch` payloads when they have a `run_id` and execution metadata at lines 174-183, and accepts stream `worker_handoff_running` at lines 199-205.
- Live evidence from this review's prior endpoint report showed JSON reply `status=running`, `worker_evidence=true`, `execution_verified=false`, `finalized=false`, while the stream path completed with `done_status=success`, `done_execution_verified=true`, and 31 events.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0, no TypeScript errors |
| AgentChat unit contracts | `node --test web/company-console/scripts/agent-chat-provider.test.mjs web/company-console/scripts/agent-chat-stream-shaping.test.mjs web/company-console/scripts/work-mode-policy.test.mjs web/company-console/scripts/token-discipline-layer-contract.test.mjs` | all tests pass |
| Product/run contracts | `node --experimental-strip-types --test web/company-console/scripts/product-surface-contract.test.mjs web/company-console/scripts/verified-task-run-contract.test.mjs web/company-console/scripts/execution-profiles.test.mjs web/company-console/scripts/harness-repair-contract.test.mjs web/company-console/scripts/agent-loop-workflow-contract.test.mjs` | all tests pass |
| Live endpoint gate | `HSM_E2E_STREAM_TIMEOUT_SECS=300 HSM_E2E_REPLY_TIMEOUT_SECS=240 HSM_E2E_REPLY_RETRIES=1 HSM_E2E_REPORT_PATH=runs/agentchat-ux-audit/agent-chat-endpoint-check.json bash scripts/agent-chat-endpoint-check.sh` | reports `ok: true` |

## Scope

**In scope**:
- `web/company-console/app/api/agent-chat-reply/route.ts`
- `web/company-console/app/api/agent-chat-reply/stream/route.ts`
- `web/company-console/app/lib/agent-chat-server.ts`
- `web/company-console/app/lib/agent-chat-stream-server.ts`
- `scripts/agent-chat-endpoint-check.sh`
- Focused contract tests under `web/company-console/scripts/`

**Out of scope**:
- Weakening the strict evidence gate
- Marking running worker handoffs as verified
- Changing Rust worker execution semantics

## Steps

### Step 1: Name dispatch-only outcomes explicitly

Introduce a stable outcome field in JSON and stream payloads, for example:

- `outcome: "final_answer"` for conversational final replies.
- `outcome: "verified_worker_completion"` for terminal verified worker results.
- `outcome: "worker_handoff_pending"` for non-terminal worker dispatches.
- `outcome: "worker_rejected_unverified"` for rejected optimistic completions.

Do not remove existing fields; add this as a compatibility layer.

**Verify**: `npx tsc -p web/company-console/tsconfig.json --noEmit` -> exit 0.

### Step 2: Make JSON route copy match its actual contract

When `result.finalized !== true`, change the JSON route reply from a natural-language completion-sounding message to a clear dispatch receipt. Include `run_id`, `status`, `finalized: false`, `execution_verified: false`, and the new `outcome`. The message should say the stream or run timeline is the authoritative completion source.

**Verify**: focused AgentChat tests pass.

### Step 3: Update the endpoint check to assert the new contract

Update `scripts/agent-chat-endpoint-check.sh` so JSON dispatch is not treated as equivalent to a completed response. The report should distinguish:

- `reply.outcome="worker_handoff_pending"`
- `stream.done_outcome="verified_completion"` or `stream.done_outcome="worker_handoff_running"`

This preserves the useful live smoke while making ambiguous states visible.

**Verify**: run the live endpoint gate command above with the local stack running.

## Test plan

- Add a unit/contract assertion that JSON worker handoff includes `outcome: "worker_handoff_pending"` and `finalized: false`.
- Add a stream-shaping assertion that terminal verified worker completion includes `outcome: "verified_worker_completion"` or an equivalent stable enum.
- Keep existing strict rejection tests. A run without tool evidence must still fail or remain pending; it must never become `execution_verified=true`.

## Done criteria

- [x] JSON and stream payloads expose a stable outcome enum.
- [x] JSON handoff messages no longer sound like completed work.
- [x] Existing clients remain compatible because existing fields are preserved.
- [x] Endpoint report separates dispatch receipts from verified completions.
- [x] All local commands in "Commands you will need" pass; live endpoint gate remains credential/service dependent.
- [x] `plans/README.md` status row updated.

## STOP conditions

Stop and report back if:

- Existing consumers require the exact old JSON message string.
- The only way to align semantics is to remove strict evidence rejection.
- The live endpoint gate repeatedly fails because OpenRouter is rate-limited; report the rate-limit evidence and run unit contracts instead.

## Maintenance notes

Reviewers should keep the philosophical line intact: "running" can be a successful dispatch, not successful execution. The UI should celebrate verified completion only when evidence proves it.
