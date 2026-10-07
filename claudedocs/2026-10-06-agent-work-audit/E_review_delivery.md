# Workstream E: Company OS review to delivery (verifier report, read-only)

Verified 2026-10-06 on branch integrate/p0-consolidation. HEAD is 1 ahead / 28 behind main (efcd6d93).
Commit 565e6687 (the "consolidate" commit) is an ancestor of both main and HEAD, so "in main" below means 565e6687 or earlier.
No cargo was run. No file was edited. Note: I briefly created and deleted two scratch files in /tmp during the shell work; the repo is untouched.

## 1. What the review produced (sessions 26/27/29/30/38) and what delivery claims

Review findings (session 26 final message, plus 29/30):
- R1 Blocker: company list/get and memory GET/list are not bound to a company principal (shared bearer only).
- R2 Company delete leaves S3 blobs and hsmii_home files behind.
- R3 Memory retention view is not a hard DB boundary (runtime role keeps grants on `company_memory_entries_stored`).
- R4 RLM cancel reports "cancelled" while executor work continues.
- R5 Approval authority is optional (`required_authority` absent means success); HITL unsigned overrides and learned ask-to-auto flips.
- R6 Multiple product offers (private preview vs hosted-API SDK README placeholder).
- R7 Durable AgentChat history has no matching delete story.
- R8 Value, connectors and scale unproven (Velora comparison not run).
- R9 (s29) Task `llm-context` reachable cross-tenant by task UUID.
- R10 (s30) External-effect approval reads taint via a caller-supplied `run_id`.
- R11 (s30) Run story does not join catalog effect receipts.
- R12 (s44) Cancellation journaling gap: ToolContext has no cancel/deadline; AbortOnDrop leaves no terminal unknown-effect result.
- Session 38 walked rubric items 1-230 as prose only; "Files edited" is empty and its last line says "Next: 231-240", so 231-238 were never reviewed.
- Session 26 says sections 144-187 were never supplied.

Delivery claims (progress doc docs/plans/2026-10-05-company-os-audit-delivery-progress.md, sessions 39/44, and OMP 57/58):
- D1 Consume-time revalidation of approval grants.
- D2 External-runner claim refused after cancel.
- D3 `context/resolve` admission (agent token, scopes, role).
- D4 OpenAPI + Python/TS SDK + MCP `company_os_resolve_context`, plus a read-only example.
- D5 `communication/mod.rs` obsolete test removal.
- D6 Run-story tests (13 pass).
- D7 Claude-harness event-oriented runner and the EPERM fix (24 tests).
- D8 Dependency cache move to a mounted APFS image.
- D9 M0 static P0 revalidation of 2026-10-06.
- D10 Removal of `src/typedb` (OMP 58).

## 2. Status by item (verified in code)

| Item | Status | Evidence |
|---|---|---|
| R1 principal-bound reads | NOT DONE | `http_companies.rs:642 list_companies` and `:669 get_company` take no HeaderMap. `company_memory.rs:188 get_memory` and `:293 list_memory` take none either; HeaderMap appears only on mutation handlers (:725+). Neither file is dirty. |
| R2 delete erasure | NOT DONE | `http_companies.rs:878 delete_company` is a plain `DELETE FROM companies`. No blob, S3 or hsmii_home cleanup. |
| R3 memory retention boundary | NOT DONE | No migration after 20261003 touches `company_memory_entries_stored`. |
| R4 RLM cancel | PARTIAL (main) | `rlm_repl.rs:572` labels in-flight effects "requiring reconciliation". The cancel future is still `std::future::pending()` at `:862`. `services/executor` is unchanged, so nothing stops executor work. |
| R5a consume-time grant revalidation (D1) | DONE ONLY IN DIRTY TREE | New `tool_call_approvals/authority.rs` (untracked) wired at `tool_call_approvals.rs:171-185`. Tests in `authority_tests.rs` are unrun. |
| R5b `required_authority` production writer | NOT DONE | Only reads/copies at `tool_call_approvals.rs:175,372`. Nothing derives it from effect class. Absent means allowed (`agent_oversight.rs:~300`). |
| R5c agent refused on override | DONE in main | `hitl_scheduler.rs:422` area. |
| R5d agent refused on preference set/update | DONE ONLY IN DIRTY TREE | `hitl_scheduler.rs:~786,~905` plus `refuse_agent_hitl_write`. New SQLx test unrun. This is the M0 slice 1 that the progress doc lists as still open, so the doc is stale here. |
| R5e unsigned-override default, learned flip | NOT DONE | `hitl_scheduler.rs:563-581` and `apply_learning_tx:1058`. |
| R6 one product story | NOT DONE | SDK README only gains an example paragraph. |
| R7 history delete | PARTIAL (main) | Confirm text and comment now say the transcript is kept (`WorkspaceConversationDeleteButton.tsx:34`). No retention policy or erasure path. |
| R8 Velora/value | NOT RUN | `gestion-velora-lighthouse.mjs --validate` is preparation only. Private cases, reviewer, operator and sink are missing. |
| R9 llm-context IDOR | DONE in main (565e6687) | `agents.rs:2350 require_company_read_principal(pool, t.company_id, &headers)`. I found no cross-tenant regression test (grep for llm-context in src finds only route/doc lines). The helper is agent-only, so a human_membership token gets 401. The Console has no human_membership code, so Console turns should be unaffected. |
| R10 `run_id` from caller flow | NOT DONE | `governed_effect.rs:~62 flow_uuid(caller_flow,"run_id")` feeds `admit_approval_tx`. A forged or absent run_id evades the taint-staleness rule. |
| R11 run-story effect receipts | NOT DONE | `run_story.rs` has 0 references to `company_tool_executions` or `governed_effect`. |
| R12 cancel journaling | NOT DONE | No edits to ToolContext or transport. |
| D2 external claim after cancel | DONE ONLY IN DIRTY TREE | `external_adapter.rs:2756`. Also adds `cancel_requested` to runner responses (`:3228-3260`) and 2 SQLx tests, unrun. |
| D3 context route admission | DONE ONLY IN DIRTY TREE | `context.rs:199-250` plus an SQLx route test, unrun (Postgres was down per the doc). |
| D4 SDK/OpenAPI/MCP | DONE ONLY IN DIRTY TREE | Nested repo company-os-sdk (gitlink not advanced) and `services/company-os-mcp-server/src/{client,tool-definitions}.ts`. Tool is in the standalone read-only set only, not the remote broker set (consistent with the claim). |
| D5 communication test removal | VALID, dirty tree | `src/main.rs` is absent in both main and HEAD, so the include_str! test could not compile. |
| D6 run-story tests | DONE ONLY IN DIRTY TREE | Rerun, matches the claim (13). |
| D7 claude-harness | DONE ONLY IN DIRTY TREE | Polling and log scraping replaced by a task_events cursor. Reran 24/24. |
| D10 typedb removal | DONE in main (565e6687) | -1471 lines, matches the claim. The same commit also deleted `src/main.rs` (15,066 lines), `database.rs`, `gepa` and `dks`, which no digest in this stream mentions. |
| Delegated child log (related dirty set) | DONE ONLY IN DIRTY TREE | `run_execution_events.rs` `through_seq` and `high_water_seq`, `company_os_tools.rs:~3406` log_reference, console disclosure. |
| Terminal run reconcile and model-binding finish (related) | DONE ONLY IN DIRTY TREE | `agent_runs.rs`, `run_capability_evidence.rs`. Outside E. |

## 3. Dirty Rust: compile-hazard and logic review (static only)

Compile hazards checked:
- `tool_call_approvals/`: `mod authority;` is at `tool_call_approvals.rs:31` and `#[cfg(test)] mod authority_tests;` at `:34`. Both files exist. Helpers used (`principal_is_model_driven_tx`, `decider_not_human`, `declared_approval_authority_refusal_tx`, `REASON_*`) exist and are `pub(crate)`. Parent imports cover Row, Json, SqlxJson, Value, Uuid, Transaction. I found no compile hazard.
- `external_adapter.rs`: `ExternalMutationError::Conflict(&'static str)` matches the const pattern. `RunnerEventBody` derives Default. `seed_wake_task`, `noop_wake` and `execution_log::append` signatures match. The `VerifiedMutationAdmission` re-export is used the same way elsewhere.
- `hitl_scheduler.rs` tests: `Method`, `HeaderValue`, `Request` and `PRINCIPAL_COMPANY_HEADER` are imported or exist.
- `run_execution_events.rs`: `next_event_seq` is NOT NULL (migration 20260713220000), so decoding into i64 is safe. It is the last-assigned seq, so `high_water_seq` is correct.
- `agent_runs.rs` bind order for the governance_events insert is correct.
- Not verifiable without cargo: type-level details, clippy, and the SQLx tests themselves.

Evidence is stale:
- The progress doc records SHA-256 digests. Now differing: `external_adapter.rs` (doc afa8d3bf, now d3327fdd), `mcp client.ts` (0ba7c5c2 vs 462e0aa5) and `tool-definitions.ts` (d3e310fd vs 4a4aec02). Everything else matches.
- So the "cargo check --lib passed" results predate the current `external_adapter.rs`, which carries the `cancel_requested` runner signal and the second test.
- The root test target was only compiled once, with an earlier tree. No new Rust test has run, and none has had the remove-fix, red, restore, green proof that AGENTS.md requires.

Logic defects (concrete):
1. `context.rs:227`: role is looked up by `company_agents.name = actor`, where actor is the token's principal text. The comment at `agent_oversight.rs:185-190` says a token's principal text can differ from its agent's current name. After a rename, the valid token gets 403. If the old name is reused by another agent, the budget role comes from that other agent. It should key on the token's `principal_id`.
2. `external_adapter.rs:2756`: a cancelled but never-claimed external run now refuses every claim, and `run_cancellation.rs` has no external settlement. I found no code that settles it, so it stays `running` until the bridged deadline (default 3,600,000 ms) or a manual complete. Unverified whether another sweeper handles it. Also `progress` after cancel is still accepted by design. The M0 table in the progress doc says the response carries no cancel signal, which contradicts the code.
3. `company_os_tools.rs:~3406`: after the child completes, a failed log-boundary lookup (including the `run_events_settlement_pending` refusal, test at `run_execution_events.rs:~2262`) returns `ToolOutput::error` even though the child succeeded. Unverified whether the wait can return in settlement_pending.
4. `run_execution_events.rs:1755`: `limit.clamp(0,2000)` plus a reject on negatives. `limit=0` used to clamp to 1, so existing callers sending 0 now get an empty page.
5. `run_capability_evidence.rs:~395`: terminal `finish_run` now returns 409 `terminal_model_binding_missing` for terminal runs that have no host_model_binding in meta, such as runs started before binding existed. Compatibility break, outside E.
6. `authority.rs:44-47`: `tool_call_approval_grant_refused` is inserted without `origin`, so it defaults to 'external' (untrusted provenance, per migration 20260712170000). Sibling writers in the same file do the same, so this is consistent but weak for a receipt.

## 4. Test runs (this session, read-only)

| Check | Result |
|---|---|
| `npm run test:delegated-child-log` (web/company-console) | 6/6 pass. Plain `node --test scripts/delegated-child-log.test.mjs` fails with ERR_MODULE_NOT_FOUND for '@/app' (needs the loader flags in the script). The script is not in the aggregate `npm test`; neither are the run-story tests. |
| run-story-surface-contract + run-story-model | 9/9 + 4/4 = 13, matches the claim |
| `tsc --noEmit` on web/company-console | 0 errors |
| services/claude-harness `npm test` | 24/24 |
| services/agent-chat-harness `npm test` | 10/10 |
| services/companyos-durable `npm test` | 6/6 |
| MCP via tsx: client.test.ts | 47/47 |
| MCP via tsx: cli-auth, cli, terminal-chat-client, tool-contract | 71/73. The 2 failures are only because the stdio test spawns `./entrypoint.js`, which exists only in dist. |
| MCP existing dist: tool-contract + client | 51/51. Dist freshness is unknown. |
| MCP full 206/206 | Not reproduced (needs `npm run build`, which writes dist). |
| company-os-sdk `check_contract.py` | "contract ok: 46 important operations" |
| SDK Python resolve-context (PYTHONPATH=python) | 2/2 |
| SDK node resolve-context | 2/2 |
| Rust: all new sqlx tests | Not run (rule: no cargo; also no Postgres, per the doc) |

The doc counts "3 Python and 3 Node" because it includes existing defaults tests. The two new files hold 2 and 2.
Mutation proof for the JS tests is not re-verified (I cannot edit).

## 5. Staging and merge hazards

- Tracked edits depend on untracked files. A partial `git add` would break the build or UI:
  - `tool_call_approvals.rs` declares `mod authority;` (untracked dir `src/company_os/tool_call_approvals/`).
  - `WorkspaceRightRail.tsx` imports untracked `DelegatedChildLogDisclosure.tsx` and `delegated-child-log.ts`.
  - `scripts/company-os-gateway-postgres-schema-e2e.sh:68` and `COMPANY_SURFACE_RUNTIME.md:22` need untracked `tests/fixtures/company_os_surface_runtime_live_e2e.sql`.
- The SDK changes live in the nested repo company-os-sdk (8 modified, 3 untracked there). The root gitlink is not advanced.
- Dirty files also changed on main, so expect conflicts when integrating: `AGENTS.md`, `scripts/provider-broker-implementation`, `services/claude-harness/{README.md,src/runner.ts}`, `services/company-os-mcp-server/src/cli.ts`, `src/company_os/http_ops.rs`, `src/tools/company_os_tools.rs`, `web/company-console/package.json`.
- The progress doc says HEAD is "6 commits ahead of main". Actual is 1 ahead, 28 behind.

## 6. Open findings nobody addressed
- R1 (the blocker): unbound company list/get and memory reads.
- R2 delete erasure, R3 memory retention grants, R6 single product story.
- R10 forgeable `run_id` taint input, R11 run-story effect join, R12 cancel journaling, R4's executor-side stop.
- `required_authority` has no server-derived writer. Human-allowlist at decide and consume time is missing; the P0-1 denylist remains. Token and membership revocation is not rechecked at consume.
- Learned ask-to-auto flips and unsigned overrides remain by default (P0-3 remainder). Overlay promotion verifier need not be human (P0-4).
- Per-resource ACL for context (only company/delegation scopes exist). Cache freshness is unchecked.
- Review sections 144-187 and 231-238 were never covered.
- Independent verifier and on-call owners are unassigned. Velora inputs missing; M3-M5 not started.
- Whole delivery set unproven: zero new Rust tests executed, nothing committed, nothing in main.
