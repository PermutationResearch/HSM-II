# HSM-II Defensive Security and Quality Audit

Last updated: 2026-06-15

## Scan Log / Coverage Checklist

### 2026-06-14 Preflight — pending-file audit batch

- Goal: Advance the 1,920-file audit with a documented, repeatable batch focused on high-risk security/performance/structure issues and update this report with evidence.
- Risk 1: The inventory is too large for honest full completion in one pass -> if this happens: mark only reviewed files done and leave a clear next-batch queue.
- Risk 2: Automated scans produce noisy matches -> if this happens: promote only manually confirmed findings into the audit report.
- Risk 3: Existing dirty worktree includes unrelated changes -> if this happens: edit only this audit document unless a P0 requires a code fix.
- Abort if: A scanner reveals live credential material that needs immediate secret rotation rather than ordinary code review.

### 2026-06-14 Preflight — remaining 1,905 batch

- Goal: Continue the remaining 1,905-file audit with another high-risk batch and update this report with reviewed files, findings, and scan evidence.
- Risk 1: The next batch exposes issues that deserve fixes, not just notes -> if this happens: record findings first and only patch code if it is an obvious P0.
- Risk 2: Broad scans become noisy again -> if this happens: narrow to manually reviewed trust-boundary files and avoid inflating the report.
- Risk 3: Dirty worktree has unrelated changes -> if this happens: keep edits to this audit document unless a critical code fix is unavoidable.
- Abort if: I find a live secret or destructive production pathway that needs user rotation/approval before continuing.

### 2026-06-14 Preflight — remaining 1,881 batch

- Goal: Continue the 1,881-file audit with a Company OS backend batch focused on catalog/context/promotion/governance trust boundaries.
- Risk 1: Large files hide multiple unrelated findings -> if this happens: promote only manually traced trust-boundary issues and keep the batch scoped.
- Risk 2: Filesystem/subprocess findings overlap local-only operator assumptions -> if this happens: classify severity by blast radius and require explicit gates/caps rather than assuming public exposure.
- Risk 3: The checklist has already been edited by prior passes -> if this happens: reconcile live pending/done markers before changing counts.
- Abort if: A finding requires modifying staged git state, deleting files, or touching secrets instead of documenting audit evidence.

### 2026-06-14 Preflight — remaining 1,861 batch

- Goal: Continue the 1,861-file audit with a Company OS governance/self-improvement batch and update this report with reviewed files, findings, and scan evidence.
- Risk 1: Governance code contains intentional MVP shortcuts -> if this happens: classify only shortcuts that contradict stated policy or create a trust-boundary bypass.
- Risk 2: Optimizer/service integrations are environment-configured -> if this happens: still require the shared outbound policy when the backend makes server-side HTTP requests.
- Risk 3: Adjacent promotion modules may duplicate enforcement elsewhere -> if this happens: trace enough callers before opening a new finding.
- Abort if: A live secret, destructive command path, or fix requiring external approval is found.

### 2026-06-14 Preflight — remaining 1,841 batch

- Goal: Continue the 1,841-file audit with the next Company OS/runtime credential and workflow batch, updating counts and findings with concrete evidence.
- Risk 1: Credential and workflow code may duplicate older surfaces -> if this happens: group duplicate implementations into one finding rather than opening noisy clones.
- Risk 2: UUID-keyed routes may rely on outer auth not visible in the module -> if this happens: classify the issue as tenant scoping/defense-in-depth rather than assuming public exposure.
- Risk 3: Helper functions may look unsafe but have no production caller -> if this happens: document in verification notes only and avoid promoting speculative findings.
- Abort if: A live secret, destructive production pathway, or required approval boundary is found.

### 2026-06-14 AUD fix slice — coding-agent execution primitives

- Goal: Close the current product/runtime AUD gap that Company OS claimed oh-my-pi-style coding-agent muscles without stable callable contracts.
- Fixed:
  - Added `src/company_os/coding_primitives.rs` with typed Company OS contracts for URI resolution, LSP bridge requests, DAP/debug bridge requests, worktree-isolated swarm planning, preview-edit policy, and checkpoint/rewind/retain/recall memory actions.
  - Added `src/tools/coding_primitives_tools.rs` with registry-callable tools:
    `company_uri_resolve`, `lsp_bridge_request`, `dap_bridge_request`, `worktree_swarm_plan`, `edit_preview_create`, `edit_resolve_apply`, and `memory_checkpoint_action`.
  - Implemented hash-anchored edit safety: preview returns the current file SHA-256; apply requires `expected_sha256` and refuses stale anchors before writing.
  - Registered the new tools in `src/tools/mod.rs` and expanded `src/tools/registry.rs` tests so tool discovery cannot silently drop them.
  - Added product contract coverage in `web/company-console/scripts/product-surface-contract.test.mjs` for the new Company OS coding-agent primitive surface.
- Verification:
  - `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed: 12/12.
  - `bash scripts/cargo-reliable.sh test coding_primitives` passed: 5/5 relevant tests.
  - `bash scripts/cargo-reliable.sh test test_register_all_tools` passed: registry includes all new tool contracts.
- Follow-up status:
  - Resolved in the later coding-primitives pass: `lsp_bridge_request` and `dap_bridge_request` now include live managed process lifecycle actions (`start`, `status`, `stop`) with command overrides, workspace resolution, `kill_on_drop`, status evidence, and focused lifecycle tests.
  - Worktree swarms currently produce the isolated execution plan; a later pass should bind it to actual `git worktree add`, worker launch, result artifact collection, and merge-review UI.

### 2026-06-14 Preflight — remaining 1,821 batch

- Goal: Continue the remaining audit with a focused Rust tools batch covering provider HTTP bridges, filesystem readers, git subprocess tools, schema catalog wrappers, and utility tools.
- Risk 1: Tool modules share helper policies unevenly -> if this happens: classify shared-policy bypasses once and cite all affected call sites.
- Risk 2: Some tools are local/operator-only -> if this happens: grade severity by realistic exposure while still documenting trust-boundary gaps.
- Risk 3: Existing tool-registry changes are in flight -> if this happens: mark reviewed source files without touching unrelated runtime behavior.
- Abort if: A reviewed tool exposes live credentials, deletes user data, or requires immediate operator revocation.

### 2026-06-14 Preflight — remaining 1,785 federation batch

- Goal: Fix any residue from AUD-020/AUD-021, then continue the pending audit with the federation trust-boundary files and update this ledger with verified findings.
- Risk 1: Prior AUD fixes are already present but not reconciled -> if this happens: confirm code/tests and avoid double-counting.
- Risk 2: Federation code mixes local/dev assumptions with production-reachable routes -> if this happens: classify URL/CORS/callback boundaries by actual launch paths and fix the shared policy gap.
- Risk 3: Dirty worktree contains unrelated audit/code changes -> if this happens: patch only federation and ledger files needed for this batch.
- Abort if: A federation fix requires live peer credentials, destructive git state changes, or external services that cannot be safely exercised locally.

### 2026-06-14 Preflight — remaining 1,776 flags/gateways batch

- Goal: Continue the pending audit after federation with feature-flag, atomic-file, and remaining gateway files, fixing only confirmed safety/correctness issues.
- Risk 1: Gateway SDK abstractions may hide HTTP policy internals -> if this happens: audit the code-owned boundaries and avoid speculative provider-client rewrites.
- Risk 2: Demo code may look noisy but not production-facing -> if this happens: mark reviewed without promoting cosmetic findings.
- Risk 3: Rollout logic changes could affect tests/tools broadly -> if this happens: keep the fix defensive and verify both core flags and tool callers.
- Abort if: A gateway fix requires live Discord/Telegram credentials or external platform traffic.

### 2026-06-14 Preflight — remaining 1,770 harness batch

- Goal: Continue the pending audit through GEPA/governance/graph-runtime and the next harness core files, fixing confirmed execution-boundary issues and updating evidence.
- Risk 1: Harness files mix pure contracts with live execution bridges -> if this happens: mark pure contracts reviewed but focus fixes on actual I/O boundaries.
- Risk 2: Some adjacent files remain pending and may own delegated risks -> if this happens: avoid marking delegated implementation files done until they are fully read.
- Risk 3: External endpoint fixes may break local-dev assumptions -> if this happens: keep private/local egress available only through the shared explicit opt-in policy.
- Abort if: Verification requires live external CC endpoints, LLM credentials, or destructive local sandbox execution.

### 2026-06-14 Preflight — remaining 1,713 navigation/metrics batch

- Goal: Fix any still-unfixed AUD findings, then continue the pending audit through the next navigation and metrics files with verified coverage.
- Risk 1: Mistaking scan results for full audits -> if this happens: keep the file pending and note only the scan signal.
- Risk 2: Touching unrelated dirty worktree changes -> if this happens: stop editing that file and re-read the diff before proceeding.
- Risk 3: Introducing broad behavioral changes while fixing panics/path gaps -> if this happens: narrow the patch to the confirmed failing path and add focused regression coverage.
- Abort if: A suspected finding depends on a caller contract that cannot be established from local code.

### 2026-06-14 Preflight — remaining 1,705 memory/observability batch

- Goal: Confirm no unfixed AUD entries remain, then advance the pending audit by fully reviewing the next Rust memory/observability files and fixing any confirmed issue.
- Risk 1: A noisy scan looks like a real finding -> if this happens: trace callers and only promote manually confirmed impact.
- Risk 2: A pending file is too large for honest full review in this slice -> if this happens: leave it pending and document the partial signal only.
- Risk 3: A fix touches broad runtime behavior -> if this happens: keep the patch minimal and add focused regression coverage.
- Abort if: A confirmed issue needs credentials, destructive local state, or external service access to verify safely.

### 2026-06-14 Preflight — remaining 1,699 runtime/onboarding/optimizer batch

- Goal: Confirm every AUD is fixed, then continue the pending-file audit with the next runtime/client batch and update evidence.
- Risk 1: Large client files hide multiple independent issues -> if this happens: group only related confirmed trust-boundary issues and keep separate fixes small.
- Risk 2: Existing formatting-only dirty changes overlap the batch -> if this happens: preserve them and avoid unrelated rewrites.
- Risk 3: Provider/client behavior changes could break local developer flows -> if this happens: keep private/local access behind existing explicit opt-ins and add targeted tests.
- Abort if: Verification requires live provider credentials, real S3/object storage, or destructive local state.

### 2026-06-14 Preflight — remaining 1,644 runtime/scheduler/skills batch

- Goal: Finish the current Rust runtime/scheduler/skills audit slice, fix confirmed issues, and update the ledger with verification evidence.
- Risk 1: A previous test session is gone after compaction -> if this happens: rerun the focused tests from the handoff.
- Risk 2: Dirty worktree contains user/prior-agent changes -> if this happens: inspect diffs before touching shared files and only patch the audit slice.
- Risk 3: A suspected issue is unreachable or already guarded elsewhere -> if this happens: record it as reviewed, not as an AUD.
- Abort if: A required verification command fails in a way that suggests a broad build break outside the touched files.

### 2026-06-14 Preflight — remaining 1,628 telemetry/tenant/typedb/vault batch

- Goal: Continue the audit with the next pending telemetry, tenant persistence, TypeDB, usage, vault, worker-intent, workflow, and world-control files.
- Risk 1: The next pending files include broad runtime surfaces that exceed one honest slice -> if this happens: fully review only a coherent subset and leave the rest pending.
- Risk 2: A suspected issue is already guarded by a caller or shared helper -> if this happens: trace the caller and avoid opening a duplicate AUD.
- Risk 3: The dirty worktree contains prior/user changes near the files I touch -> if this happens: inspect diffs and patch only the current confirmed issue.
- Abort if: A verification failure indicates an unrelated broad build break rather than a touched-file regression.

### 2026-06-15 Preflight — API contract/native/SQL migration batch

- Goal: Continue the pending-file audit by recording the last verified slice, recalculating ledger counts, then auditing the API contract, native bridge, and SQL migration batch for concrete security/performance/structure issues.
- Risk 1: Dirty worktree includes unrelated changes -> if this happens: inspect diffs around touched files and avoid reverting anything I did not make.

### 2026-06-15 Preflight — Company Console component hydration batch

- Goal: Continue the pending-file audit by finishing the current Company Console component batch, fixing only confirmed reachable issues, and updating this ledger with verification.
- Risk 1: The ledger counts drift from actual checkbox/AUD totals -> if this happens: recompute counts with `rg` before editing the ledger and use those numbers.
- Risk 2: A component concern is stylistic rather than a real bug/security/performance issue -> if this happens: record no AUD and only mark the file reviewed.
- Risk 3: A fix affects auth/runtime behavior beyond the audited files -> if this happens: keep the patch narrow and run TypeScript plus the relevant contract tests.
- Abort if: A required verification command fails in a way that points to unrelated dirty worktree changes rather than the audit patch.
- Risk 2: Audit ledger drifts from actual review state -> if this happens: recompute counts and only mark files done after reading them.
- Risk 3: A suspected issue is speculative -> if this happens: leave it as a note or skip promotion until reachable evidence exists.
- Abort if: A required verification command needs network/destructive access or a missing service that cannot be reasonably stubbed locally.

### 2026-06-15 Preflight — desktop/services execution-boundary batch

- Goal: Continue the audit batch by reviewing the next pending desktop and Node/TS service files, fixing any confirmed reachable issues, and reducing the pending count with accurate ledger updates.
- Risk 1: I accidentally mark files reviewed without enough inspection -> if this happens: re-open the exact ledger batch and only mark files after full targeted reads.
- Risk 2: I touch unrelated dirty worktree changes -> if this happens: stop editing that area and report the conflict instead of reverting.
- Risk 3: A fix requires broader architectural change than fits this batch -> if this happens: record a confirmed AUD with repro/context and leave it open rather than forcing a rushed patch.
- Abort if: The audit ledger and filesystem disagree in a way that makes the next pending batch ambiguous after checking with `rg` and nearby ledger context.

### 2026-06-15 Preflight — Statica core API/auth/storage audit batch

- Goal: Continue the Statica core pending audit, fix confirmed response/auth/storage boundary issues, and accurately reduce the pending ledger.
- Risk 1: Client-side remote-body risks may be dismissed as server-owned -> if this happens: patch the shared client boundary when the renderer/Electron process is the memory consumer.
- Risk 2: Workspace storage findings may be architectural tradeoffs rather than reachable bugs -> if this happens: leave them documented in notes but do not promote an AUD without a concrete leak path.
- Risk 3: Nested Statica repo diffs may be invisible from root git output -> if this happens: verify with `git -C services/statica diff` and mention the nested status in the log.
- Abort if: Verification requires installing or downloading nested package dependencies under restricted network conditions.

### 2026-06-15 Preflight — conductor/consensus/council continuation

- Goal: Continue the pending-file audit by completing the current consensus/council slice, fixing confirmed bounded-input and non-finite-score issues, and updating this ledger with verification evidence.
- Risk 1: Numeric hardening could change valid scoring behavior -> if this happens: keep sanitation neutral/minimal and add focused regression tests for only invalid floats.
- Risk 2: Prompt-read caps could hide useful context -> if this happens: preserve normal small-file behavior and truncate only oversized state with a clear marker.
- Risk 3: Dirty worktree overlap could mix unrelated edits -> if this happens: inspect diffs before touching a file and avoid `src/console/mod.rs`.
- Abort if: A fix requires external services, credentials, destructive git operations, or broad architecture changes outside this slice.

### Project Understanding

- Root: `/Users/cno/hyper-stigmergic-morphogenesisII`.
- Project type: mixed Rust/TypeScript/JavaScript/Python/Go monorepo for HSM-II / Company OS agent runtime, console, SDKs, harnesses, tool execution, schedulers, migrations, and Statica-derived UI/service code.
- Main Rust manifests: `Cargo.toml`, `crates/hsm-api-contract/Cargo.toml`, `native/company_os_native/Cargo.toml`.
- Main JS/TS manifests: `web/package.json`, `web/company-console/package.json`, `web/company-console-desktop/package.json`, `services/*/package.json`, `services/statica/package.json`, `company-os-sdk/typescript/package.json`, `docs-site/package.json`.
- Python/Go manifests: `company-os-sdk/python/pyproject.toml`, `agent_tools/scripts/requirements.txt`, `scripts/meta-harness/requirements.txt`, `services/statica/server/go.mod`.
- Primary untrusted input surfaces: HTTP/API routes, agent-chat prompts and tool calls, filesystem path parameters, shell/subprocess tools, connector/webhook/API clients, uploaded/attached files, markdown/rendered content, SQL-backed Company OS endpoints, daemon registration/heartbeat APIs, MCP/tool bridges, SDK/server examples, and config-driven schedulers.

### Exclusions

- `node_modules/`, `.next/`, `target/`, `dist/`, `build/`, `coverage/`: dependency/build artifacts, not authored source.
- `runs/`, `jobs/`, `experiments*/`, `test_experiments/`, `training/checkpoints/`, `Library/`: generated run outputs, local caches, model/training artifacts, or environmental state.
- `.git/`, `.claude/worktrees/`: VCS internals or duplicate worktrees, not the active source tree.
- `external/`, `external_integrations/`: imported third-party/reference code; excluded from owned-code audit unless later promoted into production paths.
- lockfiles: dependency resolution artifacts; dependency vulnerability review should be run separately with ecosystem scanners.

### Audit Order

1. Auth/authz, credentials, daemon registration, runtime policy, and Company OS HTTP routes.
2. Tool execution, filesystem access, subprocess/shell, browser/API/web ingestion, MCP bridges.
3. SQL migrations/data access and concurrency-sensitive task/run state.
4. Next.js/API routes and frontend trust boundaries.
5. Node/TS services, SDKs, desktop app, Statica service/app.
6. Scripts/config/templates/skills/operator docs that affect execution.
7. Tests/examples for security assumptions and missing coverage.

### Inventory Summary

- Total audit inventory files: 1944
- Status key: pending, in progress, done, skipped-with-reason.

#### Rust core (475)

- [x] done - `src/action.rs`
- [x] done - `src/agent.rs`
- [x] done - `src/agent_core/agent.rs`
- [x] done - `src/agent_core/attachments.rs`
- [x] done - `src/agent_core/checkpoint.rs`
- [x] done - `src/agent_core/context_cache.rs`
- [x] done - `src/agent_core/events.rs`
- [x] done - `src/agent_core/loop_core.rs`
- [x] done - `src/agent_core/mod.rs`
- [x] done - `src/agent_core/queue.rs`
- [x] done - `src/agent_core/transport.rs`
- [x] done - `src/analysis.rs`
- [x] done - `src/api/appliance.rs`
- [x] done - `src/api/llm_stream.rs`
- [x] done - `src/api/mod.rs`
- [x] done - `src/api/openai_v1.rs`
- [x] done - `src/architecture_blueprint.rs`
- [x] done - `src/auth.rs`
- [x] done - `src/autocontext/agent_loop.rs`
- [x] done - `src/autocontext/distillation.rs`
- [x] done - `src/autocontext/harness.rs`
- [x] done - `src/autocontext/mod.rs`
- [x] done - `src/autocontext/storage.rs`
- [x] done - `src/autocontext/validation.rs`
- [x] done - `src/autonomous_team.rs`
- [x] done - `src/batch_runner.rs`
- [x] done - `src/bench/mod.rs`
- [x] done - `src/bg_event.rs`
- [x] done - `src/bin/agentd.rs`
- [x] done - `src/bin/batch_experiment.rs`
- [x] done - `src/bin/conductord.rs`
- [x] done - `src/bin/deep_test.rs`
- [x] done - `src/bin/hsm_a2a_adapter.rs`
- [x] done - `src/bin/hsm_api.rs`
- [x] done - `src/bin/hsm_archviz.rs`
- [x] done - `src/bin/hsm_autoreason.rs`
- [x] done - `src/bin/hsm_bench.rs`
- [x] done - `src/bin/hsm_business_pack.rs`
- [x] done - `src/bin/hsm_cc_orchestrate.rs`
- [x] done - `src/bin/hsm_console.rs`
- [x] done - `src/bin/hsm_council_demo.rs`
- [x] done - `src/bin/hsm_creds.rs`
- [x] done - `src/bin/hsm_daemon.rs`
- [x] done - `src/bin/hsm_diagnostic.rs`
- [x] done - `src/bin/hsm_eval.rs`
- [x] done - `src/bin/hsm_gepa.rs`
- [x] done - `src/bin/hsm_golden.rs`
- [x] done - `src/bin/hsm_hil_eval.rs`
- [x] done - `src/bin/hsm_inbox_draft.rs`
- [x] done - `src/bin/hsm_longmemeval.rs`
- [x] done - `src/bin/hsm_longmemeval_agent_chat.rs`
- [x] done - `src/bin/hsm_meta_harness.rs`
- [x] done - `src/bin/hsm_native_eval.rs`
- [x] done - `src/bin/hsm_outer_loop.rs`
- [x] done - `src/bin/hsm_skills.rs`
- [x] done - `src/bin/hsm_trace2skill.rs`
- [x] done - `src/bin/hsm_transcript_indexer.rs`
- [x] done - `src/bin/hypergraphd.rs`
- [x] done - `src/bin/integrated_agent.rs`
- [x] done - `src/bin/integration_test.rs`
- [x] done - `src/bin/investigate.rs`
- [x] done - `src/bin/kb_builder.rs`
- [x] done - `src/bin/ouroboros_gate.rs`
- [x] done - `src/bin/personal_agent.rs`
- [x] done - `src/bin/teamd.rs`
- [x] done - `src/bin/tui_codex_demo.rs`
- [x] done - `src/cass/context.rs`
- [x] done - `src/cass/embedding.rs`
- [x] done - `src/cass/mod.rs`
- [x] done - `src/cass/semantic_graph.rs`
- [x] done - `src/clean.rs`
- [x] done - `src/coder_assistant/agent_loop.rs`
- [x] done - `src/coder_assistant/mod.rs`
- [x] done - `src/coder_assistant/plugin_lifecycle.rs`
- [x] done - `src/coder_assistant/renderer.rs`
- [x] done - `src/coder_assistant/schemas.rs`
- [x] done - `src/coder_assistant/session.rs`
- [x] done - `src/coder_assistant/streaming.rs`
- [x] done - `src/coder_assistant/tools.rs`
- [x] done - `src/columnar_engine.rs`
- [x] done - `src/communication/gossip.rs`
- [x] done - `src/communication/message.rs`
- [x] done - `src/communication/mod.rs`
- [x] done - `src/communication/protocol.rs`
- [x] done - `src/communication/swarm.rs`
- [x] done - `src/company_os/agent_definitions.rs`
- [x] done - `src/company_os/agent_runs.rs`
- [x] done - `src/company_os/agent_runtime.rs`
- [x] done - `src/company_os/agents.rs`
- [x] done - `src/company_os/asupersync_region.rs`
- [x] done - `src/company_os/blob_artifacts.rs`
- [x] done - `src/company_os/board.rs`
- [x] done - `src/company_os/bundle.rs`
- [x] done - `src/company_os/canonical_promotion.rs`
- [x] done - `src/company_os/colgrep_bridge.rs`
- [x] done - `src/company_os/company_memory.rs`
- [x] done - `src/company_os/company_memory_hybrid.rs`
- [x] done - `src/company_os/company_ralph.rs`
- [x] done - `src/company_os/connectors.rs`
- [x] done - `src/company_os/context_map_peek.rs`
- [x] done - `src/company_os/context_map_promotion.rs`
- [x] done - `src/company_os/context_policy.rs`
- [x] done - `src/company_os/context_repo.rs`
- [x] done - `src/company_os/credential_service.rs`
- [x] done - `src/company_os/cxo_insights.rs`
- [x] done - `src/company_os/daemon_auth.rs`
- [x] done - `src/company_os/db_intelligence.rs`
- [x] done - `src/company_os/dead_star.rs`
- [x] done - `src/company_os/document_parse.rs`
- [x] done - `src/company_os/dynamic_workflow.rs`
- [x] done - `src/company_os/env_flags.rs`
- [x] done - `src/company_os/eval_harness.rs`
- [x] done - `src/company_os/eval_packs.rs`
- [x] done - `src/company_os/execution_controller.rs`
- [x] done - `src/company_os/execution_log.rs`
- [x] done - `src/company_os/executor_bridge.rs`
- [x] done - `src/company_os/external_adapter.rs`
- [x] done - `src/company_os/gepa_service.rs`
- [x] done - `src/company_os/hitl_scheduler.rs`
- [x] done - `src/company_os/http_api.rs`
- [x] done - `src/company_os/http_goals.rs`
- [x] done - `src/company_os/http_governance.rs`
- [x] done - `src/company_os/http_helpers.rs`
- [x] done - `src/company_os/http_tasks.rs`
- [x] done - `src/company_os/http_worker.rs`
- [x] done - `src/company_os/identity.rs`
- [x] done - `src/company_os/intelligence_operator.rs`
- [x] done - `src/company_os/intelligence_signals.rs`
- [x] done - `src/company_os/markdown_toc.rs`
- [x] done - `src/company_os/memory_arbitrator.rs`
- [x] done - `src/company_os/memory_engine.rs`
- [x] done - `src/company_os/memory_jsonld.rs`
- [x] done - `src/company_os/memory_retrieval.rs`
- [x] done - `src/company_os/memory_summaries.rs`
- [x] done - `src/company_os/mod.rs`
- [x] done - `src/company_os/model_gateway.rs`
- [x] done - `src/company_os/models_api.rs`
- [x] done - `src/company_os/native_api.rs`
- [x] done - `src/company_os/onboarding_contracts.rs`
- [x] done - `src/company_os/openapi_connector.rs`
- [x] done - `src/company_os/paperclip_import.rs`
- [x] done - `src/company_os/paperclip_sync.rs`
- [x] done - `src/company_os/patch_registry.rs`
- [x] done - `src/company_os/pdf_text.rs`
- [x] done - `src/company_os/promotion_gates.rs`
- [x] done - `src/company_os/promotion_registry.rs`
- [x] done - `src/company_os/python_ffi.rs`
- [x] done - `src/company_os/rlm_repl.rs`
- [x] done - `src/company_os/rlm_tools_bridge.rs`
- [x] done - `src/company_os/run_execution_events.rs`
- [x] done - `src/company_os/runtime_console.rs`
- [x] done - `src/company_os/runtime_daemons.rs`
- [x] done - `src/company_os/runtime_mesh.rs`
- [x] done - `src/company_os/runtime_policy.rs`
- [x] done - `src/company_os/runtime_policy_activation.rs`
- [x] done - `src/company_os/runtime_policy_apply.rs`
- [x] done - `src/company_os/runtime_policy_deltas.rs`
- [x] done - `src/company_os/schema_catalog.rs`
- [x] done - `src/company_os/self_improvement.rs`
- [x] done - `src/company_os/sentinel.rs`
- [x] done - `src/company_os/separate_verifier.rs`
- [x] done - `src/company_os/snapshot_service.rs`
- [x] done - `src/company_os/spend.rs`
- [x] done - `src/company_os/store_promotion.rs`
- [x] done - `src/company_os/structured_runtime.rs`
- [x] done - `src/company_os/tenant.rs`
- [x] done - `src/company_os/tool_catalog.rs`
- [x] done - `src/company_os/trace2skill_bridge.rs`
- [x] done - `src/company_os/trace_router.rs`
- [x] done - `src/company_os/trace_skill_promotion.rs`
- [x] done - `src/company_os/trace_store.rs`
- [x] done - `src/company_os/traces.rs`
- [x] done - `src/company_os/trigger_delivery.rs`
- [x] done - `src/company_os/typed_combinator_controller.rs`
- [x] done - `src/company_os/worker_lane.rs`
- [x] done - `src/company_os/workflow_contract.rs`
- [x] done - `src/company_os/workflow_state.rs`
- [x] done - `src/company_os/workspace_catalog.rs`
- [x] done - `src/company_os/workspace_files.rs`
- [x] done - `src/conductor.rs`
- [x] done - `src/consensus.rs`
- [x] done - `src/console/mod.rs`
- [x] done - `src/context_manifest.rs`
- [x] done - `src/council/debate.rs`
- [x] done - `src/council/llm_deliberation.rs`
- [x] done - `src/council/mod.rs`
- [x] done - `src/council/mode_switcher.rs`
- [x] done - `src/council/orchestrate.rs`
- [x] done - `src/council/ralph.rs`
- [x] done - `src/council/simple.rs`
- [x] done - `src/council/trace_summarizer.rs`
- [x] done - `src/credential_broker.rs`
- [x] done - `src/credential_vault.rs`
- [x] done - `src/credential_verifier.rs`
- [x] done - `src/creds/broker.rs`
- [x] done - `src/creds/mod.rs`
- [x] done - `src/creds/scanner.rs`
- [x] done - `src/creds/skill_gen.rs`
- [x] done - `src/creds/vault.rs`
- [x] done - `src/creds/verifier.rs`
- [x] done - `src/cypher_parser.rs`
- [x] done - `src/database.rs`
- [x] done - `src/delegation.rs`
- [x] done - `src/disk_backed_vector_index.rs`
- [x] done - `src/dks/flux.rs`
- [x] done - `src/dks/mod.rs`
- [x] done - `src/dks/multifractal.rs`
- [x] done - `src/dks/population.rs`
- [x] done - `src/dks/replicator.rs`
- [x] done - `src/dks/selection.rs`
- [x] done - `src/dks/stigmergic_entity.rs`
- [x] done - `src/dream/crystallize.rs`
- [x] done - `src/dream/deposit.rs`
- [x] done - `src/dream/engine.rs`
- [x] done - `src/dream/mod.rs`
- [x] done - `src/dream/motif.rs`
- [x] done - `src/dream/survival.rs`
- [x] done - `src/dream/trajectory.rs`
- [x] done - `src/dream_advisor.rs`
- [x] done - `src/dspy.rs`
- [x] done - `src/dspy_session.rs`
- [x] done - `src/email/classifier.rs`
- [x] done - `src/email/client.rs`
- [x] done - `src/email/ladybug_storage.rs`
- [x] done - `src/email/memory.rs`
- [x] done - `src/email/mod.rs`
- [x] done - `src/email/responder.rs`
- [x] done - `src/embed_cache.rs`
- [x] done - `src/embedded_graph_store.rs`
- [x] done - `src/embedding_index.rs`
- [x] done - `src/eval/artifacts.rs`
- [x] done - `src/eval/autoreason.rs`
- [x] done - `src/eval/calibration.rs`
- [x] done - `src/eval/compounding.rs`
- [x] done - `src/eval/external.rs`
- [x] done - `src/eval/hsm_native_metrics.rs`
- [x] done - `src/eval/hsm_native_tasks.rs`
- [x] done - `src/eval/judges.rs`
- [x] done - `src/eval/longmemeval_quick_match.rs`
- [x] done - `src/eval/memory_graph.rs`
- [x] done - `src/eval/memory_graph_sqlite.rs`
- [x] done - `src/eval/metrics.rs`
- [x] done - `src/eval/mod.rs`
- [x] done - `src/eval/proposer.rs`
- [x] done - `src/eval/run_store.rs`
- [x] done - `src/eval/runner.rs`
- [x] done - `src/eval/suites.rs`
- [x] done - `src/eval/tasks.rs`
- [x] done - `src/eval/trace.rs`
- [x] done - `src/experiment.rs`
- [x] done - `src/external_connectors.rs`
- [x] done - `src/federation/client.rs`
- [x] done - `src/federation/conflict.rs`
- [x] done - `src/federation/mod.rs`
- [x] done - `src/federation/partition.rs`
- [x] done - `src/federation/propagation.rs`
- [x] done - `src/federation/server.rs`
- [x] done - `src/federation/state_sync.rs`
- [x] done - `src/federation/trust.rs`
- [x] done - `src/federation/types.rs`
- [x] done - `src/flags/demo.rs`
- [x] done - `src/flags/mod.rs`
- [x] done - `src/fs_atomic.rs`
- [x] done - `src/gateways/discord.rs`
- [x] done - `src/gateways/matrix.rs`
- [x] done - `src/gateways/mod.rs`
- [x] done - `src/gateways/signal.rs`
- [x] done - `src/gateways/telegram.rs`
- [x] done - `src/gepa/mod.rs`
- [x] done - `src/governance.rs`
- [x] done - `src/graph_runtime.rs`
- [x] done - `src/harness/agent_capabilities.rs`
- [x] done - `src/harness/anti_sycophancy.rs`
- [x] done - `src/harness/approval.rs`
- [x] done - `src/harness/cc_orchestrator.rs`
- [x] done - `src/harness/context_repo.rs`
- [x] done - `src/harness/context_tier.rs`
- [x] done - `src/harness/control_plane.rs`
- [x] done - `src/harness/coordinator.rs`
- [x] done - `src/harness/council_socratic.rs`
- [x] done - `src/harness/deeplink.rs`
- [x] done - `src/harness/docker_bash.rs`
- [x] done - `src/harness/events.rs`
- [x] done - `src/harness/lh_contract.rs`
- [x] done - `src/harness/lh_trace.rs`
- [x] done - `src/harness/migrations.rs`
- [x] done - `src/harness/mod.rs`
- [x] done - `src/harness/posix_sandbox.rs`
- [x] done - `src/harness/redact.rs`
- [x] done - `src/harness/resume.rs`
- [x] done - `src/harness/runtime.rs`
- [x] done - `src/harness/scheduler.rs`
- [x] done - `src/harness/session_persist.rs`
- [x] done - `src/harness/srt_sandbox.rs`
- [x] done - `src/harness/store.rs`
- [x] done - `src/harness/thread_workspace.rs`
- [x] done - `src/harness/tool_checkpoint.rs`
- [x] done - `src/harness/types.rs`
- [x] done - `src/hnsw_index.rs`
- [x] done - `src/honcho/context_packer.rs`
- [x] done - `src/honcho/inference_worker.rs`
- [x] done - `src/honcho/mod.rs`
- [x] done - `src/honcho/peer.rs`
- [x] done - `src/honcho/session_visibility.rs`
- [x] done - `src/honcho/user_representation.rs`
- [x] done - `src/hyper_stigmergy.rs`
- [x] done - `src/hypergraph.rs`
- [x] done - `src/investigation/mod.rs`
- [x] done - `src/investigation_engine.rs`
- [x] done - `src/investigation_tools.rs`
- [x] done - `src/kuramoto.rs`
- [x] done - `src/lcm/mod.rs`
- [x] done - `src/lcm/operators.rs`
- [x] done - `src/lcm/recall_tools.rs`
- [x] done - `src/lcm/storage.rs`
- [x] done - `src/lib.rs`
- [x] done - `src/llm/cache.rs`
- [x] done - `src/llm/client.rs`
- [x] done - `src/llm/engine.rs`
- [x] done - `src/llm/eval_cache.rs`
- [x] done - `src/llm/mod.rs`
- [x] done - `src/llm/model.rs`
- [x] done - `src/llm/policy.rs`
- [x] done - `src/llm/streaming.rs`
- [x] done - `src/llm/tokenizer.rs`
- [x] done - `src/loop_main.rs`
- [x] done - `src/main.rs`
- [x] done - `src/main_snapshots.rs`
- [x] done - `src/memory.rs`
- [x] done - `src/meta_graph.rs`
- [x] done - `src/metrics.rs`
- [x] done - `src/metrics_dks_ext.rs`
- [x] done - `src/mirofish.rs`
- [x] done - `src/navigation/indexer.rs`
- [x] done - `src/navigation/mod.rs`
- [x] done - `src/navigation/parser.rs`
- [x] done - `src/navigation/search.rs`
- [x] done - `src/object_storage.rs`
- [x] done - `src/observability.rs`
- [x] done - `src/ollama_client.rs`
- [x] done - `src/onboard.rs`
- [x] done - `src/optimize_anything/evaluator.rs`
- [x] done - `src/optimize_anything/mod.rs`
- [x] done - `src/optimize_anything/proposer.rs`
- [x] done - `src/optimize_anything/types.rs`
- [x] done - `src/optimizer.rs`
- [x] done - `src/ouroboros_compat/mod.rs`
- [x] done - `src/ouroboros_compat/phase1_policy.rs`
- [x] done - `src/ouroboros_compat/phase2_risk_gate.rs`
- [x] done - `src/ouroboros_compat/phase3_council_bridge.rs`
- [x] done - `src/ouroboros_compat/phase4_evidence_contract.rs`
- [x] done - `src/ouroboros_compat/phase5_ops_memory.rs`
- [x] done - `src/outcome_inference.rs`
- [x] done - `src/paperclip/capability.rs`
- [x] done - `src/paperclip/dri.rs`
- [x] done - `src/paperclip/goal.rs`
- [x] done - `src/paperclip/intelligence.rs`
- [x] done - `src/paperclip/mod.rs`
- [x] done - `src/paperclip/org.rs`
- [x] done - `src/paperclip/template.rs`
- [x] done - `src/persistence/ladybug_native.rs`
- [x] done - `src/persistence/lbug_hsm_schema.rs`
- [x] done - `src/persistence/lbug_world_store.rs`
- [x] done - `src/persistence/mod.rs`
- [x] done - `src/personal/agent_memory_pipeline.rs`
- [x] done - `src/personal/autodream.rs`
- [x] done - `src/personal/business_pack.rs`
- [x] done - `src/personal/enhanced_agent.rs`
- [x] done - `src/personal/gateway.rs`
- [x] done - `src/personal/harness_verification_gate.rs`
- [x] done - `src/personal/heartbeat.rs`
- [x] done - `src/personal/hsm_cron.rs`
- [x] done - `src/personal/hypergraph_client.rs`
- [x] done - `src/personal/integrated_agent.rs`
- [x] done - `src/personal/kairos.rs`
- [x] done - `src/personal/kb_manifest.rs`
- [x] done - `src/personal/md_hygiene.rs`
- [x] done - `src/personal/memory.rs`
- [x] done - `src/personal/mod.rs`
- [x] done - `src/personal/ops_config.rs`
- [x] done - `src/personal/outbound.rs`
- [x] done - `src/personal/pairing_store.rs`
- [x] done - `src/personal/path_attachments.rs`
- [x] done - `src/personal/persona.rs`
- [x] done - `src/personal/prompt_assembly.rs`
- [x] done - `src/personal/prompt_defaults.rs`
- [x] done - `src/personal/task_trail.rs`
- [x] done - `src/pi_ai_compat/mod.rs`
- [x] done - `src/pi_tools.rs`
- [x] done - `src/policy_config.rs`
- [x] done - `src/prolog_embedding_bridge.rs`
- [x] done - `src/prolog_engine.rs`
- [x] done - `src/property_graph.rs`
- [x] done - `src/query_engine.rs`
- [x] done - `src/real/api.rs`
- [x] done - `src/real/mod.rs`
- [x] done - `src/reasoning_braid.rs`
- [x] done - `src/reward.rs`
- [x] done - `src/rlm.rs`
- [x] done - `src/rlm_v2/context.rs`
- [x] done - `src/rlm_v2/executor.rs`
- [x] done - `src/rlm_v2/llm_bridge.rs`
- [x] done - `src/rlm_v2/mod.rs`
- [x] done - `src/rlm_v2/runtime.rs`
- [x] done - `src/rlm_v2/trajectory.rs`
- [x] done - `src/runtime_control.rs`
- [x] done - `src/scenario_simulator.rs`
- [x] done - `src/scheduler/gardening.rs`
- [x] done - `src/scheduler/mod.rs`
- [x] done - `src/scheduler/worker.rs`
- [x] done - `src/server/bind.rs`
- [x] done - `src/server/cors.rs`
- [x] done - `src/server/mod.rs`
- [x] done - `src/sft/mod.rs`
- [x] done - `src/skill.rs`
- [x] done - `src/skill_markdown.rs`
- [x] done - `src/snapshots.rs`
- [x] done - `src/social_memory.rs`
- [x] done - `src/social_memory_demo.rs`
- [x] done - `src/stigmergic_policy.rs`
- [x] done - `src/team_api.rs`
- [x] done - `src/telemetry.rs`
- [x] done - `src/tenant.rs`
- [x] done - `src/tools/api_tools.rs`
- [x] done - `src/tools/bash_policy.rs`
- [x] done - `src/tools/batch_tools.rs`
- [x] done - `src/tools/browser_tools.rs`
- [x] done - `src/tools/browser_use_tool.rs`
- [x] done - `src/tools/bundle.rs`
- [x] done - `src/tools/calculation_tools.rs`
- [x] done - `src/tools/company_os_tools.rs`
- [x] done - `src/tools/connector_runtime.rs`
- [x] done - `src/tools/email_tools.rs`
- [x] done - `src/tools/file_tools.rs`
- [x] done - `src/tools/firecrawl_tool.rs`
- [x] done - `src/tools/flags_tools.rs`
- [x] done - `src/tools/git_tools.rs`
- [x] done - `src/tools/harness_gate.rs`
- [x] done - `src/tools/integrated_executor.rs`
- [x] done - `src/tools/mcp_bridge.rs`
- [x] done - `src/tools/mod.rs`
- [x] done - `src/tools/ops_tools.rs`
- [x] done - `src/tools/prediction_tool.rs`
- [x] done - `src/tools/registry.rs`
- [x] done - `src/tools/finalize_tool.rs`
- [x] done - `src/tools/rlm_tool.rs`
- [x] done - `src/tools/schema_catalog_tools.rs`
- [x] done - `src/tools/scored_tool_router.rs`
- [x] done - `src/tools/secret_scanner.rs`
- [x] done - `src/tools/security.rs`
- [x] done - `src/tools/shell_tools.rs`
- [x] done - `src/tools/skill_md_tools.rs`
- [x] done - `src/tools/subprocess_env.rs`
- [x] done - `src/tools/system_tools.rs`
- [x] done - `src/tools/text_tools.rs`
- [x] done - `src/tools/tool_permissions.rs`
- [x] done - `src/tools/web_ingest.rs`
- [x] done - `src/tools/web_search.rs`
- [x] done - `src/trace2skill/analyst.rs`
- [x] done - `src/trace2skill/from_eval.rs`
- [x] done - `src/trace2skill/mod.rs`
- [x] done - `src/transaction_layer.rs`
- [x] done - `src/tui_agent_hub.rs`
- [x] done - `src/tui_codex_style.rs`
- [x] done - `src/typedb/agent_graph.rs`
- [x] done - `src/typedb/client.rs`
- [x] done - `src/typedb/memory_graph.rs`
- [x] done - `src/typedb/mod.rs`
- [x] done - `src/typedb/promise_graph.rs`
- [x] done - `src/typedb/schema.rs`
- [x] done - `src/usage_tracker.rs`
- [x] done - `src/vault.rs`
- [x] done - `src/worker_intent.rs`
- [x] done - `src/workflow.rs`
- [x] done - `src/world_controller.rs`
- [x] done - `src/world_guardrails.rs`

#### Rust crates/native (4)

- [x] done - `crates/hsm-api-contract/src/lib.rs`
- [x] done - `crates/hsm-api-contract/src/tasks.rs`
- [x] done - `native/company_os_native/src/lib.rs`
- [x] done - `native/company_os_native/src/nif.rs`

#### SQL migrations (77)

- [x] done - `migrations/20250401120000__company_os.sql`
- [x] done - `migrations/20260401061000__policy_queue_connectors.sql`
- [x] done - `migrations/20260401113000__subagent_collab_improvement.sql`
- [x] done - `migrations/20260401123000__automation_reliability_and_scale.sql`
- [x] done - `migrations/20260401140000__company_agents.sql`
- [x] done - `migrations/20260402120000__task_display_keys.sql`
- [x] done - `migrations/20260402140000__task_run_snapshots.sql`
- [x] done - `migrations/20260403150000__company_context_markdown.sql`
- [x] done - `migrations/20260403160000__company_skills.sql`
- [x] done - `migrations/20260404180000__task_requires_human.sql`
- [x] done - `migrations/20260405200000__company_projects.sql`
- [x] done - `migrations/20260406120000__company_shared_memory.sql`
- [x] done - `migrations/20260407100000__memory_fts_kind_context_notes.sql`
- [x] done - `migrations/20260408120000__task_capability_refs.sql`
- [x] done - `migrations/20260408140000__goals_paperclip_dri.sql`
- [x] done - `migrations/20260409120000__agent_runs.sql`
- [x] done - `migrations/20260409140000__company_issue_labels.sql`
- [x] done - `migrations/20260410120000__company_memory_embedding.sql`
- [x] done - `migrations/20260410200000__signals_and_task_provenance.sql`
- [x] done - `migrations/20260411100000__memory_graph_versioning_provenance.sql`
- [x] done - `migrations/20260411143000__self_improvement_loop.sql`
- [x] done - `migrations/20260412100000__store_promotion_pipeline.sql`
- [x] done - `migrations/20260412153000__memory_engine_substrate.sql`
- [x] done - `migrations/20260412191000__company_credentials.sql`
- [x] done - `migrations/20260413110000__shared_thread_sessions.sql`
- [x] done - `migrations/20260413170000__enterprise_p1_sso_rbac_retention.sql`
- [x] done - `migrations/20260413193000__handoff_action_nonces.sql`
- [x] done - `migrations/20260413213000__connector_control_plane.sql`
- [x] done - `migrations/20260413223000__company_email_operator_queue.sql`
- [x] done - `migrations/20260413233000__company_profile_and_universality.sql`
- [x] done - `migrations/20260414120000__context_repo_publishes.sql`
- [x] done - `migrations/20260415101500__company_tool_catalog.sql`
- [x] done - `migrations/20260416120000__company_default_workspace_root.sql`
- [x] done - `migrations/20260417100000__company_autonomy_scheduler_approval_kpi.sql`
- [x] done - `migrations/20260418120000__company_os_manager_ux.sql`
- [x] done - `migrations/20260428143000__connector_sessions_and_triggers.sql`
- [x] done - `migrations/20260503120000__canonical_promotion.sql`
- [x] done - `migrations/20260506120000__self_improvement_feedback.sql`
- [x] done - `migrations/20260507000000__agent_run_traces.sql`
- [x] done - `migrations/20260507010000__si_benchmark_packs.sql`
- [x] done - `migrations/20260507020000__si_eval_runs.sql`
- [x] done - `migrations/20260507030000__si_patch_versions.sql`
- [x] done - `migrations/20260507100000__oauth_token_refresh_and_user_identity.sql`
- [x] done - `migrations/20260507110000__chat_thread_canonical_user.sql`
- [x] done - `migrations/20260508000000__context_engineering.sql`
- [x] done - `migrations/20260512000000__workflow_contracts.sql`
- [x] done - `migrations/20260512100000__company_llm_gateway.sql`
- [x] done - `migrations/20260513100000__sentinel_memory.sql`
- [x] done - `migrations/20260514120000__session_templates_trigger_log.sql`
- [x] done - `migrations/20260517000000__company_eval_packs.sql`
- [x] done - `migrations/20260518000000__company_eval_runs.sql`
- [x] done - `migrations/20260518010000__company_eval_kill_criteria.sql`
- [x] done - `migrations/20260518020000__company_eval_reviews.sql`
- [x] done - `migrations/20260518030000__company_memory_provenance.sql`
- [x] done - `migrations/20260518040000__skill_first_class_eval.sql`
- [x] done - `migrations/20260518050000__company_eval_promotions.sql`
- [x] done - `migrations/20260519120000__memory_retrieval_surface.sql`
- [x] done - `migrations/20260520120000__statica_runtime_and_dead_star.sql`
- [x] done - `migrations/20260520140000__eval_pack_fixtures.sql`
- [x] done - `migrations/20260520150000__rls_scaffolding.sql`
- [x] done - `migrations/20260521120000__execution_event_log_ax.sql`
- [x] done - `migrations/20260524120000__runtime_policy_deltas.sql`
- [x] done - `migrations/20260524133000__runtime_policy_activation_and_trace_skill.sql`
- [x] done - `migrations/20260524143000__memory_context_map_artifact.sql`
- [x] done - `migrations/20260524150000__reflex_trace_skill_snapshots.sql`
- [x] done - `migrations/20260524151000__operator_dreams_artifact_types.sql`
- [x] done - `migrations/20260525120000__cxo_insights_and_policy_verify.sql`
- [x] done - `migrations/20260525150000__company_blob_artifacts.sql`
- [x] done - `migrations/20260525160000__trace_router.sql`
- [x] done - `migrations/20260525170000__trace_router_deltas.sql`
- [x] done - `migrations/20260525200000__schema_catalog.sql`
- [x] done - `migrations/20260525220000__context_map_proposals.sql`
- [x] done - `migrations/20260526120000__run_execution_events.sql`
- [x] done - `migrations/20260603120000__snapshot_service_and_promotion_registry.sql`
- [x] done - `migrations/20260604123000__restore_context_map_artifact_type.sql`
- [x] done - `migrations/20260610120000__customer_intake.sql`
- [x] done - `migrations/20260615120000__disable_rls_until_guc_rollout.sql`

#### Next web app (28)

- [x] done - `web/app/api/gen-ui/stream/route.ts`
- [x] done - `web/app/architecture/page.tsx`
- [x] done - `web/app/council/page.tsx`
- [x] done - `web/app/gen-ui/GenUiStreamClient.tsx`
- [x] done - `web/app/gen-ui/page.tsx`
- [x] done - `web/app/globals.css`
- [x] done - `web/app/layout.tsx`
- [x] done - `web/app/llm-chat/page.tsx`
- [x] done - `web/app/memory/page.tsx`
- [x] done - `web/app/page.tsx`
- [x] done - `web/app/peers/[id]/page.tsx`
- [x] done - `web/app/peers/page.tsx`
- [x] done - `web/components/PrettyJson.tsx`
- [x] done - `web/components/gen-ui/HsmGenUiView.tsx`
- [x] done - `web/lib/api.ts`
- [x] done - `web/lib/gen-ui/demo-spec.ts`
- [x] done - `web/lib/gen-ui/hsm-catalog.ts`
- [x] done - `web/lib/gen-ui/llm-prompt.ts`
- [x] done - `web/lib/gen-ui/spec-to-stream-patches.ts`
- [x] done - `web/lib/llm-chat-stream.ts`
- [x] done - `web/next-env.d.ts`
- [x] done - `web/next.config.ts`
- [x] done - `web/package-lock.json`
- [x] done - `web/package.json`
- [x] done - `web/postcss.config.mjs`
- [x] done - `web/scripts/verify-gen-ui.ts`
- [x] done - `web/tailwind.config.ts`
- [x] done - `web/tsconfig.json`

#### Company console (294)

- [x] done - `web/company-console/app/api-adapter/agents.ts`
- [x] done - `web/company-console/app/api-adapter/client.ts`
- [x] done - `web/company-console/app/api-adapter/companies.ts`
- [x] done - `web/company-console/app/api-adapter/health.ts`
- [x] done - `web/company-console/app/api-adapter/types.ts`
- [x] done - `web/company-console/app/api/agent-chat-reply/route.ts`
- [x] done - `web/company-console/app/api/agent-chat-reply/stream/route.ts`
- [x] done - `web/company-console/app/api/agent-chat-runtime/route.ts`
- [x] done - `web/company-console/app/api/agent-runs/interaction/route.ts`
- [x] done - `web/company-console/app/api/agent-runs/resume/route.ts`
- [x] done - `web/company-console/app/api/architecture/route.ts`
- [x] done - `web/company-console/app/api/companies-sh/install/route.ts`
- [x] done - `web/company-console/app/api/companies-sh/route.ts`
- [x] done - `web/company-console/app/api/companies-sh/submit-idea/route.ts`
- [x] done - `web/company-console/app/api/companies-sh/yc-bench/route.ts`
- [x] done - `web/company-console/app/api/companies-sh/yc-bench/run/route.ts`
- [x] done - `web/company-console/app/api/company-search/route.ts`
- [x] done - `web/company-console/app/api/company/[[...path]]/route.ts`
- [x] done - `web/company-console/app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts`
- [x] done - `web/company-console/app/api/company/companies/[companyId]/workspace/file/delete/route.ts`
- [x] done - `web/company-console/app/api/company/delete-workspace-file/route.ts`
- [x] done - `web/company-console/app/api/console/[[...path]]/route.ts`
- [x] done - `web/company-console/app/api/council/deliberate/route.ts`
- [x] done - `web/company-console/app/api/eval-run/route.ts`
- [x] done - `web/company-console/app/api/operator-dictation/route.ts`
- [x] done - `web/company-console/app/api/operator-dictation/vocabulary/route.ts`
- [x] done - `web/company-console/app/api/paperclip/[[...path]]/route.ts`
- [x] done - `web/company-console/app/api/sentinel/reputation/[[...path]]/route.ts`
- [x] done - `web/company-console/app/api/skill-run/route.ts`
- [x] done - `web/company-console/app/components/ActionBar.tsx`
- [x] done - `web/company-console/app/components/AntiSycophancyPanel.tsx`
- [x] done - `web/company-console/app/components/AutomationSuggestionsPanel.tsx`
- [x] done - `web/company-console/app/components/CompanyAgentSkillsPanel.tsx`
- [x] done - `web/company-console/app/components/CompanyAgentsPanel.tsx`
- [x] done - `web/company-console/app/components/CompanyContextPanel.tsx`
- [x] done - `web/company-console/app/components/CompanySharedMemoryPanel.tsx`
- [x] done - `web/company-console/app/components/CompanySkillsPanel.tsx`
- [x] done - `web/company-console/app/components/CompanyYcBenchPanel.tsx`
- [x] done - `web/company-console/app/components/ConfidenceBar.tsx`
- [x] done - `web/company-console/app/components/CouncilSocraticPanel.tsx`
- [x] done - `web/company-console/app/components/EmptyState.tsx`
- [x] done - `web/company-console/app/components/GoalGovernancePanel.tsx`
- [x] done - `web/company-console/app/components/OnboardingWizard.tsx`
- [x] done - `web/company-console/app/components/OrchestrationPanels.tsx`
- [x] done - `web/company-console/app/components/PackMarketplacePanel.tsx`
- [x] done - `web/company-console/app/components/Panel.tsx`
- [x] done - `web/company-console/app/components/PolicyQueuePanel.tsx`
- [x] done - `web/company-console/app/components/SopComposerPanel.tsx`
- [x] done - `web/company-console/app/components/SopReferenceExamples.tsx`
- [x] done - `web/company-console/app/components/SopVisionAlignment.tsx`
- [x] done - `web/company-console/app/components/StatusChip.tsx`
- [x] done - `web/company-console/app/components/TaskListPanel.tsx`
- [x] done - `web/company-console/app/components/TrailGraphView.tsx`
- [x] done - `web/company-console/app/components/console/AgentChatRuntimeBadge.tsx`
- [x] done - `web/company-console/app/components/console/AgentInstructionsSkillsPanel.tsx`
- [x] done - `web/company-console/app/components/console/AgentOperatorChatPanel.tsx`
- [x] done - `web/company-console/app/components/console/AgentRunsPanel.tsx`
- [x] done - `web/company-console/app/components/console/AgentScopedMemoryPanel.tsx`
- [x] done - `web/company-console/app/components/console/AgentWorkspacePanel.tsx`
- [x] done - `web/company-console/app/components/console/AgentWorkspaceTaskHistory.tsx`
- [x] done - `web/company-console/app/components/console/AttentionsDreamsPanel.tsx`
- [x] done - `web/company-console/app/components/console/CompanySearchCommand.tsx`
- [x] done - `web/company-console/app/components/console/ConsoleAppShell.tsx`
- [x] done - `web/company-console/app/components/console/CouncilChamberPanel.tsx`
- [x] done - `web/company-console/app/components/console/DeadStarPanel.tsx`
- [x] done - `web/company-console/app/components/console/DocumentSourcesNotebook.tsx`
- [x] done - `web/company-console/app/components/console/DynamicWorkflowPlansPanel.tsx`
- [x] done - `web/company-console/app/components/console/ExecutionProfileControl.tsx`
- [x] done - `web/company-console/app/components/console/ExecutionTracePanel.tsx`
- [x] done - `web/company-console/app/components/console/GepaOptimizerPanel.tsx`
- [x] done - `web/company-console/app/components/console/KanbanBoardPanel.tsx`
- [x] done - `web/company-console/app/components/console/LabCapabilityStatusGrid.tsx`
- [x] done - `web/company-console/app/components/console/MarkdownWithSourceFootnotes.tsx`
- [x] done - `web/company-console/app/components/console/MemorySourceCitations.tsx`
- [x] done - `web/company-console/app/components/console/MeshPairingPanel.tsx`
- [x] done - `web/company-console/app/components/console/PowerModeControl.tsx`
- [x] done - `web/company-console/app/components/console/PromotionExperimentsPanel.tsx`
- [x] done - `web/company-console/app/components/console/RuntimeConsolePanel.tsx`
- [x] done - `web/company-console/app/components/console/RuntimeDashboardPanel.tsx`
- [x] done - `web/company-console/app/components/console/SnapshotsPanel.tsx`
- [x] done - `web/company-console/app/components/console/VerifiedRunTimeline.tsx`
- [x] done - `web/company-console/app/components/console/WorkspaceDocumentUpload.tsx`
- [x] done - `web/company-console/app/components/console/WorkspaceNewIssueDialog.tsx`
- [x] done - `web/company-console/app/components/console/WorkspaceNewIssueForm.tsx`
- [x] done - `web/company-console/app/components/console/WorkspaceProjectsNav.tsx`
- [x] done - `web/company-console/app/components/console/WorkspaceRightRail.tsx`
- [x] done - `web/company-console/app/components/ui/avatar.tsx`
- [x] done - `web/company-console/app/components/ui/badge.tsx`
- [x] done - `web/company-console/app/components/ui/breadcrumb.tsx`
- [x] done - `web/company-console/app/components/ui/button.tsx`
- [x] done - `web/company-console/app/components/ui/card.tsx`
- [x] done - `web/company-console/app/components/ui/checkbox.tsx`
- [x] done - `web/company-console/app/components/ui/collapsible.tsx`
- [x] done - `web/company-console/app/components/ui/command.tsx`
- [x] done - `web/company-console/app/components/ui/dialog.tsx`
- [x] done - `web/company-console/app/components/ui/dropdown-menu.tsx`
- [x] done - `web/company-console/app/components/ui/input.tsx`
- [x] done - `web/company-console/app/components/ui/label.tsx`
- [x] done - `web/company-console/app/components/ui/popover.tsx`
- [x] done - `web/company-console/app/components/ui/scroll-area.tsx`
- [x] done - `web/company-console/app/components/ui/select.tsx`
- [x] done - `web/company-console/app/components/ui/separator.tsx`
- [x] done - `web/company-console/app/components/ui/sheet.tsx`
- [x] done - `web/company-console/app/components/ui/skeleton.tsx`
- [x] done - `web/company-console/app/components/ui/tabs.tsx`
- [x] done - `web/company-console/app/components/ui/textarea.tsx`
- [x] done - `web/company-console/app/components/ui/tooltip.tsx`
- [x] done - `web/company-console/app/components/workspace/CompanyConnectorIntegrationsPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/CompanyCredentialsPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/CompanySearchSurface.tsx`
- [x] done - `web/company-console/app/components/workspace/DbCxoPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/FirstRunOnboarding.tsx`
- [x] done - `web/company-console/app/components/workspace/NotificationConnectorsPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/PluginConnectorConfigPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/ProtectedAssignmentPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/ReflexQueuePanel.tsx`
- [x] done - `web/company-console/app/components/workspace/RoutineEnginePanel.tsx`
- [x] done - `web/company-console/app/components/workspace/SecretBindingPicker.tsx`
- [x] done - `web/company-console/app/components/workspace/SyncActivationPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/VoiceToVerifiedTaskPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/WorkspaceDashboardStatsRibbon.tsx`
- [x] done - `web/company-console/app/components/workspace/WorkspaceDiffReviewPanel.tsx`
- [x] done - `web/company-console/app/components/workspace/WorkspaceHubLinks.tsx`
- [x] done - `web/company-console/app/components/workspace/WorkspacePagePattern.tsx`
- [x] done - `web/company-console/app/components/workspace/WorkspaceQuickStart.tsx`
- [x] done - `web/company-console/app/context/ExecutionProfileContext.tsx`
- [x] done - `web/company-console/app/context/PowerModeContext.tsx`
- [x] done - `web/company-console/app/context/WorkspaceContext.tsx`
- [x] done - `web/company-console/app/eval-setup/layout.tsx`
- [x] done - `web/company-console/app/eval-setup/page.tsx`
- [x] done - `web/company-console/app/globals.css`
- [x] done - `web/company-console/app/layout.tsx`
- [x] done - `web/company-console/app/lib/agent-chat-ax-gate.ts`
- [x] done - `web/company-console/app/lib/agent-chat-company-harness.ts`
- [x] done - `web/company-console/app/lib/agent-chat-continual-stack.ts`
- [x] done - `web/company-console/app/lib/agent-chat-detectors.ts`
- [x] done - `web/company-console/app/lib/agent-chat-harness.ts`
- [x] done - `web/company-console/app/lib/agent-chat-integrations.ts`
- [x] done - `web/company-console/app/lib/agent-chat-prompt-policy.mjs`
- [x] done - `web/company-console/app/lib/agent-chat-provider.mjs`
- [x] done - `web/company-console/app/lib/agent-chat-runtime.ts`
- [x] done - `web/company-console/app/lib/agent-chat-server.ts`
- [x] done - `web/company-console/app/lib/agent-chat-smol-code.ts`
- [x] done - `web/company-console/app/lib/agent-chat-stream-policy.mjs`
- [x] done - `web/company-console/app/lib/agent-chat-stream-server.ts`
- [x] done - `web/company-console/app/lib/agent-chat-temporal.ts`
- [x] done - `web/company-console/app/lib/agent-loop-routines.ts`
- [x] done - `web/company-console/app/lib/agent-templates.ts`
- [x] done - `web/company-console/app/lib/apply-reference-sop.ts`
- [x] done - `web/company-console/app/lib/auth.ts`
- [x] done - `web/company-console/app/lib/build-turn-plan.ts`
- [x] done - `web/company-console/app/lib/canonical-worker-dispatch.ts`
- [x] done - `web/company-console/app/lib/chat-worker-promotion.ts`
- [x] done - `web/company-console/app/lib/claude-stream-shape.ts`
- [x] done - `web/company-console/app/lib/company-api-url.ts`
- [x] done - `web/company-console/app/lib/company-runtime-client.ts`
- [x] done - `web/company-console/app/lib/company-search.ts`
- [x] done - `web/company-console/app/lib/console-api-base.ts`
- [x] done - `web/company-console/app/lib/create-from-catalog.ts`
- [x] done - `web/company-console/app/lib/example-company-agents.ts`
- [x] done - `web/company-console/app/lib/execution-controller-client.ts`
- [x] done - `web/company-console/app/lib/execution-profiles-server.ts`
- [x] done - `web/company-console/app/lib/execution-profiles.ts`
- [x] done - `web/company-console/app/lib/fallback-reason.ts`
- [x] done - `web/company-console/app/lib/fetch-company-workspace-file.ts`
- [x] done - `web/company-console/app/lib/fetch-company-yc-bench-profile.ts`
- [x] done - `web/company-console/app/lib/harness-repair.ts`
- [x] done - `web/company-console/app/lib/hsm-api-adapter.ts`
- [x] done - `web/company-console/app/lib/hsm-api-types.ts`
- [x] done - `web/company-console/app/lib/hsm-intel-context.ts`
- [x] done - `web/company-console/app/lib/hsm-queries.ts`
- [x] done - `web/company-console/app/lib/inboxPlainLanguage.ts`
- [x] done - `web/company-console/app/lib/issue-label-defaults.ts`
- [x] done - `web/company-console/app/lib/lab-capabilities.ts`
- [x] done - `web/company-console/app/lib/llm-text-content.ts`
- [x] done - `web/company-console/app/lib/memory-source-citations.ts`
- [x] done - `web/company-console/app/lib/meta-harness-python.ts`
- [x] done - `web/company-console/app/lib/notebook-sources.ts`
- [x] done - `web/company-console/app/lib/opencode-escalation.ts`
- [x] done - `web/company-console/app/lib/operator-chat-timeouts.ts`
- [x] done - `web/company-console/app/lib/operator-dictation-server.ts`
- [x] done - `web/company-console/app/lib/operator-ethos-copy.ts`
- [x] done - `web/company-console/app/lib/operator-stream-events.ts`
- [x] done - `web/company-console/app/lib/paperclip-hsm-bridge.ts`
- [x] done - `web/company-console/app/lib/power-features-client.ts`
- [x] done - `web/company-console/app/lib/power-mode-server.ts`
- [x] done - `web/company-console/app/lib/power-mode.ts`
- [x] done - `web/company-console/app/lib/run-events-client.ts`
- [x] done - `web/company-console/app/lib/run-output-compressor.ts`
- [x] done - `web/company-console/app/lib/runtime-contract.ts`
- [x] done - `web/company-console/app/lib/sop-document-utils.ts`
- [x] done - `web/company-console/app/lib/sop-examples-departmental.ts`
- [x] done - `web/company-console/app/lib/sop-examples-types.ts`
- [x] done - `web/company-console/app/lib/sop-examples.ts`
- [x] done - `web/company-console/app/lib/sop-storage.ts`
- [x] done - `web/company-console/app/lib/sop-vision-alignment.ts`
- [x] done - `web/company-console/app/lib/strict-security.ts`
- [x] done - `web/company-console/app/lib/turn-plan.ts`
- [x] done - `web/company-console/app/lib/use-operator-dictation.ts`
- [x] done - `web/company-console/app/lib/utils.ts`
- [x] done - `web/company-console/app/lib/verified-task-run.ts`
- [x] done - `web/company-console/app/lib/voice-to-verified-task.ts`
- [x] done - `web/company-console/app/lib/work-mode-policy.mjs`
- [x] done - `web/company-console/app/lib/workspace-documents.ts`
- [x] done - `web/company-console/app/lib/workspace-issue.ts`
- [x] done - `web/company-console/app/lib/workspace-page-contract.ts`
- [x] done - `web/company-console/app/page.tsx`
- [x] done - `web/company-console/app/providers.tsx`
- [x] done - `web/company-console/app/workspace/agents/[agentId]/page.tsx`
- [x] done - `web/company-console/app/workspace/agents/page.tsx`
- [x] done - `web/company-console/app/workspace/approvals/page.tsx`
- [x] done - `web/company-console/app/workspace/architecture/page.tsx`
- [x] done - `web/company-console/app/workspace/automations/page.tsx`
- [x] done - `web/company-console/app/workspace/costs/page.tsx`
- [x] done - `web/company-console/app/workspace/council/page.tsx`
- [x] done - `web/company-console/app/workspace/credentials/page.tsx`
- [x] done - `web/company-console/app/workspace/dashboard/page.tsx`
- [x] done - `web/company-console/app/workspace/dead-star/page.tsx`
- [x] done - `web/company-console/app/workspace/dynamic-plans/page.tsx`
- [x] done - `web/company-console/app/workspace/gepa/page.tsx`
- [x] done - `web/company-console/app/workspace/graph/page.tsx`
- [x] done - `web/company-console/app/workspace/hire/page.tsx`
- [x] done - `web/company-console/app/workspace/intelligence/page.tsx`
- [x] done - `web/company-console/app/workspace/issues/page.tsx`
- [x] done - `web/company-console/app/workspace/layout.tsx`
- [x] done - `web/company-console/app/workspace/marketplace/page.tsx`
- [x] done - `web/company-console/app/workspace/mission-control/page.tsx`
- [x] done - `web/company-console/app/workspace/models/page.tsx`
- [x] done - `web/company-console/app/workspace/my-work/page.tsx`
- [x] done - `web/company-console/app/workspace/notifications/page.tsx`
- [x] done - `web/company-console/app/workspace/page.tsx`
- [x] done - `web/company-console/app/workspace/permissions/page.tsx`
- [x] done - `web/company-console/app/workspace/playbooks/page.tsx`
- [x] done - `web/company-console/app/workspace/promotion/page.tsx`
- [x] done - `web/company-console/app/workspace/quality/eval-pack/page.tsx`
- [x] done - `web/company-console/app/workspace/quality/eval-runs/page.tsx`
- [x] done - `web/company-console/app/workspace/quality/page.tsx`
- [x] done - `web/company-console/app/workspace/quality/reflex/page.tsx`
- [x] done - `web/company-console/app/workspace/quality/review/page.tsx`
- [x] done - `web/company-console/app/workspace/review/page.tsx`
- [x] done - `web/company-console/app/workspace/routines/page.tsx`
- [x] done - `web/company-console/app/workspace/runs/[runId]/page.tsx`
- [x] done - `web/company-console/app/workspace/runs/page.tsx`
- [x] done - `web/company-console/app/workspace/runtime/page.tsx`
- [x] done - `web/company-console/app/workspace/search/page.tsx`
- [x] done - `web/company-console/app/workspace/settings/page.tsx`
- [x] done - `web/company-console/app/workspace/snapshots/page.tsx`
- [x] done - `web/company-console/app/workspace/start/page.tsx`
- [x] done - `web/company-console/app/workspace/sync/page.tsx`
- [x] done - `web/company-console/app/workspace/trace/page.tsx`
- [x] done - `web/company-console/app/workspace/voice/page.tsx`
- [x] done - `web/company-console/app/workspace/workflows/page.tsx`
- [x] done - `web/company-console/next-env.d.ts`
- [x] done - `web/company-console/next.config.mjs`
- [x] done - `web/company-console/package-lock.json`
- [x] done - `web/company-console/package.json`
- [x] done - `web/company-console/postcss.config.mjs`
- [x] done - `web/company-console/scripts/agent-chat-e2e.test.mjs`
- [x] done - `web/company-console/scripts/agent-chat-provider.test.mjs`
- [x] done - `web/company-console/scripts/agent-chat-stream-shaping.test.mjs`
- [x] done - `web/company-console/scripts/agent-loop-workflow-contract.test.mjs`
- [x] done - `web/company-console/scripts/company-console-ux-accessibility-contract.test.mjs`
- [x] done - `web/company-console/scripts/copy-standalone-assets.mjs`
- [x] done - `web/company-console/scripts/execution-profiles.test.mjs`
- [x] done - `web/company-console/scripts/harness-repair-contract.test.mjs`
- [x] done - `web/company-console/scripts/product-surface-contract.test.mjs`
- [x] done - `web/company-console/scripts/run-next-preview.sh`
- [x] done - `web/company-console/scripts/run-next-with-path.sh`
- [x] done - `web/company-console/scripts/seed-tool-catalog.mjs`
- [x] done - `web/company-console/scripts/token-discipline-layer-contract.test.mjs`
- [x] done - `web/company-console/scripts/verified-task-run-contract.test.mjs`
- [x] done - `web/company-console/scripts/voice-to-verified-task-contract.test.mjs`
- [x] done - `web/company-console/scripts/work-mode-policy.test.mjs`
- [x] done - `web/company-console/scripts/workspace-page-pattern-contract.test.mjs`
- [x] done - `web/company-console/start-dev.sh`
- [x] done - `web/company-console/tailwind.config.ts`
- [x] done - `web/company-console/tsconfig.json`
- [x] done - `web/company-console/ui/package-lock.json`
- [x] done - `web/company-console/ui/package.json`
- [x] done - `web/company-console/ui/src/components/ActiveAgentsPanel.tsx`
- [x] done - `web/company-console/ui/src/components/ActivityCharts.tsx`
- [x] done - `web/company-console/ui/src/components/ActivityRow.tsx`
- [x] done - `web/company-console/ui/src/components/EmptyState.tsx`
- [x] done - `web/company-console/ui/src/components/Identity.tsx`
- [x] done - `web/company-console/ui/src/components/MetricCard.tsx`
- [x] done - `web/company-console/ui/src/components/PageSkeleton.tsx`
- [x] done - `web/company-console/ui/src/components/StatusIcon.tsx`
- [x] done - `web/company-console/ui/src/components/WorkspaceSidebar.tsx`
- [x] done - `web/company-console/ui/src/hooks/useCompaniesShCatalog.ts`
- [x] done - `web/company-console/ui/src/hooks/useHsmCompanyDashboard.ts`
- [x] done - `web/company-console/ui/src/lib/timeAgo.ts`
- [x] done - `web/company-console/ui/src/lib/utils.ts`
- [x] done - `web/company-console/ui/src/pages/Dashboard.tsx`
- [x] done - `web/company-console/ui/tsconfig.json`

#### Desktop console (9)

- [x] done - `web/company-console-desktop/README.md`
- [x] done - `web/company-console-desktop/electron-builder.yml`
- [x] done - `web/company-console-desktop/package-lock.json`
- [x] done - `web/company-console-desktop/package.json`
- [x] done - `web/company-console-desktop/scripts/run-dev.sh`
- [x] done - `web/company-console-desktop/scripts/stage-from-repo.mjs`
- [x] done - `web/company-console-desktop/src/main.ts`
- [x] done - `web/company-console-desktop/src/preload.ts`
- [x] done - `web/company-console-desktop/tsconfig.json`

#### Node/TS services (38)

- [x] done - `services/agent-chat-harness/README.md`
- [x] done - `services/agent-chat-harness/package-lock.json`
- [x] done - `services/agent-chat-harness/package.json`
- [x] done - `services/agent-chat-harness/src/index.ts`
- [x] done - `services/agent-chat-harness/src/runner.ts`
- [x] done - `services/agent-chat-harness/src/server.ts`
- [x] done - `services/agent-chat-harness/src/types.ts`
- [x] done - `services/agent-chat-harness/tsconfig.json`
- [x] done - `services/claude-harness/README.md`
- [x] done - `services/claude-harness/package-lock.json`
- [x] done - `services/claude-harness/package.json`
- [x] done - `services/claude-harness/src/ax_runner.ts`
- [x] done - `services/claude-harness/src/company_runner.ts`
- [x] done - `services/claude-harness/src/execution_events.ts`
- [x] done - `services/claude-harness/src/index.ts`
- [x] done - `services/claude-harness/src/runner.ts`
- [x] done - `services/claude-harness/src/server.ts`
- [x] done - `services/claude-harness/src/types.ts`
- [x] done - `services/claude-harness/tsconfig.json`
- [x] done - `services/company-os-mcp-server/README.md`
- [x] done - `services/company-os-mcp-server/package-lock.json`
- [x] done - `services/company-os-mcp-server/package.json`
- [x] done - `services/company-os-mcp-server/src/client.test.ts`
- [x] done - `services/company-os-mcp-server/src/client.ts`
- [x] done - `services/company-os-mcp-server/src/mcp-server.ts`
- [x] done - `services/company-os-mcp-server/tsconfig.json`
- [x] done - `services/executor/package-lock.json`
- [x] done - `services/executor/package.json`
- [x] done - `services/executor/src/elicitation.ts`
- [x] done - `services/executor/src/index.ts`
- [x] done - `services/executor/src/mcp-server.ts`
- [x] done - `services/executor/src/registry.ts`
- [x] done - `services/executor/src/runtime.ts`
- [x] done - `services/executor/src/sandbox.ts`
- [x] done - `services/executor/src/server.ts`
- [x] done - `services/executor/src/sources.ts`
- [x] done - `services/executor/src/types.ts`
- [x] done - `services/executor/tsconfig.json`

#### Statica service/app (490)

- [x] done - `services/statica/AGENTS.md`
- [x] done - `services/statica/CHANGELOG.md`
- [x] done - `services/statica/CLAUDE.md`
- [x] done - `services/statica/CLI_AND_DAEMON.md`
- [x] done - `services/statica/CLI_INSTALL.md`
- [x] done - `services/statica/CONTRIBUTING.md`
- [x] done - `services/statica/HANDOFF_ARCHITECTURE_AUDIT.md`
- [x] done - `services/statica/README.md`
- [x] done - `services/statica/SELF_HOSTING.md`
- [x] done - `services/statica/SELF_HOSTING_ADVANCED.md`
- [x] done - `services/statica/SELF_HOSTING_AI.md`
- [x] done - `services/statica/apps/desktop/electron-builder.yml`
- [x] done - `services/statica/apps/desktop/electron.vite.config.ts`
- [x] done - `services/statica/apps/desktop/eslint.config.mjs`
- [x] done - `services/statica/apps/desktop/package.json`
- [x] done - `services/statica/apps/desktop/scripts/brand-dev-electron.mjs`
- [x] done - `services/statica/apps/desktop/scripts/bundle-cli.mjs`
- [x] done - `services/statica/apps/desktop/scripts/package.mjs`
- [x] done - `services/statica/apps/desktop/scripts/package.test.mjs`
- [x] done - `services/statica/apps/desktop/src/main/cli-bootstrap.ts`
- [x] done - `services/statica/apps/desktop/src/main/daemon-manager.ts`
- [x] done - `services/statica/apps/desktop/src/main/external-url.test.ts`
- [x] done - `services/statica/apps/desktop/src/main/external-url.ts`
- [x] done - `services/statica/apps/desktop/src/main/index.ts`
- [x] done - `services/statica/apps/desktop/src/main/updater.ts`
- [x] done - `services/statica/apps/desktop/src/main/version-decision.test.ts`
- [x] done - `services/statica/apps/desktop/src/main/version-decision.ts`
- [x] done - `services/statica/apps/desktop/src/preload/index.d.ts`
- [x] done - `services/statica/apps/desktop/src/preload/index.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/index.html`
- [x] done - `services/statica/apps/desktop/src/renderer/src/App.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/daemon-panel.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/daemon-runtime-card.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/daemon-settings-tab.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/desktop-layout.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/tab-bar.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/tab-content.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/update-notification.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/window-overlay.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/components/workspace-route-layout.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/env.d.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/globals.css`
- [x] done - `services/statica/apps/desktop/src/renderer/src/hooks/use-document-title.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/hooks/use-tab-history.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/hooks/use-tab-router-sync.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/hooks/use-tab-sync.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/main.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/pages/autopilot-detail-page.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/pages/issue-detail-page.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/pages/login.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/pages/project-detail-page.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/platform/navigation.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/routes.tsx`
- [x] done - `services/statica/apps/desktop/src/renderer/src/stores/tab-store.test.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/stores/tab-store.ts`
- [x] done - `services/statica/apps/desktop/src/renderer/src/stores/window-overlay-store.ts`
- [x] done - `services/statica/apps/desktop/src/shared/daemon-types.ts`
- [x] done - `services/statica/apps/desktop/test/setup.ts`
- [x] done - `services/statica/apps/desktop/tsconfig.json`
- [x] done - `services/statica/apps/desktop/tsconfig.node.json`
- [x] done - `services/statica/apps/desktop/tsconfig.web.json`
- [x] done - `services/statica/apps/desktop/vitest.config.ts`
- [x] done - `services/statica/core/api/client.test.ts`
- [x] done - `services/statica/core/api/client.ts`
- [x] done - `services/statica/core/api/index.ts`
- [x] done - `services/statica/core/api/ws-client.ts`
- [x] done - `services/statica/core/auth/index.ts`
- [x] done - `services/statica/core/auth/store.test.ts`
- [x] done - `services/statica/core/auth/store.ts`
- [x] done - `services/statica/core/autopilots/index.ts`
- [x] done - `services/statica/core/autopilots/mutations.ts`
- [x] done - `services/statica/core/autopilots/queries.ts`
- [x] done - `services/statica/core/chat/index.ts`
- [x] done - `services/statica/core/chat/mutations.ts`
- [x] done - `services/statica/core/chat/queries.ts`
- [x] done - `services/statica/core/chat/store.ts`
- [x] done - `services/statica/core/config/index.ts`
- [x] done - `services/statica/core/constants/upload.ts`
- [x] done - `services/statica/core/dead-star/attribution.ts`
- [x] done - `services/statica/core/dead-star/chain.ts`
- [x] done - `services/statica/core/dead-star/index.ts`
- [x] done - `services/statica/core/dead-star/mutations.ts`
- [x] done - `services/statica/core/dead-star/queries.ts`
- [x] done - `services/statica/core/dead-star/soul-distillation.ts`
- [x] done - `services/statica/core/dead-star/types.ts`
- [x] done - `services/statica/core/dead-star/ws-updaters.ts`
- [x] done - `services/statica/core/eslint.config.mjs`
- [x] done - `services/statica/core/hooks.tsx`
- [x] done - `services/statica/core/hooks/use-file-upload.ts`
- [x] done - `services/statica/core/inbox/index.ts`
- [x] done - `services/statica/core/inbox/mutations.ts`
- [x] done - `services/statica/core/inbox/queries.ts`
- [x] done - `services/statica/core/inbox/ws-updaters.ts`
- [x] done - `services/statica/core/index.ts`
- [x] done - `services/statica/core/issues/config/index.ts`
- [x] done - `services/statica/core/issues/config/priority.ts`
- [x] done - `services/statica/core/issues/config/status.ts`
- [x] done - `services/statica/core/issues/index.ts`
- [x] done - `services/statica/core/issues/mutations.ts`
- [x] done - `services/statica/core/issues/queries.ts`
- [x] done - `services/statica/core/issues/store.ts`
- [x] done - `services/statica/core/issues/stores/comment-collapse-store.ts`
- [x] done - `services/statica/core/issues/stores/draft-store.ts`
- [x] done - `services/statica/core/issues/stores/index.ts`
- [x] done - `services/statica/core/issues/stores/issues-scope-store.ts`
- [x] done - `services/statica/core/issues/stores/my-issues-view-store.ts`
- [x] done - `services/statica/core/issues/stores/recent-issues-store.ts`
- [x] done - `services/statica/core/issues/stores/selection-store.ts`
- [x] done - `services/statica/core/issues/stores/view-store-context.tsx`
- [x] done - `services/statica/core/issues/stores/view-store.ts`
- [x] done - `services/statica/core/issues/ws-updaters.ts`
- [x] done - `services/statica/core/logger.ts`
- [x] done - `services/statica/core/modals/index.ts`
- [x] done - `services/statica/core/modals/store.ts`
- [x] done - `services/statica/core/navigation/index.ts`
- [x] done - `services/statica/core/navigation/store.test.ts`
- [x] done - `services/statica/core/navigation/store.ts`
- [x] done - `services/statica/core/package.json`
- [x] done - `services/statica/core/paths/consistency.test.ts`
- [x] done - `services/statica/core/paths/hooks.tsx`
- [x] done - `services/statica/core/paths/index.ts`
- [x] done - `services/statica/core/paths/paths.test.ts`
- [x] done - `services/statica/core/paths/paths.ts`
- [x] done - `services/statica/core/paths/reserved-slugs.ts`
- [x] done - `services/statica/core/pins/index.ts`
- [x] done - `services/statica/core/pins/mutations.ts`
- [x] done - `services/statica/core/pins/queries.ts`
- [x] done - `services/statica/core/platform/auth-initializer.tsx`
- [x] done - `services/statica/core/platform/core-provider.tsx`
- [x] done - `services/statica/core/platform/index.ts`
- [x] done - `services/statica/core/platform/persist-storage.test.ts`
- [x] done - `services/statica/core/platform/persist-storage.ts`
- [x] done - `services/statica/core/platform/storage-cleanup.test.ts`
- [x] done - `services/statica/core/platform/storage-cleanup.ts`
- [x] done - `services/statica/core/platform/storage.ts`
- [x] done - `services/statica/core/platform/types.ts`
- [x] done - `services/statica/core/platform/workspace-storage.test.ts`
- [x] done - `services/statica/core/platform/workspace-storage.ts`
- [x] done - `services/statica/core/projects/config.ts`
- [x] done - `services/statica/core/projects/index.ts`
- [x] done - `services/statica/core/projects/mutations.ts`
- [x] done - `services/statica/core/projects/queries.ts`
- [x] done - `services/statica/core/provider.tsx`
- [x] done - `services/statica/core/query-client.ts`
- [x] done - `services/statica/core/realtime/hooks.ts`
- [x] done - `services/statica/core/realtime/index.ts`
- [x] done - `services/statica/core/realtime/provider.tsx`
- [x] done - `services/statica/core/realtime/use-realtime-sync.ts`
- [x] done - `services/statica/core/runtimes/hooks.ts`
- [x] done - `services/statica/core/runtimes/index.ts`
- [x] done - `services/statica/core/runtimes/mutations.ts`
- [x] done - `services/statica/core/runtimes/queries.ts`
- [x] done - `services/statica/core/tsconfig.json`
- [x] done - `services/statica/core/types/activity.ts`
- [x] done - `services/statica/core/types/agent.ts`
- [x] done - `services/statica/core/types/api.ts`
- [x] done - `services/statica/core/types/attachment.ts`
- [x] done - `services/statica/core/types/autopilot.ts`
- [x] done - `services/statica/core/types/chat.ts`
- [x] done - `services/statica/core/types/comment.ts`
- [x] done - `services/statica/core/types/events.ts`
- [x] done - `services/statica/core/types/inbox.ts`
- [x] done - `services/statica/core/types/index.ts`
- [x] done - `services/statica/core/types/issue.ts`
- [x] done - `services/statica/core/types/pin.ts`
- [x] done - `services/statica/core/types/project.ts`
- [x] done - `services/statica/core/types/storage.ts`
- [x] done - `services/statica/core/types/subscriber.ts`
- [x] done - `services/statica/core/types/workspace.ts`
- [x] done - `services/statica/core/utils.test.ts`
- [x] done - `services/statica/core/utils.ts`
- [x] done - `services/statica/core/vitest.config.ts`
- [x] done - `services/statica/core/workspace/hooks.ts`
- [x] done - `services/statica/core/workspace/index.ts`
- [x] done - `services/statica/core/workspace/mutations.ts`
- [x] done - `services/statica/core/workspace/queries.ts`
- [x] done - `services/statica/docker-compose.selfhost.yml`
- [x] done - `services/statica/docker-compose.yml`
- [x] done - `services/statica/docker/entrypoint.sh`
- [x] done - `services/statica/docs/docs/codex-sandbox-troubleshooting.md`
- [x] done - `services/statica/docs/docs/design.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-07-tanstack-query-migration.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-08-board-dnd-rewrite.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-08-drag-upload-enhancement.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-08-image-view-enhancement.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-08-monorepo-extraction.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-09-desktop-app.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-09-monorepo-extraction.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-09-upload-attachment-fixes.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-15-workspace-slug-url-refactor.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-16-remove-onboarding-and-fix-daemon-bootstrap.md`
- [x] done - `services/statica/docs/docs/plans/2026-04-16-unify-workspace-identity-resolver.md`
- [x] done - `services/statica/docs/docs/workspace-url-refactor-proposal.md`
- [x] done - `services/statica/e2e/e2e/auth.spec.ts`
- [x] done - `services/statica/e2e/e2e/comments.spec.ts`
- [x] done - `services/statica/e2e/e2e/env.ts`
- [x] done - `services/statica/e2e/e2e/fixtures.ts`
- [x] done - `services/statica/e2e/e2e/helpers.ts`
- [x] done - `services/statica/e2e/e2e/issues.spec.ts`
- [x] done - `services/statica/e2e/e2e/navigation.spec.ts`
- [x] done - `services/statica/e2e/e2e/settings.spec.ts`
- [x] done - `services/statica/e2e/none.md`
- [x] done - `services/statica/eslint-config/base.js`
- [x] done - `services/statica/eslint-config/next.js`
- [x] done - `services/statica/eslint-config/package.json`
- [x] done - `services/statica/eslint-config/react.js`
- [x] done - `services/statica/package.json`
- [x] done - `services/statica/packages/sdk/index.js`
- [x] done - `services/statica/packages/sdk/package.json`
- [x] done - `services/statica/playwright.config.ts`
- [x] done - `services/statica/pnpm-lock.yaml`
- [x] done - `services/statica/pnpm-workspace.yaml`
- [x] done - `services/statica/scripts/scripts/check.sh`
- [x] done - `services/statica/scripts/scripts/dev.sh`
- [x] done - `services/statica/scripts/scripts/ensure-postgres.sh`
- [x] done - `services/statica/scripts/scripts/init-worktree-env.sh`
- [x] done - `services/statica/scripts/scripts/install.sh`
- [x] done - `services/statica/server/dead_star/attribution.go`
- [x] done - `services/statica/server/dead_star/handler.go`
- [x] done - `services/statica/server/dead_star/model.go`
- [x] done - `services/statica/skills-lock.json`
- [x] done - `services/statica/tsconfig/base.json`
- [x] done - `services/statica/tsconfig/package.json`
- [x] done - `services/statica/tsconfig/react-library.json`
- [x] done - `services/statica/turbo.json`
- [x] done - `services/statica/ui/components.json`
- [x] done - `services/statica/ui/components/common/actor-avatar.tsx`
- [x] done - `services/statica/ui/components/common/emoji-picker.tsx`
- [x] done - `services/statica/ui/components/common/file-upload-button.tsx`
- [x] done - `services/statica/ui/components/common/mention-hover-card.tsx`
- [x] done - `services/statica/ui/components/common/multica-icon.tsx`
- [x] done - `services/statica/ui/components/common/quick-emoji-picker.tsx`
- [x] done - `services/statica/ui/components/common/reaction-bar.tsx`
- [x] done - `services/statica/ui/components/common/submit-button.tsx`
- [x] done - `services/statica/ui/components/common/theme-provider.tsx`
- [x] done - `services/statica/ui/components/ui/accordion.tsx`
- [x] done - `services/statica/ui/components/ui/alert-dialog.tsx`
- [x] done - `services/statica/ui/components/ui/alert.tsx`
- [x] done - `services/statica/ui/components/ui/aspect-ratio.tsx`
- [x] done - `services/statica/ui/components/ui/avatar.tsx`
- [x] done - `services/statica/ui/components/ui/badge.tsx`
- [x] done - `services/statica/ui/components/ui/breadcrumb.tsx`
- [x] done - `services/statica/ui/components/ui/button-group.tsx`
- [x] done - `services/statica/ui/components/ui/button.tsx`
- [x] done - `services/statica/ui/components/ui/calendar.tsx`
- [x] done - `services/statica/ui/components/ui/card.tsx`
- [x] done - `services/statica/ui/components/ui/carousel.tsx`
- [x] done - `services/statica/ui/components/ui/chart.tsx`
- [x] done - `services/statica/ui/components/ui/checkbox.tsx`
- [x] done - `services/statica/ui/components/ui/collapsible.tsx`
- [x] done - `services/statica/ui/components/ui/combobox.tsx`
- [x] done - `services/statica/ui/components/ui/command.tsx`
- [x] done - `services/statica/ui/components/ui/context-menu.tsx`
- [x] done - `services/statica/ui/components/ui/dialog.tsx`
- [x] done - `services/statica/ui/components/ui/direction.tsx`
- [x] done - `services/statica/ui/components/ui/drawer.tsx`
- [x] done - `services/statica/ui/components/ui/dropdown-menu.tsx`
- [x] done - `services/statica/ui/components/ui/empty.tsx`
- [x] done - `services/statica/ui/components/ui/field.tsx`
- [x] done - `services/statica/ui/components/ui/hover-card.tsx`
- [x] done - `services/statica/ui/components/ui/input-group.tsx`
- [x] done - `services/statica/ui/components/ui/input-otp.tsx`
- [x] done - `services/statica/ui/components/ui/input.tsx`
- [x] done - `services/statica/ui/components/ui/item.tsx`
- [x] done - `services/statica/ui/components/ui/kbd.tsx`
- [x] done - `services/statica/ui/components/ui/label.tsx`
- [x] done - `services/statica/ui/components/ui/menubar.tsx`
- [x] done - `services/statica/ui/components/ui/native-select.tsx`
- [x] done - `services/statica/ui/components/ui/navigation-menu.tsx`
- [x] done - `services/statica/ui/components/ui/pagination.tsx`
- [x] done - `services/statica/ui/components/ui/popover.tsx`
- [x] done - `services/statica/ui/components/ui/progress.tsx`
- [x] done - `services/statica/ui/components/ui/radio-group.tsx`
- [x] done - `services/statica/ui/components/ui/resizable.tsx`
- [x] done - `services/statica/ui/components/ui/scroll-area.tsx`
- [x] done - `services/statica/ui/components/ui/select.tsx`
- [x] done - `services/statica/ui/components/ui/separator.tsx`
- [x] done - `services/statica/ui/components/ui/sheet.tsx`
- [x] done - `services/statica/ui/components/ui/sidebar.tsx`
- [x] done - `services/statica/ui/components/ui/skeleton.tsx`
- [x] done - `services/statica/ui/components/ui/slider.tsx`
- [x] done - `services/statica/ui/components/ui/sonner.tsx`
- [x] done - `services/statica/ui/components/ui/spinner.tsx`
- [x] done - `services/statica/ui/components/ui/switch.tsx`
- [x] done - `services/statica/ui/components/ui/table.tsx`
- [x] done - `services/statica/ui/components/ui/tabs.tsx`
- [x] done - `services/statica/ui/components/ui/textarea.tsx`
- [x] done - `services/statica/ui/components/ui/toggle-group.tsx`
- [x] done - `services/statica/ui/components/ui/toggle.tsx`
- [x] done - `services/statica/ui/components/ui/tooltip.tsx`
- [x] done - `services/statica/ui/eslint.config.mjs`
- [x] done - `services/statica/ui/hooks/use-auto-scroll.ts`
- [x] done - `services/statica/ui/hooks/use-mobile.ts`
- [x] done - `services/statica/ui/hooks/use-scroll-fade.ts`
- [x] done - `services/statica/ui/lib/utils.ts`
- [x] done - `services/statica/ui/markdown/CodeBlock.tsx`
- [x] done - `services/statica/ui/markdown/Markdown.tsx`
- [x] done - `services/statica/ui/markdown/StreamingMarkdown.tsx`
- [x] done - `services/statica/ui/markdown/file-cards.ts`
- [x] done - `services/statica/ui/markdown/index.ts`
- [x] done - `services/statica/ui/markdown/linkify.ts`
- [x] done - `services/statica/ui/markdown/mentions.ts`
- [x] done - `services/statica/ui/package.json`
- [x] done - `services/statica/ui/styles/base.css`
- [x] done - `services/statica/ui/styles/tokens.css`
- [x] done - `services/statica/ui/tsconfig.json`
- [x] done - `services/statica/views/agents/components/agent-detail.tsx`
- [x] done - `services/statica/views/agents/components/agent-list-item.tsx`
- [x] done - `services/statica/views/agents/components/agents-page.tsx`
- [x] done - `services/statica/views/agents/components/create-agent-dialog.tsx`
- [x] done - `services/statica/views/agents/components/index.ts`
- [x] done - `services/statica/views/agents/components/tabs/custom-args-tab.tsx`
- [x] done - `services/statica/views/agents/components/tabs/env-tab.tsx`
- [x] done - `services/statica/views/agents/components/tabs/instructions-tab.tsx`
- [x] done - `services/statica/views/agents/components/tabs/settings-tab.tsx`
- [x] done - `services/statica/views/agents/components/tabs/skills-tab.tsx`
- [x] done - `services/statica/views/agents/components/tabs/tasks-tab.test.tsx`
- [x] done - `services/statica/views/agents/components/tabs/tasks-tab.tsx`
- [x] done - `services/statica/views/agents/config.ts`
- [x] done - `services/statica/views/agents/index.ts`
- [x] done - `services/statica/views/auth/index.ts`
- [x] done - `services/statica/views/auth/login-page.test.tsx`
- [x] done - `services/statica/views/auth/login-page.tsx`
- [x] done - `services/statica/views/auth/use-logout.ts`
- [x] done - `services/statica/views/autopilots/components/autopilot-detail-page.tsx`
- [x] done - `services/statica/views/autopilots/components/autopilots-page.tsx`
- [x] done - `services/statica/views/autopilots/components/index.ts`
- [x] done - `services/statica/views/autopilots/components/trigger-config.tsx`
- [x] done - `services/statica/views/chat/components/chat-fab.tsx`
- [x] done - `services/statica/views/chat/components/chat-input.tsx`
- [x] done - `services/statica/views/chat/components/chat-message-list.tsx`
- [x] done - `services/statica/views/chat/components/chat-resize-handles.tsx`
- [x] done - `services/statica/views/chat/components/chat-session-history.tsx`
- [x] done - `services/statica/views/chat/components/chat-window.tsx`
- [x] done - `services/statica/views/chat/components/use-chat-resize.ts`
- [x] done - `services/statica/views/chat/index.ts`
- [x] done - `services/statica/views/common/actor-avatar.tsx`
- [x] done - `services/statica/views/common/markdown.tsx`
- [x] done - `services/statica/views/editor/bubble-menu.tsx`
- [x] done - `services/statica/views/editor/content-editor.css`
- [x] done - `services/statica/views/editor/content-editor.test.tsx`
- [x] done - `services/statica/views/editor/content-editor.tsx`
- [x] done - `services/statica/views/editor/extensions/code-block-view.tsx`
- [x] done - `services/statica/views/editor/extensions/file-card.tsx`
- [x] done - `services/statica/views/editor/extensions/file-upload.ts`
- [x] done - `services/statica/views/editor/extensions/image-view.tsx`
- [x] done - `services/statica/views/editor/extensions/index.ts`
- [x] done - `services/statica/views/editor/extensions/markdown-paste.ts`
- [x] done - `services/statica/views/editor/extensions/mention-extension.ts`
- [x] done - `services/statica/views/editor/extensions/mention-suggestion.test.tsx`
- [x] done - `services/statica/views/editor/extensions/mention-suggestion.tsx`
- [x] done - `services/statica/views/editor/extensions/mention-view.tsx`
- [x] done - `services/statica/views/editor/extensions/submit-shortcut.ts`
- [x] done - `services/statica/views/editor/file-drop-overlay.tsx`
- [x] done - `services/statica/views/editor/index.ts`
- [x] done - `services/statica/views/editor/link-hover-card.tsx`
- [x] done - `services/statica/views/editor/readonly-content.tsx`
- [x] done - `services/statica/views/editor/title-editor.css`
- [x] done - `services/statica/views/editor/title-editor.tsx`
- [x] done - `services/statica/views/editor/use-file-drop-zone.ts`
- [x] done - `services/statica/views/editor/utils/clipboard.ts`
- [x] done - `services/statica/views/editor/utils/link-handler.ts`
- [x] done - `services/statica/views/editor/utils/preprocess.ts`
- [x] done - `services/statica/views/eslint.config.mjs`
- [x] done - `services/statica/views/inbox/components/inbox-detail-label.tsx`
- [x] done - `services/statica/views/inbox/components/inbox-list-item.tsx`
- [x] done - `services/statica/views/inbox/components/inbox-page.tsx`
- [x] done - `services/statica/views/inbox/components/index.ts`
- [x] done - `services/statica/views/inbox/index.ts`
- [x] done - `services/statica/views/invite/index.ts`
- [x] done - `services/statica/views/invite/invite-page.tsx`
- [x] done - `services/statica/views/issues/components/agent-live-card.tsx`
- [x] done - `services/statica/views/issues/components/agent-transcript-dialog.tsx`
- [x] done - `services/statica/views/issues/components/backlog-agent-hint-dialog.tsx`
- [x] done - `services/statica/views/issues/components/batch-action-toolbar.tsx`
- [x] done - `services/statica/views/issues/components/board-card.tsx`
- [x] done - `services/statica/views/issues/components/board-column.tsx`
- [x] done - `services/statica/views/issues/components/board-view.tsx`
- [x] done - `services/statica/views/issues/components/comment-card.tsx`
- [x] done - `services/statica/views/issues/components/comment-input.tsx`
- [x] done - `services/statica/views/issues/components/index.ts`
- [x] done - `services/statica/views/issues/components/infinite-scroll-sentinel.tsx`
- [x] done - `services/statica/views/issues/components/issue-detail.test.tsx`
- [x] done - `services/statica/views/issues/components/issue-detail.tsx`
- [x] done - `services/statica/views/issues/components/issue-mention-card.tsx`
- [x] done - `services/statica/views/issues/components/issues-header.tsx`
- [x] done - `services/statica/views/issues/components/issues-page.test.tsx`
- [x] done - `services/statica/views/issues/components/issues-page.tsx`
- [x] done - `services/statica/views/issues/components/list-row.tsx`
- [x] done - `services/statica/views/issues/components/list-view.tsx`
- [x] done - `services/statica/views/issues/components/pickers/assignee-picker.tsx`
- [x] done - `services/statica/views/issues/components/pickers/due-date-picker.tsx`
- [x] done - `services/statica/views/issues/components/pickers/index.ts`
- [x] done - `services/statica/views/issues/components/pickers/priority-picker.tsx`
- [x] done - `services/statica/views/issues/components/pickers/property-picker.tsx`
- [x] done - `services/statica/views/issues/components/pickers/status-picker.tsx`
- [x] done - `services/statica/views/issues/components/priority-icon.tsx`
- [x] done - `services/statica/views/issues/components/progress-ring.tsx`
- [x] done - `services/statica/views/issues/components/reply-input.tsx`
- [x] done - `services/statica/views/issues/components/status-icon.tsx`
- [x] done - `services/statica/views/issues/hooks/index.ts`
- [x] done - `services/statica/views/issues/hooks/use-issue-reactions.ts`
- [x] done - `services/statica/views/issues/hooks/use-issue-subscribers.ts`
- [x] done - `services/statica/views/issues/hooks/use-issue-timeline.ts`
- [x] done - `services/statica/views/issues/utils/filter.test.ts`
- [x] done - `services/statica/views/issues/utils/filter.ts`
- [x] done - `services/statica/views/issues/utils/redact.test.ts`
- [x] done - `services/statica/views/issues/utils/redact.ts`
- [x] done - `services/statica/views/issues/utils/sort.ts`
- [x] done - `services/statica/views/layout/app-sidebar.tsx`
- [x] done - `services/statica/views/layout/dashboard-guard.tsx`
- [x] done - `services/statica/views/layout/dashboard-layout.tsx`
- [x] done - `services/statica/views/layout/index.ts`
- [x] done - `services/statica/views/layout/page-header.tsx`
- [x] done - `services/statica/views/layout/use-dashboard-guard.ts`
- [x] done - `services/statica/views/layout/workspace-loader.tsx`
- [x] done - `services/statica/views/modals/create-issue.test.tsx`
- [x] done - `services/statica/views/modals/create-issue.tsx`
- [x] done - `services/statica/views/modals/create-project.tsx`
- [x] done - `services/statica/views/modals/create-workspace.test.tsx`
- [x] done - `services/statica/views/modals/create-workspace.tsx`
- [x] done - `services/statica/views/modals/registry.tsx`
- [x] done - `services/statica/views/my-issues/components/my-issues-header.tsx`
- [x] done - `services/statica/views/my-issues/components/my-issues-page.tsx`
- [x] done - `services/statica/views/my-issues/index.ts`
- [x] done - `services/statica/views/navigation/app-link.tsx`
- [x] done - `services/statica/views/navigation/context.tsx`
- [x] done - `services/statica/views/navigation/index.ts`
- [x] done - `services/statica/views/navigation/types.ts`
- [x] done - `services/statica/views/package.json`
- [x] done - `services/statica/views/platform/index.ts`
- [x] done - `services/statica/views/platform/use-immersive-mode.ts`
- [x] done - `services/statica/views/projects/components/index.ts`
- [x] done - `services/statica/views/projects/components/project-detail.tsx`
- [x] done - `services/statica/views/projects/components/project-issue-metrics.test.ts`
- [x] done - `services/statica/views/projects/components/project-issue-metrics.ts`
- [x] done - `services/statica/views/projects/components/project-picker.tsx`
- [x] done - `services/statica/views/projects/components/projects-page.tsx`
- [x] done - `services/statica/views/runtimes/components/charts/activity-heatmap.tsx`
- [x] done - `services/statica/views/runtimes/components/charts/daily-cost-chart.tsx`
- [x] done - `services/statica/views/runtimes/components/charts/daily-token-chart.tsx`
- [x] done - `services/statica/views/runtimes/components/charts/hourly-activity-chart.tsx`
- [x] done - `services/statica/views/runtimes/components/charts/index.ts`
- [x] done - `services/statica/views/runtimes/components/charts/model-distribution-chart.tsx`
- [x] done - `services/statica/views/runtimes/components/index.ts`
- [x] done - `services/statica/views/runtimes/components/ping-section.tsx`
- [x] done - `services/statica/views/runtimes/components/provider-logo.tsx`
- [x] done - `services/statica/views/runtimes/components/runtime-detail.tsx`
- [x] done - `services/statica/views/runtimes/components/runtime-list.tsx`
- [x] done - `services/statica/views/runtimes/components/runtimes-page.tsx`
- [x] done - `services/statica/views/runtimes/components/shared.tsx`
- [x] done - `services/statica/views/runtimes/components/update-section.tsx`
- [x] done - `services/statica/views/runtimes/components/usage-section.tsx`
- [x] done - `services/statica/views/runtimes/index.ts`
- [x] done - `services/statica/views/runtimes/utils.ts`
- [x] done - `services/statica/views/search/index.ts`
- [x] done - `services/statica/views/search/search-command.test.tsx`
- [x] done - `services/statica/views/search/search-command.tsx`
- [x] done - `services/statica/views/search/search-store.ts`
- [x] done - `services/statica/views/search/search-trigger.tsx`
- [x] done - `services/statica/views/settings/components/account-tab.tsx`
- [x] done - `services/statica/views/settings/components/appearance-tab.tsx`
- [x] done - `services/statica/views/settings/components/delete-workspace-dialog.test.tsx`
- [x] done - `services/statica/views/settings/components/delete-workspace-dialog.tsx`
- [x] done - `services/statica/views/settings/components/index.ts`
- [x] done - `services/statica/views/settings/components/members-tab.tsx`
- [x] done - `services/statica/views/settings/components/repositories-tab.tsx`
- [x] done - `services/statica/views/settings/components/settings-page.tsx`
- [x] done - `services/statica/views/settings/components/tokens-tab.tsx`
- [x] done - `services/statica/views/settings/components/workspace-tab.tsx`
- [x] done - `services/statica/views/settings/index.ts`
- [x] done - `services/statica/views/skills/components/file-tree.tsx`
- [x] done - `services/statica/views/skills/components/file-viewer.tsx`
- [x] done - `services/statica/views/skills/components/index.ts`
- [x] done - `services/statica/views/skills/components/skills-page.tsx`
- [x] done - `services/statica/views/skills/index.ts`
- [x] done - `services/statica/views/test/setup.ts`
- [x] done - `services/statica/views/tsconfig.json`
- [x] done - `services/statica/views/vitest.config.ts`
- [x] done - `services/statica/views/workspace/create-workspace-form.test.tsx`
- [x] done - `services/statica/views/workspace/create-workspace-form.tsx`
- [x] done - `services/statica/views/workspace/new-workspace-page.tsx`
- [x] done - `services/statica/views/workspace/no-access-page.test.tsx`
- [x] done - `services/statica/views/workspace/no-access-page.tsx`
- [x] done - `services/statica/views/workspace/paths-hooks.test.tsx`
- [x] done - `services/statica/views/workspace/slug.test.ts`
- [x] done - `services/statica/views/workspace/slug.ts`
- [x] done - `services/statica/views/workspace/use-workspace-seen.test.ts`
- [x] done - `services/statica/views/workspace/use-workspace-seen.ts`
- [x] done - `services/statica/views/workspace/workspace-avatar.tsx`

#### SDKs (20)

- [x] done - `company-os-sdk/README.md`
- [x] done - `company-os-sdk/docs/access-model.md`
- [x] done - `company-os-sdk/docs/demo-script.md`
- [x] done - `company-os-sdk/docs/hosted-scale-architecture.md`
- [x] done - `company-os-sdk/docs/managed-hosting.md`
- [x] done - `company-os-sdk/docs/product-deck.md`
- [x] done - `company-os-sdk/examples/python_quickstart.py`
- [x] done - `company-os-sdk/examples/typescript-quickstart.mjs`
- [x] done - `company-os-sdk/openapi/company-os.openapi.yaml`
- [x] done - `company-os-sdk/python/README.md`
- [x] done - `company-os-sdk/python/company_os_sdk/__init__.py`
- [x] done - `company-os-sdk/python/company_os_sdk/client.py`
- [x] done - `company-os-sdk/python/pyproject.toml`
- [x] done - `company-os-sdk/scripts/check_contract.py`
- [x] done - `company-os-sdk/scripts/run_example_smoke.sh`
- [x] done - `company-os-sdk/scripts/sdk_example_server.py`
- [x] done - `company-os-sdk/typescript/README.md`
- [x] done - `company-os-sdk/typescript/package.json`
- [x] done - `company-os-sdk/typescript/src/index.ts`
- [x] done - `company-os-sdk/typescript/tsconfig.json`

#### Scripts (132)

- [x] done - `company-os-up.sh`
- [x] done - `scripts/agent-chat-capability-matrix-check.sh`
- [x] done - `scripts/agent-chat-endpoint-check.sh`
- [x] done - `scripts/agent-os-milestone1-smoke.sh`
- [x] done - `scripts/agent-red-squigglies.sh`
- [x] done - `scripts/agent-red-squigglies.test.mjs`
- [x] done - `scripts/aggregate_task_trail_telemetry.py`
- [x] done - `scripts/bootstrap.sh`
- [x] done - `scripts/cargo-reliable.sh`
- [x] done - `scripts/check-http-api-line-budget.sh`
- [x] done - `scripts/check-memory-arbitrator-writes.sh`
- [x] done - `scripts/check_company_drift.py`
- [x] done - `scripts/claude-harness-parity-audit.sh`
- [x] done - `scripts/claude_proxy.mjs`
- [x] done - `scripts/colgrep-company-workspace.sh`
- [x] done - `scripts/company-os-agent-chat-meta-harness-smoke.sh`
- [x] done - `scripts/company-os-browser-harness-marker.mjs`
- [x] done - `scripts/company-os-e2e-smoke.sh`
- [x] done - `scripts/company-os-execution-harness-contract.test.mjs`
- [x] done - `scripts/company-os-execution-profile-smoke.sh`
- [x] done - `scripts/company-os-external-adapter-contract.test.mjs`
- [x] done - `scripts/company-os-free-model-smoke.sh`
- [x] done - `scripts/company-os-freeflow-vocab.sh`
- [x] done - `scripts/company-os-harness-fil-one-archive.sh`
- [x] done - `scripts/company-os-harness.sh`
- [x] done - `scripts/company-os-import-orchestra-skills.sh`
- [x] done - `scripts/company-os-infra-contracts.sh`
- [x] done - `scripts/company-os-meta-harness-ax.sh`
- [x] done - `scripts/company-os-meta-harness-ideal.sh`
- [x] done - `scripts/company-os-new-operator-smoke.sh`
- [x] done - `scripts/company-os-ollama-eval-up.sh`
- [x] done - `scripts/company-os-reflex-openrouter-smoke.sh`
- [x] done - `scripts/company-os-sacred-loops.sh`
- [x] done - `scripts/company-os-truth.sh`
- [x] done - `scripts/company-os-up.sh`
- [x] done - `scripts/company-os-worker-read-smoke.sh`
- [x] done - `scripts/company_os_postgres.sh`
- [x] done - `scripts/company_os_postgres_local.sh`
- [x] done - `scripts/compare_hsm_native_results.py`
- [x] done - `scripts/context_benchmark.sh`
- [x] done - `scripts/demo_multi_agent.sh`
- [x] done - `scripts/document-parse-smoke.sh`
- [x] done - `scripts/ensure-harbor-litellm-deps.sh`
- [x] done - `scripts/eval_memory_ablation.sh`
- [x] done - `scripts/eval_scheduler.sh`
- [x] done - `scripts/extract_claude_code_from_npm.sh`
- [x] done - `scripts/generate-architecture-md.sh`
- [x] done - `scripts/generate-audit-inventory.mjs`
- [x] done - `scripts/harbor-claude-code-openrouter.sh`
- [x] done - `scripts/harbor-ollama.sh`
- [x] done - `scripts/harbor-openrouter-free.sh`
- [x] done - `scripts/harbor-workshop-rerun.sh`
- [x] done - `scripts/import_qwen9b.sh`
- [x] done - `scripts/import_qwen_q3km.sh`
- [x] done - `scripts/install-document-parsers.sh`
- [x] done - `scripts/kb-builder-via-srt.sh`
- [x] done - `scripts/lib/company-os-unified-harness.sh`
- [x] done - `scripts/lib/hsm_intel_context.py`
- [x] done - `scripts/lint_markdown.py`
- [x] done - `scripts/lm-eval-company-os.sh`
- [x] done - `scripts/memory-rerank-bridge.py`
- [x] done - `scripts/meta-harness/belief_state.py`
- [x] done - `scripts/meta-harness/company_os_code_tools.py`
- [x] done - `scripts/meta-harness/company_os_delta_apply.py`
- [x] done - `scripts/meta-harness/company_os_llm_refiner.py`
- [x] done - `scripts/meta-harness/company_os_overlay_from_delta.py`
- [x] done - `scripts/meta-harness/company_os_prm_score.py`
- [x] done - `scripts/meta-harness/company_os_promote_delta.py`
- [x] done - `scripts/meta-harness/company_os_promote_runtime_policy.py`
- [x] done - `scripts/meta-harness/company_os_promote_trace_router.py`
- [x] done - `scripts/meta-harness/company_os_refiner_pass.py`
- [x] done - `scripts/meta-harness/company_os_task_overlay.py`
- [x] done - `scripts/meta-harness/company_os_training_dry_run.py`
- [x] done - `scripts/meta-harness/company_os_training_export.py`
- [x] done - `scripts/meta-harness/ensure_venv.sh`
- [x] done - `scripts/meta-harness/evaluate_turn.py`
- [x] done - `scripts/meta-harness/failure_taxonomy.py`
- [x] done - `scripts/meta-harness/flash_evolve_eval.py`
- [x] done - `scripts/meta-harness/gepa_task_prompt_optimizer.py`
- [x] done - `scripts/meta-harness/harness_delta_filled.py`
- [x] done - `scripts/meta-harness/kpi_verifier.py`
- [x] done - `scripts/meta-harness/meta_harness.py`
- [x] done - `scripts/meta-harness/migrations/001_eval_tables.sql`
- [x] done - `scripts/meta-harness/pack_loader.py`
- [x] done - `scripts/meta-harness/persist.py`
- [x] done - `scripts/meta-harness/preflight_ollama.py`
- [x] done - `scripts/meta-harness/preflight_stack.py`
- [x] done - `scripts/meta-harness/proposer.py`
- [x] done - `scripts/meta-harness/smol_code_turn.py`
- [x] done - `scripts/meta-harness/test_company_os_code_tools.py`
- [x] done - `scripts/meta-harness/test_company_os_delta_apply.py`
- [x] done - `scripts/meta-harness/test_company_os_llm_refiner.py`
- [x] done - `scripts/meta-harness/test_company_os_overlay_from_delta.py`
- [x] done - `scripts/meta-harness/test_company_os_promote_and_m5.py`
- [x] done - `scripts/meta-harness/test_company_os_refiner_pass.py`
- [x] done - `scripts/meta-harness/test_evaluate_turn_ax.py`
- [x] done - `scripts/meta-harness/test_evaluate_turn_worker_boundary.py`
- [x] done - `scripts/meta-harness/test_flash_evolve_eval.py`
- [x] done - `scripts/meta-harness/test_gepa_task_prompt_optimizer.py`
- [x] done - `scripts/meta-harness/test_hsm_intel_context.py`
- [x] done - `scripts/nemotron-sglang-eval-matrix.sh`
- [x] done - `scripts/nemotron-sglang-smoke.sh`
- [x] done - `scripts/nemotron-sglang-up.sh`
- [x] done - `scripts/ollama-prewarm.sh`
- [x] done - `scripts/ollama-pull-chat-model.sh`
- [x] done - `scripts/patch_brand_growth.py`
- [x] done - `scripts/patch_canonicalize.py`
- [x] done - `scripts/patch_company_packs.py`
- [x] done - `scripts/patch_mechanical_rules.py`
- [x] done - `scripts/pdf-ocr-smoke.sh`
- [x] done - `scripts/portable_base64.sh`
- [x] done - `scripts/refiner-hsm-eval-smoke.sh`
- [x] done - `scripts/refiner-jsonl-pass.py`
- [x] done - `scripts/run-meta-harness-ollama-8.sh`
- [x] done - `scripts/run-meta-harness-then-harbor-ollama.sh`
- [x] done - `scripts/run_company_eval.sh`
- [x] done - `scripts/run_hsm_native.sh`
- [x] done - `scripts/run_regression_stack.sh`
- [x] done - `scripts/security-endpoint-telemetry-contract.test.mjs`
- [x] done - `scripts/security-endpoint-telemetry-smoke.sh`
- [x] done - `scripts/smoke_e2e.sh`
- [x] done - `scripts/srt-smoke-destructive.sh`
- [x] done - `scripts/test-pdf-extract.sh`
- [x] done - `scripts/test_refiner_jsonl_pass.py`
- [x] done - `scripts/trace-router/ab-smoke.sh`
- [x] done - `scripts/trace-router/nightly-train-activate.sh`
- [x] done - `scripts/trace-router/smoke.sh`
- [x] done - `scripts/trace-router/train_router.py`
- [x] done - `scripts/update_company_packs.py`
- [x] done - `scripts/update_company_packs.sh`
- [x] done - `scripts/verified-task-run-alpha-pack-smoke.mjs`
- [x] done - `scripts/verify-extracted-harnesses.sh`

#### Config/schema/templates (96)

- [x] done - `Cargo.toml`
- [x] done - `architecture/hsm-ii-blueprint.ron`
- [x] done - `clippy.toml`
- [x] done - `companies-lock.json`
- [x] done - `compose/company-os-postgres.yml`
- [x] done - `config.json`
- [x] done - `config/COMPANY_OS_HARNESS.md`
- [x] done - `config/COMPANY_OS_INTEGRATIONS.md`
- [x] done - `config/COMPANY_OS_UNIFIED_STACK.md`
- [x] done - `config/FREEFLOW_COMPANY_OS.md`
- [x] done - `config/OLLAMA_AGENT_CHAT.md`
- [x] done - `config/POWER_MODE_COMPANY_OS.md`
- [x] done - `config/company-os-execution-harness.json`
- [x] done - `config/company-os-truth.json`
- [x] done - `config/company_os_harness/active-policy.example.json`
- [x] done - `config/eval_gold.example.json`
- [x] done - `config/examples/graphjin-context.example.json`
- [x] done - `config/external_benchmark.example.json`
- [x] done - `config/external_claw_code.example.json`
- [x] done - `config/external_suite.example.json`
- [x] done - `config/external_yc_bench.example.json`
- [x] done - `config/external_yc_bench_seed10.json`
- [x] done - `config/external_yc_bench_seed6.json`
- [x] done - `config/external_yc_bench_seed7.json`
- [x] done - `config/external_yc_bench_seed8.json`
- [x] done - `config/external_yc_bench_seed9.json`
- [x] done - `config/gepa-meta-harness-overrides.json`
- [x] done - `config/gepa.example.yaml`
- [x] done - `config/hsm_harness.example.json`
- [x] done - `config/operations.yaml`
- [x] done - `config/verified-task-run-alpha-pack.json`
- [x] done - `deploy/company-os/fly.toml`
- [x] done - `docker-compose.company-os.yml`
- [x] done - `eval-packs/_template.yaml`
- [x] done - `eval-packs/kdense-robustness.yaml`
- [x] done - `infrastructure/config/grafana/datasources/prometheus.yml`
- [x] done - `infrastructure/config/prometheus.yml`
- [x] done - `infrastructure/docker/docker-compose.yml`
- [x] done - `railway.toml`
- [x] done - `schemas/company_eval_pack.v1.json`
- [x] done - `schemas/company_os_action_event.v1.json`
- [x] done - `schemas/company_os_agent_definition.v1.json`
- [x] done - `schemas/company_os_dynamic_workflow.v1.json`
- [x] done - `schemas/company_os_rollout_shard.v1.json`
- [x] done - `skills-lock.json`
- [x] done - `templates/business/knowledge/common_tenant_questions.md`
- [x] done - `templates/business/knowledge/manager_reply_style.md`
- [x] done - `templates/business/pack.example.yaml`
- [x] done - `templates/business/personas/admin_email_samples.md`
- [x] done - `templates/business/policies/late_rent.md`
- [x] done - `templates/business/starters/construction_trades/knowledge/scope_and_warranty.md`
- [x] done - `templates/business/starters/construction_trades/pack.yaml`
- [x] done - `templates/business/starters/construction_trades/policies/site_safety_basics.md`
- [x] done - `templates/business/starters/generic_smb/knowledge/services_and_pricing.md`
- [x] done - `templates/business/starters/generic_smb/pack.yaml`
- [x] done - `templates/business/starters/generic_smb/personas/owner_voice_sample.md`
- [x] done - `templates/business/starters/generic_smb/policies/general_safety.md`
- [x] done - `templates/business/starters/gestion_velora/knowledge/declaration_and_rules_playbook.md`
- [x] done - `templates/business/starters/gestion_velora/knowledge/icp_and_proof_points.md`
- [x] done - `templates/business/starters/gestion_velora/knowledge/integrated_governing_docs.md`
- [x] done - `templates/business/starters/gestion_velora/pack.yaml`
- [x] done - `templates/business/starters/gestion_velora/policies/brand_guardrails.md`
- [x] done - `templates/business/starters/marketing_solo/knowledge/icp_and_proof_points.md`
- [x] done - `templates/business/starters/marketing_solo/pack.yaml`
- [x] done - `templates/business/starters/marketing_solo/policies/brand_guardrails.md`
- [x] done - `templates/business/starters/online_commerce_squad/knowledge/commerce_workflow_playbook.md`
- [x] done - `templates/business/starters/online_commerce_squad/knowledge/dspy_gepa_hsm_bridge.md`
- [x] done - `templates/business/starters/online_commerce_squad/knowledge/icp_and_proof_points.md`
- [x] done - `templates/business/starters/online_commerce_squad/pack.yaml`
- [x] done - `templates/business/starters/online_commerce_squad/policies/brand_guardrails.md`
- [x] done - `templates/business/starters/online_services/knowledge/offer_and_sla.md`
- [x] done - `templates/business/starters/online_services/pack.yaml`
- [x] done - `templates/business/starters/online_services/policies/client_boundaries.md`
- [x] done - `templates/business/starters/property_management/knowledge/faq_tenants.md`
- [x] done - `templates/business/starters/property_management/pack.yaml`
- [x] done - `templates/business/starters/property_management/personas/pm_reply_samples.md`
- [x] done - `templates/business/starters/property_management/policies/tenant_comms.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/billing_chargeback_guide.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/comprehensive_building_guide.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/declaration_and_rules_playbook.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/enticy_resident_rules_compendium.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/enticy_scenarios_admin_legal_synthesis.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/icp_and_proof_points.md`
- [x] done - `templates/business/starters/velora_enticy/knowledge/integrated_governing_docs.md`
- [x] done - `templates/business/starters/velora_enticy/pack.yaml`
- [x] done - `templates/business/starters/velora_enticy/policies/brand_guardrails.md`
- [x] done - `templates/company-os/AGENTS.snippet.md`
- [x] done - `templates/company_os/onboarding_contracts/ecommerce_ops_v1.yaml`
- [x] done - `templates/company_os/onboarding_contracts/generic_smb_core_v1.yaml`
- [x] done - `templates/company_os/onboarding_contracts/property_management_ops_v1.yaml`
- [x] done - `templates/hsmii/AGENTS.coowner_manager.example.md`
- [x] done - `templates/hsmii/operations.example.yaml`
- [x] done - `templates/hsmii/policy.example.yaml`
- [x] done - `templates/hsmii/prompt_routes.example.yaml`
- [x] done - `templates/hsmii/skills/README.md`
- [x] done - `templates/hsmii/skills/plan/SKILL.md`

#### Skills/agent tools (50)

- [x] done - `agent_tools/manim-video/SKILL.md`
- [x] done - `agent_tools/manim-video/references/camera-motion-language.md`
- [x] done - `agent_tools/manim-video/references/render-and-post.md`
- [x] done - `agent_tools/manim-video/references/scene-architecture.md`
- [x] done - `agent_tools/manim-video/references/storyboard-and-timing.md`
- [x] done - `agent_tools/manim-video/references/typography-and-annotations.md`
- [x] done - `agent_tools/p5js-creative-coding/SKILL.md`
- [x] done - `agent_tools/p5js-creative-coding/references/composition-patterns.md`
- [x] done - `agent_tools/p5js-creative-coding/references/motion-recipes.md`
- [x] done - `agent_tools/p5js-creative-coding/references/performance-checklist.md`
- [x] done - `agent_tools/scripts/kuramoto_protocol_eval.py`
- [x] done - `agent_tools/scripts/kuramoto_structural_tune.py`
- [x] done - `agent_tools/scripts/kuramoto_sweep_select.py`
- [x] done - `agent_tools/scripts/plot_results.py`
- [x] done - `agent_tools/scripts/test_abliterated.sh`
- [x] done - `agent_tools/scripts/test_model.sh`
- [x] done - `agent_tools/visual-explainer/SKILL.md`
- [x] done - `agent_tools/visual-explainer/references/css-patterns.md`
- [x] done - `agent_tools/visual-explainer/references/libraries.md`
- [x] done - `agent_tools/visual-explainer/references/responsive-nav.md`
- [x] done - `agent_tools/visual-explainer/templates/architecture.html`
- [x] done - `agent_tools/visual-explainer/templates/data-table.html`
- [x] done - `agent_tools/visual-explainer/templates/mermaid-flowchart.html`
- [x] done - `skills/colgrep-company-os/SKILL.md`
- [x] done - `skills/company-os-closed-loops/SKILL.md`
- [x] done - `skills/context-engineering/context-compression/SKILL.md`
- [x] done - `skills/context-engineering/context-degradation/SKILL.md`
- [x] done - `skills/context-engineering/harness-engineering/SKILL.md`
- [x] done - `skills/context-engineering/tool-design/SKILL.md`
- [x] done - `skills/document-parsing-company-os/SKILL.md`
- [x] done - `skills/document-sandbox-company-os/SKILL.md`
- [x] done - `skills/gepa-optimize-anything/ARCHITECTURE.md`
- [x] done - `skills/gepa-optimize-anything/SKILL.md`
- [x] done - `skills/gepa-optimize-anything/evals/rubric.md`
- [x] done - `skills/gepa-optimize-anything/evals/rubrics/agent.md`
- [x] done - `skills/gepa-optimize-anything/evals/rubrics/prompt.md`
- [x] done - `skills/gepa-optimize-anything/evals/rubrics/skill.md`
- [x] done - `skills/gepa-optimize-anything/scripts/artifact_io.py`
- [x] done - `skills/gepa-optimize-anything/scripts/persist_results.py`
- [x] done - `skills/gepa-optimize-anything/scripts/run_local.py`
- [x] done - `skills/gepa-optimize-anything/scripts/run_remote.py`
- [x] done - `skills/gepa-optimize-anything/scripts/self_optimize.sh`
- [x] done - `skills/gepa-optimize-anything/tests/integration_test.py`
- [x] done - `skills/gepa-optimize-anything/tests/unit_tests.rs`
- [x] done - `skills/llm-tool-skill-reasoning/SKILL.md`
- [x] done - `skills/predict-rlm/SKILL.md`
- [x] done - `skills/predict-rlm/references/TEMPLATES.md`
- [x] done - `skills/research-experiment-loop/SKILL.md`
- [x] done - `skills/research-experiment-loop/references/EXPERIMENT_SPEC_CHECKLIST.md`
- [x] done - `skills/skillopt-skillclaw/SKILL.md`

#### Tests/evals/examples (34)

- [x] done - `eval/harbor-tasks/README.md`
- [x] done - `eval/harbor-tasks/examples/sample-trajectory.annotated.json`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/README.md`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/environment/turn_summary.json`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/instruction.md`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/solution/solve.sh`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/task.toml`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/tests/test.sh`
- [x] done - `eval/harbor-tasks/hsm-tool-evidence-gate/tests/test_outputs.py`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/README.md`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/instruction.md`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/instruction.v2.md`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/solution/solve.sh`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/task.toml`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/tests/test.sh`
- [x] done - `eval/harbor-tasks/hsm-verdict-gate/tests/test_outputs.py`
- [x] done - `eval/hil_bench_tasks.smoke.json`
- [x] done - `examples/company-os/customer-complaint-sop-example.json`
- [x] done - `examples/python_quickstart.py`
- [x] done - `test_suite/communication_tests.rs`
- [x] done - `test_suite/council_tests.rs`
- [x] done - `test_suite/dks_tests.rs`
- [x] done - `test_suite/e2e_workflow_test.rs`
- [x] done - `test_suite/integration_tests.rs`
- [x] done - `test_suite/optimize_anything_integration_tests.rs`
- [x] done - `test_suite/stigmergic_council_tests.rs`
- [x] done - `tests/ab_benchmark.rs`
- [x] done - `tests/cass_distill_smoke.rs`
- [x] done - `tests/company_os_routes.rs`
- [x] done - `tests/company_os_sacred_loops.rs`
- [x] done - `tests/harness_gaps.rs`
- [x] done - `tests/harness_runtime.rs`
- [x] done - `tests/llm_stream_api.rs`
- [x] done - `tests/model_resolution.rs`

#### Docs as executable/operator inputs (159)

- [x] done - `AGENTS.md`
- [x] done - `ARCHITECTURE.generated.md`
- [x] done - `ARCHITECTURE.md`
- [x] done - `GOLDEN_PATH.md`
- [x] done - `README.md`
- [x] done - `claudedocs/HSM_II_COMPLETE_SYSTEM_REFERENCE.md`
- [x] done - `claudedocs/MULTI_TENANT_SAAS_ARCHITECTURE.md`
- [x] done - `claudedocs/STIGMERGIC_DREAM_CONSOLIDATION.md`
- [x] done - `claudedocs/meta-harness-domain-spec.md`
- [x] done - `claudedocs/meta-harness-scorer-integrity.md`
- [x] done - `company-files/client_registry.md`
- [x] done - `company-files/compliance_matrix.md`
- [x] done - `company-files/kpi_dashboard_template.md`
- [x] done - `company-files/manifest.toml`
- [x] done - `company-files/onboarding_checklist.md`
- [x] done - `company-files/sop/crypto_sop.md`
- [x] done - `company-files/sop/engineering_sop.md`
- [x] done - `company-files/sop/research_sop.md`
- [x] done - `company-files/sop/task_lifecycle_sop.md`
- [x] done - `docs/AGENT_SKILLS.md`
- [x] done - `docs/BENCHMARK_STACK.md`
- [x] done - `docs/EVAL_AND_META_HARNESS.md`
- [x] done - `docs/HSMII_ACTION_LAYER.md`
- [x] done - `docs/HSMII_FIELD_COORDINATION.md`
- [x] done - `docs/HSM_NATIVE_BENCH.md`
- [x] done - `docs/META_HARNESS_BELIEF_STATE.md`
- [x] done - `docs/OPEN_SOURCE_AND_ENTERPRISE.md`
- [x] done - `docs/QUICKSTART.md`
- [x] done - `docs/REPO_MAP.md`
- [x] done - `docs/ROADMAP.md`
- [x] done - `docs/ROADMAP_TO_MARKET.md`
- [x] done - `docs/STATICA.md`
- [x] done - `docs/agent-os-program/FAILURE.md`
- [x] done - `docs/agent-os-program/IMPLEMENTATION_CONTRACT.md`
- [x] done - `docs/agent-os-program/MILESTONES.md`
- [x] done - `docs/agent-os-program/OPERATING_SUMMARY.md`
- [x] done - `docs/agent-os-program/RUNTIME_CAPABILITY_MATRIX.md`
- [x] done - `docs/agent-os-program/handoff.md`
- [x] done - `docs/agent-os-program/knowledge.md`
- [x] done - `docs/agent-os-program/momentum/METRICS_LOG.md`
- [x] done - `docs/agent-os-program/momentum/QUEUES.md`
- [x] done - `docs/agent-os-program/plan.md`
- [x] done - `docs/agent-os-program/tasks.md`
- [x] done - `docs/agent-os-program/verification/MILESTONE_1_CHECKLIST.md`
- [x] done - `docs/bugs/BUGS-e2e-2026-04-25.md`
- [x] done - `docs/bugs/audit.md`
- [x] done - `docs/company-os/AGENT_CHAT_REFERENCE_HARNESS_PROFILE.md`
- [x] done - `docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`
- [x] done - `docs/company-os/BROWSER_HARNESS.md`
- [x] done - `docs/company-os/CANONICAL_PRODUCT_PATH.md`
- [x] done - `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
- [x] done - `docs/company-os/COMPANY_OS_MCP_SERVER.md`
- [x] done - `docs/company-os/COMPLETE_COMPANY_OS.md`
- [x] done - `docs/company-os/ENDPOINT_SECURITY_TELEMETRY.md`
- [x] done - `docs/company-os/EXECUTION_HARNESS.md`
- [x] done - `docs/company-os/EXTERNAL_ADAPTER_LANE.md`
- [x] done - `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`
- [x] done - `docs/company-os/HTTP_API_LINE_BUDGET.md`
- [x] done - `docs/company-os/LONG_MEMORY_VS_CLAUDE_HARNESS.md`
- [x] done - `docs/company-os/OPERATIONS.md`
- [x] done - `docs/company-os/QWEN3_LOCAL_MEMORY.md`
- [x] done - `docs/company-os/TASK_OS_SYSTEM_MAP.md`
- [x] done - `docs/company-os/agent-quality-observability-product.md`
- [x] done - `docs/company-os/ax-harness-evolution-stack.md`
- [x] done - `docs/company-os/colgrep-workspace-search.md`
- [x] done - `docs/company-os/connectors-sessions-and-triggers.md`
- [x] done - `docs/company-os/continual-harness-implementation-plan.md`
- [x] done - `docs/company-os/db-to-cxo-intelligence.md`
- [x] done - `docs/company-os/document-parsing.md`
- [x] done - `docs/company-os/document-sources-notebooklm.md`
- [x] done - `docs/company-os/enterprise-90-day-readiness-pack.md`
- [x] done - `docs/company-os/eval-pack-and-scoring-contract.md`
- [x] done - `docs/company-os/examples/company-eval-pack.example.yaml`
- [x] done - `docs/company-os/execution-controller.md`
- [x] done - `docs/company-os/execution-profiles.md`
- [x] done - `docs/company-os/extracted-company-harness.md`
- [x] done - `docs/company-os/intelligence-layer-dri-alignment.md`
- [x] done - `docs/company-os/knowledge-representation.md`
- [x] done - `docs/company-os/lm-evaluation-harness-lane.md`
- [x] done - `docs/company-os/memory-arbitration-contract.md`
- [x] done - `docs/company-os/native-dynamic-workflows.md`
- [x] done - `docs/company-os/native-sdk-agent-runtime-contract.md`
- [x] done - `docs/company-os/native-snapshot-gepa-harness.md`
- [x] done - `docs/company-os/nemotron-labs-diffusion-sglang-lane.md`
- [x] done - `docs/company-os/operating-loop.md`
- [x] done - `docs/company-os/operator-surface-portability-pack.md`
- [x] done - `docs/company-os/ops-overview-api.md`
- [x] done - `docs/company-os/peek-context-map-agent-chat.md`
- [x] done - `docs/company-os/playbooks-projects-and-visions.md`
- [x] done - `docs/company-os/rlm-repl-console-default.md`
- [x] done - `docs/company-os/runtime-policy-delta-contract.md`
- [x] done - `docs/company-os/rustler-nif-surface-and-beam-decision.md`
- [x] done - `docs/company-os/schema-catalog-agent-tools.md`
- [x] done - `docs/company-os/self-operating-software-loop.md`
- [x] done - `docs/company-os/trace-router-lane.md`
- [x] done - `docs/company-os/trace-to-skill-promotion-contract.md`
- [x] done - `docs/company-os/turn-plan-contract.md`
- [x] done - `docs/company-os/world-model-and-intelligence.md`
- [x] done - `docs/deck/COMPANION_OS_YC_DECK.md`
- [x] done - `docs/deck/DEMO_NARRATIVE.md`
- [x] done - `docs/deck/README.md`
- [x] done - `docs/eval/HARBOR_TERMINAL_BENCH_WORKSHOP.md`
- [x] done - `docs/issues/ISSUE-company-memory-shared-vs-agent.md`
- [x] done - `docs/issues/agent-run-feedback-schema-sketch.md`
- [x] done - `docs/issues/company-memory-shared-pool-and-roadmap.md`
- [x] done - `docs/issues/memory-workspace-shared-context.md`
- [x] done - `docs/pitch/OPEN_SOURCE_STRATEGY.md`
- [x] done - `docs/pitch/PITCH_DECK.md`
- [x] done - `docs/security/key-management.md`
- [x] done - `docs/security/multi-tenancy-rls.md`
- [x] done - `documentation/README.md`
- [x] done - `documentation/architecture/ANTIFRAGILE_ARCHITECTURE.md`
- [x] done - `documentation/architecture/GROUNDED_HSMII_VISION.md`
- [x] done - `documentation/architecture/MODES_DIAGRAM.md`
- [x] done - `documentation/architecture/OUROBOROS_HSMII_PHASES.md`
- [x] done - `documentation/guides/A2A_MESSAGE_CONTRACTS.md`
- [x] done - `documentation/guides/BUSINESS_PACK.md`
- [x] done - `documentation/guides/COMMANDS_GUIDE.md`
- [x] done - `documentation/guides/COMPANY_OS_ROADMAP.md`
- [x] done - `documentation/guides/DEPLOYMENT.md`
- [x] done - `documentation/guides/EASY_START.md`
- [x] done - `documentation/guides/ENTERPRISE_OPS_PLANE.md`
- [x] done - `documentation/guides/HARNESS_V1_PLAN.md`
- [x] done - `documentation/guides/PERSONAL_AGENT_README.md`
- [x] done - `documentation/guides/REPL.md`
- [x] done - `documentation/integrations/HERMES_BRIDGE_STATUS.md`
- [x] done - `documentation/integrations/HERMES_INTEGRATION.md`
- [x] done - `documentation/integrations/HERMES_INTEGRATION_QUICKSTART.md`
- [x] done - `documentation/integrations/SCHEDULER.md`
- [x] done - `documentation/integrations/TELEGRAM_OLLAMA_EXAMPLE.md`
- [x] done - `documentation/integrations/TELEGRAM_SETUP.md`
- [x] done - `documentation/integrations/WEB_SEARCH_CLOUDFLARE.md`
- [x] done - `documentation/references/CLAUDE_PROMPT_CATALOG.md`
- [x] done - `documentation/references/EXPERIMENTS.md`
- [x] done - `documentation/references/INVESTIGATION_SYSTEM.md`
- [x] done - `documentation/references/METRICS_README.md`
- [x] done - `documentation/references/RUST_TOOLS.md`
- [x] done - `documentation/references/TOOLS_SUITE.md`
- [x] done - `documentation/references/a2a_schemas/README.md`
- [x] done - `documentation/references/a2a_schemas/close_task.params.schema.json`
- [x] done - `documentation/references/a2a_schemas/delegate_task.params.schema.json`
- [x] done - `documentation/references/a2a_schemas/discover_capabilities.params.schema.json`
- [x] done - `documentation/references/a2a_schemas/handoff_artifact.params.schema.json`
- [x] done - `documentation/references/a2a_schemas/status_update.params.schema.json`
- [x] done - `documentation/reports/ABLITERATED_TEST_REPORT.md`
- [x] done - `documentation/reports/ANTIFRAGILE_IMPLEMENTATION_SUMMARY.md`
- [x] done - `documentation/reports/IMPLEMENTATION_STATUS.md`
- [x] done - `documentation/reports/JW_SOCIAL_MEMORY_DEEP_DIVE.md`
- [x] done - `documentation/reports/JW_SOCIAL_MEMORY_TEST_RESULTS.md`
- [x] done - `documentation/reports/KURAMOTO_PROTOCOL_REPORT_2026-02-24.md`
- [x] done - `documentation/reports/KURAMOTO_VALIDATION_PROTOCOL.md`
- [x] done - `documentation/reports/MISSING_FOR_ALL_IN_ONE.md`
- [x] done - `documentation/reports/PAPER_IMPLEMENTATION_COVERAGE.md`
- [x] done - `documentation/reports/PRODUCTION_FIXES.md`
- [x] done - `documentation/reports/TRANSFORMATION_SUMMARY.md`
- [x] done - `documentation/schemas/company_os_v1.sql`
- [x] done - `tasks/lessons.md`
- [x] done - `tasks/todo.md`
- [x] done - `tasks/worktree-management.md`

#### Other tracked audit-relevant files (37)

- [x] done - `CLAUDE.md`
- [x] done - `HEARTBEAT.md`
- [x] done - `crates/hsm-api-contract/Cargo.toml`
- [x] done - `docs-site/README.md`
- [x] done - `docs-site/guide/index.md`
- [x] done - `docs-site/index.md`
- [x] done - `docs-site/package-lock.json`
- [x] done - `docs-site/package.json`
- [x] done - `docs-site/scripts/copy-to-web-interface.mjs`
- [x] done - `docs-site/sync-docs.mjs`
- [x] done - `docs-site/sync-manifest.json`
- [x] done - `install.sh`
- [x] done - `knowledge_base/Council Grounding.md`
- [x] done - `knowledge_base/Message Bus.md`
- [x] done - `knowledge_base/README.md`
- [x] done - `knowledge_base/Semantics.md`
- [x] done - `knowledge_base/Syntax.md`
- [x] done - `lilys_digest.md`
- [x] done - `native/company_os_native/Cargo.toml`
- [x] done - `native/company_os_native/README.md`
- [x] done - `package-lock.json`
- [x] done - `web/remotion-company-console-ad/README.md`
- [x] done - `web/remotion-company-console-ad/package-lock.json`
- [x] done - `web/remotion-company-console-ad/package.json`
- [x] done - `web/remotion-company-console-ad/remotion.config.ts`
- [x] done - `web/remotion-company-console-ad/src/CompanyConsoleAd.tsx`
- [x] done - `web/remotion-company-console-ad/src/LogoOutro.tsx`
- [x] done - `web/remotion-company-console-ad/src/Root.tsx`
- [x] done - `web/remotion-company-console-ad/src/WorkspaceTourViews.tsx`
- [x] done - `web/remotion-company-console-ad/src/index.ts`
- [x] done - `web/remotion-company-console-ad/src/outroConstants.ts`
- [x] done - `web/remotion-company-console-ad/src/tourTimeline.ts`
- [x] done - `web/remotion-company-console-ad/tsconfig.json`
- [x] done - `web_interface/README.md`
- [x] done - `web_interface/index.html`
- [x] done - `web_interface/static/chat.html`
- [x] done - `web_interface/viz/index.html`

## Findings

### AUD-001: Workspace path isolation could be bypassed with symlinks

- Severity: High
- Confidence: High
- File path and lines: `src/harness/thread_workspace.rs:142-210`
- Status: Fixed in this audit pass.
- What the problem is: tool filesystem paths were normalized lexically and checked with a lexical `is_subpath` test. If a file or directory inside an active thread workspace was a symlink to a location outside the workspace, the path still looked contained before `fs::read_to_string`, `fs::write`, grep, find, or shell working-directory use followed the symlink. In a task workspace sourced from a checkout or attachment bundle, that could allow reads or writes outside the intended sandbox root.
- Concrete fix: canonicalize the workspace root and canonicalize the existing candidate path, or the parent for a new file, before the containment check. The current fix adds `canonicalize_existing_or_parent()` and checks the canonical candidate against the canonical root:

```rust
let base_norm = base
    .canonicalize()
    .map_err(|e| format!("canonicalize workspace root {}: {e}", base.display()))?;
let candidate = canonicalize_existing_or_parent(&candidate_lexical)?;
if !is_subpath(&base_norm, &candidate) {
    return Err(format!(
        "path escapes thread workspace (allowed under {})",
        base_norm.display()
    ));
}
```

- How I found this: I traced untrusted `path` and `working_dir` parameters from `src/tools/file_tools.rs` and `src/tools/shell_tools.rs` into `crate::harness::resolve_tool_fs_path`. The call sites consistently used the resolver, so I inspected the resolver rather than assuming safety from the tool wrappers. The old implementation explicitly described `is_subpath` as lexical/no symlink chase and returned the lexical candidate. That confirmed the escape class. I ruled out `srt` as a universal mitigation because `check_srt_write_allowed` only applies when `HSM_SRT` is enabled, while the resolver is the default boundary.

### AUD-002: OpenAPI connector SSRF checks were bypassable through redirects

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/openapi_connector.rs:584-587`, `src/company_os/openapi_connector.rs:945-961`
- Status: Fixed in this audit pass.
- What the problem is: OpenAPI spec ingestion and outbound tool execution checked the original URL with `is_safe_url()`, but then used `reqwest::redirect::Policy::limited(5)`. A public URL that returned a redirect to `http://127.0.0.1`, cloud metadata, or another private target would pass the pre-check and then be fetched by `reqwest`. That bypasses the stated SSRF sandbox model.
- Concrete fix: disable automatic redirects for both spec fetching and tool execution, and reject redirect responses during spec fetch:

```rust
let client = reqwest::Client::builder()
    .timeout(std::time::Duration::from_secs(HTTP_TIMEOUT_SECS))
    .redirect(reqwest::redirect::Policy::none())
    .build()
    .map_err(|e| e.to_string())?;
let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
if resp.status().is_redirection() {
    return Err(format!(
        "redirects are blocked by SSRF policy (HTTP {})",
        resp.status().as_u16()
    ));
}
```

- How I found this: I started from the OpenAPI connector’s own sandbox comment, then followed `ingest_openapi_spec()` and `execute_http_tool()`. The code performed `is_safe_url()` before constructing a `reqwest::Client`, but both clients were configured with `Policy::limited(5)`. Since `is_safe_url()` was not called on each redirect target, the redirect chain was the bypass. I ruled out audit-log redaction and response-size caps as mitigations because they run after the outbound request has already been made.

### AUD-003: Generic HTTP and MCP tools could bypass outbound URL policy via redirects or unchecked manifest endpoints

- Severity: High
- Confidence: High
- File path and lines: `src/tools/api_tools.rs:11-29`, `src/tools/api_tools.rs:42-45`, `src/tools/api_tools.rs:146-185`, `src/tools/api_tools.rs:209-212`, `src/tools/mcp_bridge.rs:181-193`, `src/tools/mcp_bridge.rs:252-265`
- Status: Fixed in this audit pass.
- What the problem is: `http_request` and `webhook_send` validated the initial URL with `validate_outbound_url()`, but their clients used reqwest default redirect behavior. A safe-looking public URL could redirect to an internal host after the check. MCP HTTP tools also accepted plugin manifest endpoints without the shared outbound URL guard, so a manifest could point a tool at localhost or another private endpoint unless connector policy happened to block it.
- Concrete fix: set redirect policy to `none` for generic HTTP/webhook/MCP clients, run MCP endpoints through `validate_outbound_url()`, and cap generic HTTP response bodies at 4 MiB:

```rust
let endpoint = match validate_outbound_url(&self.endpoint) {
    Ok(u) => u,
    Err(e) => return ToolOutput::error(format!("MCP endpoint blocked by SSRF guard: {e}")),
};
let client = reqwest::Client::builder()
    .timeout(std::time::Duration::from_secs(120))
    .redirect(reqwest::redirect::Policy::none())
    .build()?;
```

- How I found this: after fixing the OpenAPI connector redirect bypass, I searched for other outbound `reqwest::Client::builder()` call sites in high-risk tools. `api_tools.rs` already used `validate_outbound_url()` at the beginning of each request, which tipped me off to compare it with the client configuration; redirects were not disabled. In `mcp_bridge.rs`, the endpoint came from plugin manifests and was posted directly. I ruled out connector policy as a complete mitigation because it is optional and host-based, while the shared SSRF guard is the actual private-egress boundary.

### AUD-004: Browserbase navigation bypassed the shared private-egress URL guard

- Severity: Medium
- Confidence: High
- File path and lines: `src/tools/browser_tools.rs:20-21`, `src/tools/browser_tools.rs:315-325`
- Status: Fixed in this audit pass.
- What the problem is: `browser_navigate` accepted an arbitrary URL and sent it to Browserbase via `Page.navigate` without using the shared `validate_outbound_url()` guard. Even though the request is executed by Browserbase rather than the local host, it still gives an agent-controlled browser a way to target private/local URLs, which violates the repo’s apparent private-egress policy used by HTTP tools.
- Concrete fix: validate the requested navigation URL before sending it through CDP:

```rust
let url = match validate_outbound_url(url) {
    Ok(u) => u,
    Err(e) => return ToolOutput::error(format!("Blocked by SSRF guard: {e}")),
};
let url = url.to_string();
```

- How I found this: I read `browser_tools.rs` end to end after the HTTP/MCP redirect fixes and searched for URL-bearing CDP calls. The JavaScript injection sites were mostly protected by `serde_json::to_string()`, so the remaining trust boundary was navigation. `Page.navigate` used the raw user URL and did not import the shared URL validator. I ruled out Browserbase API authentication as a mitigation because it authenticates the Browserbase control plane, not the destination URL.

### AUD-005: Human-approval webhooks bypassed outbound SSRF policy

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/http_tasks.rs:1381-1415`
- Status: Fixed in this audit pass.
- What the problem is: when a task was marked `requires_human`, the route read `companies.webhook_url` and posted to it with a default reqwest client. That skipped the shared outbound URL guard and allowed redirects, so any API path or DB write that could set `webhook_url` could turn this route into private-network egress.
- Concrete fix: validate the webhook destination with `validate_outbound_url()` before spawning the sender, block invalid/private URLs, and disable redirects:

```rust
let Ok(wh_url) = validate_outbound_url(&wh_url) else {
    tracing::warn!(target: "hsm_company_tasks", "blocked task_requires_human webhook URL by outbound policy");
    return Ok(Json(json!({ "task": task })));
};
let client = reqwest::Client::builder()
    .redirect(reqwest::redirect::Policy::none())
    .timeout(std::time::Duration::from_secs(10))
    .build()
    .unwrap_or_default();
let _ = client.post(wh_url).json(&wh_payload).send().await;
```

- How I found this: while reading `post_task_requires_human()` in `http_tasks.rs`, I saw a fire-and-forget `client.post(&wh_url)` path using a DB-backed URL. I then checked `http_api.rs` to confirm `CompanyRow` includes `webhook_url` and searched for the repo’s established `validate_outbound_url()` pattern. The HTTP, MCP, browser, and OpenAPI tools already treat private egress as a shared security boundary, but this webhook path did not. I ruled out bearer auth as a mitigation because SSRF can be triggered by any authorized automation or operator path that can influence the stored webhook URL.

### AUD-006: Subagent spawning advisory lock was released before the critical section

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/http_tasks.rs:1915-2043`
- Status: Fixed in this audit pass.
- What the problem is: `spawn_subagent_tasks()` called `pg_try_advisory_xact_lock($1)` through the pool without an explicit transaction. PostgreSQL transaction-scoped advisory locks are released at the end of the current transaction; in autocommit mode that means the lock was released immediately after the `SELECT`, before rules were read and subtasks were inserted. Concurrent spawn requests without an idempotency key could therefore duplicate subtasks.
- Concrete fix: open one transaction before taking the lock, run the rule query and all child inserts inside that transaction, and commit only after the spawn loop:

```rust
let mut tx = pool.begin().await?;
let got_lock: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
    .bind(lock_key)
    .fetch_one(&mut *tx)
    .await?;
// fetch rules and insert subtasks using &mut *tx
tx.commit().await?;
```

- How I found this: I inspected task state and queue concurrency paths after reading checkout/release. The `pg_try_advisory_xact_lock` name tipped me off to check whether a transaction lifetime enclosed the protected work. The old code fetched the lock through `pool`, then later opened separate transactions inside each rule loop. That confirmed the lock could not cover the critical section. I ruled out the idempotency key as a complete mitigation because it is optional and only deduplicates callers that supply the same header.

### AUD-007: Task checkout accepted leases that expired immediately

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/http_tasks.rs:1455-1474`
- Status: Fixed in this audit pass.
- What the problem is: `checkout_task()` bound caller-provided `ttl_sec` directly into `NOW() + ($2 * interval '1 second')`. A zero or negative TTL produced an already-expired checkout, so another worker could immediately acquire the same task while the first caller believed it held the lease. Very large TTLs could also strand a task for longer than intended.
- Concrete fix: clamp checkout TTLs to a bounded operational range before binding them:

```rust
let ttl_sec = body.ttl_sec.clamp(60, 86_400);
// bind ttl_sec instead of body.ttl_sec
```

- How I found this: I followed the work-queue flow from `checkout_task()` through release and auto-dispatch recovery. The route validated `agent_ref` and budget state but did not validate lease duration. Because stale leases are the only concurrency guard in this queue path, unbounded caller TTLs are a correctness risk. I ruled out `default_ttl()` as a mitigation because it only applies when the field is omitted, not when a client explicitly sends `0`, negative values, or huge values.

### AUD-008: Execute-worker early exits left runs and tasks stuck active

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/http_worker.rs:981-990`, `src/company_os/http_worker.rs:1126-1144`
- Status: Fixed in this audit pass.
- What the problem is: `execute_worker_inner()` creates an `agent_runs` row with status `running`, then spawns the actual worker. If the spawned task could not acquire the LLM gateway semaphore, it returned without marking the run terminal. If the model gateway blocked execution later, it wrote telemetry but returned before updating `agent_runs` or releasing checkout, leaving a task potentially stuck `in_progress`.
- Concrete fix: mark `agent_runs` as `error` on both early exits and call the existing `release_task()` path after model-gateway rejection:

```rust
sqlx::query("UPDATE agent_runs SET status = 'error', finished_at = now() WHERE id = $1")
    .bind(run_id)
    .execute(&pool_bg)
    .await;
let _ = super::http_tasks::release_task(
    State(st_bg),
    Path(task_id),
    Json(super::http_tasks::ReleaseBody { actor: actor.clone() }),
).await;
```

- How I found this: after reading the normal success/failure footer in `http_worker.rs`, I traced every `return` inside the spawned async block to see whether it reached the common cleanup section. The semaphore error and model-gateway rejection returned early. The latter occurs after the task is marked `in_progress`, so it also needs checkout/task cleanup. I ruled out `recover_stale_in_progress_tasks()` as a sufficient mitigation because it is delayed recovery, while the API already knows the run failed synchronously in that branch.

### AUD-009: Persona sidecar dependency probe could leave a child process running after timeout

- Severity: Medium
- Confidence: High
- File path and lines: `src/tools/company_os_tools.rs:279-307`
- Status: Fixed in this audit pass.
- What the problem is: `company_persona_sidecar_status` spawned `node scripts/company-os-persona-sidecar-dependencies.mjs` and wrapped `child.wait_with_output()` in a 20-second timeout. Without a kill-on-drop guarantee, timing out the future could drop the child handle while leaving the probe subprocess alive. Because the probe runs several external CLIs (`br`, `bv`, `cm`, `cass`) and collects output, repeated timeouts could accumulate orphaned work and make AgentChat runtime proof runs look finished while the local process was still doing side effects or consuming resources.
- Concrete fix: set Tokio process kill-on-drop before spawning the probe so timeout cancellation tears down the child process:

```rust
cmd.arg(&script)
    .current_dir(&repo_root)
    .env("HSM_REPO_ROOT", &repo_root)
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);
```

- How I found this: I continued the pending audit on the AgentChat/tool execution slice, focusing on the new runtime evidence path added for br/bv/beads/asupersync/cass/cm proof. The risky boundary was the `tokio::process::Command` bridge in `CompanyPersonaSidecarStatusTool`. The code had a bounded `timeout()`, but the child was consumed by `wait_with_output()`, so cancellation needed an explicit process-lifetime guard. I ruled out the script's own `spawnSync` buffers as a complete mitigation because those only bound child commands inside Node; they do not guarantee the parent Node process is killed when Rust stops waiting.

### AUD-010: Local benchmark/eval API routes spawn processes without an explicit operator gate

- Severity: High
- Confidence: Medium
- File path and lines: `web/company-console/app/api/eval-run/route.ts:70-142`, `web/company-console/app/api/companies-sh/yc-bench/run/route.ts:193-287`
- Status: Fixed in this audit pass.
- What the problem is: two Next.js API routes can start local subprocesses from an HTTP POST. `eval-run` writes a request-derived pack to a temp YAML file and spawns the meta-harness Python runner. `yc-bench/run` fetches a company benchmark profile, then runs profile/env-provided `setup_commands` and `command` arrays in the local YC-Bench checkout. I did not find an explicit auth, CSRF, localhost-only, or power-mode guard in these route handlers. In a local operator console this may be intentional, but it is still a high-impact trust boundary: any browser-origin path that can reach the route can consume CPU, run configured commands, and write outputs under `runs/`.
- Impact: accidental exposure of the Next app beyond localhost, a malicious page issuing same-network POSTs, or a compromised UI session could trigger expensive or unsafe local commands. The YC-Bench route is especially sensitive because command arrays can come from DB-backed profiles or environment overrides.
- Recommendation: require an explicit operator capability gate before spawning. Options: check a server-only bearer/session, require power/system mode, enforce `Origin`/`Host` localhost for dev-only routes, and reject DB-provided commands unless they match an allowlisted executable + argument schema. Also move temp pack creation to a securely-created temp file rather than `Date.now()` naming.
- Concrete fix: both local process routes now require localhost `Host`/`Origin` and `x-company-os-operator-confirm: run-local-process` unless the server explicitly sets `HSM_ALLOW_UNGATED_LOCAL_PROCESS_ROUTES=1`. `eval-run` now writes the temporary pack into an exclusive temp directory and cleans it up recursively; YC-Bench trims captured output.
- Suggested command: `/harden` — add route-level auth/mode checks and command allowlisting before process spawn.
- How I found this: the subprocess scan over authored web/API paths flagged `spawn()` in both route handlers. I then read the request flow end to end: both handlers parse request JSON and spawn child processes without a visible auth helper, CSRF check, or explicit dev-only guard. I ruled out timeout handling as a complete mitigation because a timed-out child can still start side effects, and the security boundary should be before process creation.

### AUD-011: Document parsers run external binaries on untrusted bytes with weak temp-file and timeout boundaries

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/document_parse.rs:189-318`, `src/company_os/pdf_text.rs:140-266`
- Status: Fixed in this audit pass.
- What the problem is: workspace document preview/parsing writes uploaded or workspace-selected file bytes to predictable temp paths, then invokes external parsers (`officemd`, `lit/liteparse`, `pdftotext`, `pdftoppm`, `tesseract`) on those files. Some paths have timeouts (`pdftotext`), but `officemd`, `liteparse`, `pdftoppm`, and `tesseract` do not have a uniform kill-on-timeout wrapper. Temp paths are based on PID + timestamp or timestamp-only rather than `tempfile`/exclusive random creation.
- Impact: malformed PDFs, Office files, or images can tie up parser subprocesses, consume CPU, or exploit parser-specific vulnerabilities with host privileges. Predictable temp names are lower risk on a single-user dev machine, but they are still not the right primitive if this becomes shared infrastructure or handles customer evidence packs.
- Recommendation: use `tempfile::Builder` / exclusive tempdirs for all parser inputs, run every external parser through a shared bounded process helper with kill-on-timeout, cap OCR/page work consistently, and document that parser binaries are outside the Rust trust boundary. For production/customer evidence, prefer containerized parsing or a restricted worker identity.
- Concrete fix: `document_parse.rs` now uses exclusive `tempfile::Builder` inputs, parser timeouts, and parser output caps for OfficeMD/LiteParse. `pdf_text.rs` now uses an exclusive OCR temp directory and applies timeout/kill behavior to `pdftoppm` and `tesseract`, not only `pdftotext`.
- Suggested command: `/harden` — isolate parser subprocesses, add uniform timeout/kill behavior, and replace predictable temp paths.
- How I found this: the command/path scan flagged `Command::new`, temp writes, and OCR/PDF subprocess paths. I traced the bytes from `workspace_files` document parse/write/upload handlers into `extract_document_path()` and then into external parser invocations. Workspace path containment looked symlink-aware in this batch, so the remaining risk is parser process isolation and temp-file creation, not workspace traversal.

### AUD-012: Web memory ingestion can bypass private-egress policy through redirects and read unbounded response bodies

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/memory_engine.rs:907-929`
- Status: Fixed in this audit pass.
- What the problem is: `extract_text_from_web()` validates the initial URL with `validate_outbound_url(url)`, but then fetches it with `reqwest::Client::new()`. Reqwest follows redirects by default, so a public URL can redirect to localhost, cloud metadata, or another private target after the guard has passed. The same path calls `resp.bytes().await?.to_vec()` with no `Content-Length` check or post-read cap, then only truncates the extracted text. That protects the stored text length, not the memory consumed by the HTTP body.
- Impact: a malicious or compromised source URL can cause private-network egress from the Company OS backend and/or force the memory ingest worker to allocate large response bodies. This is especially sensitive because memory ingest is designed for customer evidence and external knowledge capture.
- Recommendation: match the hardened HTTP tool pattern: build the client with a timeout and `reqwest::redirect::Policy::none()`, reject 3xx responses explicitly, cap `Content-Length`, and reject bodies above a fixed byte budget after read. The existing `src/tools/api_tools.rs` 4 MiB cap is a reasonable starting point unless memory ingest needs a separate product limit.
- Concrete fix: web memory ingest now builds a no-redirect reqwest client with a 30-second timeout, rejects redirect responses, checks `Content-Length`, and rejects post-read bodies larger than 4 MiB before converting to text.
- Suggested command: `/harden` — apply the established outbound URL and response-size policy to memory web ingest.
- How I found this: the trusted-boundary scan over AgentChat/runtime memory files flagged `reqwest::Client::new()` and `bytes()` in `memory_engine.rs`. I traced the endpoint from `/api/company/companies/:company_id/memory/ingest/web` into `process_artifact_job()` and `extract_text_from_web()`. File ingestion uses canonicalized company-home containment, so the confirmed issue in this batch is web fetch policy, not workspace traversal.

### AUD-013: Trace-router training subprocess has weak execution boundaries

- Severity: Medium
- Confidence: Medium
- File path and lines: `src/company_os/trace_router.rs:700-747`
- Status: Fixed in this audit pass.
- What the problem is: `train_and_activate_from_export()` runs `python3 scripts/trace-router/train_router.py <export_path> -o <temp-policy>`, waits with blocking `Command::output()`, and reads a predictable temp output path based only on `company_id`. In the normal flow `export_path` is generated by `export_traces_jsonl()`, but the automation job payload still becomes part of a subprocess argument and there is no timeout, kill behavior, exclusive temp file, or canonical check that the export path is under the trace-router export root.
- Impact: a bad or corrupted automation job can hang the automation worker, train from an unexpected file, or race/collide on the predictable policy output path. This is less severe than direct shell injection because arguments are not passed through a shell, but it is still a production robustness and supply-chain boundary for a model-routing component.
- Recommendation: canonicalize `export_path` and require it to live under `export_root()/company_id`, create the policy output with an exclusive tempfile, and run the trainer through a bounded process helper with timeout and kill-on-timeout behavior. Include stdout/stderr limits in the helper so a noisy trainer cannot exhaust memory.
- Concrete fix: trace-router training now canonicalizes the export path and requires it to live under the company export root, writes policy output through an exclusive tempfile, and runs the Python trainer with timeout/kill behavior plus stdout/stderr limits.
- Suggested command: `/harden` — wrap trace-router training in the same bounded subprocess discipline used for other production-adjacent tools.
- How I found this: the same command scan flagged `std::process::Command` in `trace_router.rs`. I followed the lifecycle from `export_traces_jsonl()` to `enqueue_train_jobs()` to the automation job handler entry point and then into `train_and_activate_from_export()`. I did not promote this to High because the canonical enqueue path generates the export path internally, but the process and temp-file boundaries are still too loose for a component that can influence runtime model routing.

### AUD-014: Canonical promotion can commit unrelated staged changes from an HTTP-triggered path

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/canonical_promotion.rs:161-228`, `src/company_os/canonical_promotion.rs:232-403`
- Status: Fixed in this audit pass.
- What the problem is: `promote_memory_to_canonical()` is an API route that writes a markdown decision file and calls `git add <decision-file>` followed by `git commit -m <message>`. Git commits the entire index, not only the path just added. If the operator or another process already has unrelated staged changes, the promotion route can commit those changes under a generated Company OS commit message. The same route allows `force: true` to bypass the governance-event gate without an explicit operator capability check in this handler.
- Impact: a normal memory-promotion action can accidentally publish unrelated staged code, config, or secret-removal work. In a dirty local workspace, that is a real merge/release risk; in a shared operator environment, it is also an auditability problem because the commit message claims only a canonical decision was promoted.
- Recommendation: before committing, verify `git diff --cached --name-only` contains only the expected decision path, or use a separate index/worktree for canonical promotions. Add an explicit operator/power-mode gate for `force: true`, and consider returning a clear conflict when the repo already has staged changes.
- Concrete fix: canonical promotion now refuses to commit when the git index already contains staged files, verifies the staged set after `git add` is limited to the generated decision file, treats identical-content promotions as success without committing, and requires `HSM_ALLOW_CANONICAL_FORCE_PROMOTION=1` for `force: true`.
- Suggested command: `/harden` — isolate git index state and add an operator gate before HTTP-triggered commits.
- How I found this: the subprocess scan over this batch flagged `Command::new("git")` in the canonical promotion route. I traced `promote_memory_to_canonical()` into `write_and_commit_decision()` and checked the exact git sequence. `git add` is path-scoped, but `git commit` is not path-scoped, so unrelated pre-staged files are included. I ruled out slug/path sanitization as a mitigation because the path written is controlled, while the commit boundary is the global git index.

### AUD-015: ColGREP workspace scoping is lexical and subprocess execution is unbounded

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/colgrep_bridge.rs:100-216`
- Status: Fixed in this audit pass.
- What the problem is: `scoped_path_arg()` joins the requested relative path to `hsmii_home` and checks `sub.starts_with(home)` without canonicalizing either side. A path like `../outside` can remain lexically under the prefix while resolving outside the company workspace when passed to the ColGREP CLI. The ColGREP subprocesses also run through blocking `Command::output()` with no timeout and no stdout/stderr cap.
- Impact: a malformed ColGREP request can search or initialize outside the intended workspace, hang the backend worker, or allocate large buffers from CLI output. The feature is flag-gated by `HSM_COLGREP_ENABLED`, which lowers default exposure, but once enabled it becomes a tool-facing filesystem/subprocess boundary.
- Recommendation: canonicalize `hsmii_home` and the requested scoped path before checking containment, reject `..` escapes and symlink escapes, and run ColGREP through a bounded subprocess helper with timeout, kill-on-timeout, and output limits. Also clamp `k`, `include`, and regex pattern lengths to practical limits.
- Concrete fix: ColGREP path scoping now rejects absolute/`..` paths and canonicalizes both workspace and requested path before the containment check. ColGREP subprocesses now run with timeout/kill behavior and stdout/stderr caps, and result count is clamped.
- Suggested command: `/harden` — use symlink-aware path containment and bounded CLI execution for ColGREP.
- How I found this: the batch scan flagged `std::process::Command` in `colgrep_bridge.rs`, so I followed the request fields into `run_init()` and `run_search()`. The path scope helper used the same lexical containment pattern that caused AUD-001 in another workspace resolver. I did not mark this High because ColGREP is disabled unless explicitly enabled, but the implementation is still unsafe once the feature flag is turned on.

### AUD-016: Governed skill promotion can read arbitrary server-local proposal paths

- Severity: High
- Confidence: Medium
- File path and lines: `src/company_os/workspace_catalog.rs:1051-1126`, `src/company_os/workspace_catalog.rs:1227-1300`
- Status: Fixed in this audit pass.
- What the problem is: `promote_skill_proposal_governed()` accepts either inline `proposal_markdown` or a request-provided `proposal_path`. When `proposal_path` is present it calls `std::fs::read_to_string(path)` directly with no company-home containment, canonicalization, extension check, or byte cap. If the promotion gates pass, the file content becomes the promoted skill body in `company_skills`.
- Impact: any caller that can satisfy or reuse the task/outcome gates can cause the backend to read arbitrary local text files into the Company OS skill catalog. That can leak local configuration, notes, or source files into database-backed skill surfaces. Even when the caller cannot pass the gate, the route still probes path readability and creates a local-file trust boundary that should not exist in a customer-facing API.
- Recommendation: remove `proposal_path` from the HTTP contract or restrict it to canonicalized paths under the company workspace / approved proposal directory. Enforce a small byte limit before reading, require `.md`, and prefer uploading/providing proposal markdown explicitly so the UI owns the selected content.
- Concrete fix: `proposal_path` is now required to be relative to company `hsmii_home`, canonicalized under that workspace, restricted to markdown files, and capped at 1 MiB. Inline `proposal_markdown` remains supported.
- Suggested command: `/harden` — replace arbitrary server path reads with workspace-contained proposal references.
- How I found this: the filesystem scan flagged `read_to_string(path)` in `workspace_catalog.rs`. I traced it back to the `skills/proposals/promote` route and then forward into the SQL upsert that stores the proposal as a promoted skill. The run/outcome gates are useful product controls, but they do not make a raw server-local path parameter safe.

### AUD-017: Context repo publish reads unbounded markdown trees into memory

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/context_repo.rs:249-354`
- Status: Fixed in this audit pass.
- What the problem is: `post_publish()` reads `manifest.json`, `INDEX.md`, and every markdown file under `notes/` into one `String` with no file-count, per-file, or total-byte limit. It then writes that combined snapshot to memory and spawns embedding. `WalkDir` does not follow symlinks by default, which helps path containment, but it does not protect the backend from a large number of normal markdown files or very large files inside the context repo.
- Impact: a large or accidentally generated context repo can make a publish request allocate excessive memory, block on filesystem IO, and enqueue an oversized embedding job. That turns a documentation workflow into a denial-of-service vector for the local Company OS API.
- Recommendation: enforce manifest/index/note byte limits, cap the number of notes, reject oversized publishes before building the aggregate string, and surface a dry-run error that tells the operator which files exceed policy. Reuse the existing memory/write byte limits where possible so context repo snapshots obey the same ingestion budget as other evidence artifacts.
- Concrete fix: context repo publish now enforces 1 MiB per context file, 4 MiB total snapshot size, and a 400-note maximum before building the aggregate memory snapshot.
- Suggested command: `/optimize` — add size/count budgets and clear operator feedback to context repo publishing.
- How I found this: after the scan highlighted file reads in `context_repo.rs`, I traced the publish path. The route already has good transactional rollback semantics for memory rows, so the confirmed issue is not data consistency; it is unbounded IO/allocation before the database transaction and embedding handoff.

### AUD-018: Patch canary human-approval policy warns instead of blocking

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/patch_registry.rs:27-32`, `src/company_os/patch_registry.rs:139-161`
- Status: Fixed.
- What the problem is: the patch registry declares `REQUIRES_HUMAN` surfaces (`prompt_prefix`, `tool_description`) and comments that those surfaces require explicit human approval before canary. `start_canary()` detects those scopes, but the implementation still updates `promotion_state = 'canary'` and only returns `"requires_human_followup": true`. The handler has no `approved_by`, confirmation token, governance-event check, or blocking path for human-required scopes.
- Impact: a self-improvement patch that changes agent prompts or tool descriptions can enter canary despite the module's own policy saying those surfaces need sign-off first. That weakens the liability/audit story for exactly the surfaces most likely to change model behavior or tool affordances.
- Recommendation: extend the start-canary request with explicit approval metadata, reject `REQUIRES_HUMAN` scopes unless approval is present and valid, and persist the approver/reason into a governance/audit table. Keep the warning field as UI metadata, but make the state transition conditional.
- Suggested command: `/harden` — enforce human-in-the-loop policy before canary state transitions.
- How I found this: the governance scan flagged `REQUIRES_HUMAN` in `patch_registry.rs`. I traced `start_canary()` from ownership/state validation through the update statement. The code computes `requires_human` but does not branch on it before setting the patch to `canary`, which confirms the policy bypass.

### AUD-019: GEPA optimizer service bypasses shared outbound URL and response-size policy

- Severity: Medium
- Confidence: High
- File path and lines: `src/company_os/gepa_service.rs:47-52`, `src/company_os/gepa_service.rs:75-105`
- Status: Fixed.
- What the problem is: `optimize_gepa()` reads `HSM_GEPA_SERVICE_URL`, appends `/optimize`, and posts a backend request using a freshly-built `reqwest` client. Unlike hardened HTTP/OpenAPI/web-ingest paths, this client does not call the shared outbound URL validator, does not disable redirects, and reads `resp.text().await` without a response byte cap. The bridge also accepts an optional bearer token from `HSM_GEPA_SERVICE_TOKEN`, so this is a credentialed server-side HTTP boundary.
- Impact: a misconfigured or compromised environment URL can cause Company OS to make private-network requests, follow redirects to unexpected targets, or allocate large response bodies from the optimizer service. The route is production-adjacent because optimizer output can feed self-improvement and runtime policy work.
- Recommendation: parse and validate the base URL with the shared outbound URL guard before use, build the client with `reqwest::redirect::Policy::none()`, reject 3xx responses explicitly, check `Content-Length`, and cap the read body to the same 4 MiB-style budget used by hardened connector paths.
- Suggested command: `/harden` — put the GEPA service bridge under the same outbound and response-budget policy as other Company OS HTTP integrations.
- How I found this: the service-integration scan flagged `reqwest::Client::builder()` and `resp.text()` in `gepa_service.rs`. I compared the flow to `openapi_connector.rs` and `api_tools.rs`, which now disable redirects and cap bodies. The GEPA bridge has a timeout, but timeout alone does not enforce egress destination or response memory limits.

### AUD-020: Credential verifier custom endpoints bypass outbound policy and can exfiltrate secrets

- Severity: High
- Confidence: High
- File path and lines: `src/credential_verifier.rs:37-41`, `src/credential_verifier.rs:88-121`, `src/credential_verifier.rs:230-235`, `src/creds/verifier.rs:25-31`, `src/creds/verifier.rs:103-112`, `src/creds/verifier.rs:132-185`
- Status: Fixed.
- What the problem is: both credential verifier implementations support user/config-supplied HTTP endpoints (`BearerHttp` / `Http` and `Supabase`) and send live secrets as `Authorization: Bearer`, `apikey`, or equivalent headers. These clients only set timeouts. They do not call the shared outbound URL validator, do not disable redirects, and do not restrict custom endpoints to approved hosts/schemes. The CLI path also parses `http:<url>` and `supabase:<url>` adapter strings directly into verifier requests.
- Impact: a malicious or mistaken verifier config can send stored credentials to arbitrary hosts, private network targets, or redirect destinations. Because this code is specifically for checking whether secrets are valid, the blast radius is worse than ordinary SSRF: the outbound request includes the credential being verified.
- Recommendation: require custom verifier endpoints to pass the shared outbound URL guard, disable redirects with `reqwest::redirect::Policy::none()`, and add an allowlist for credential-verification hosts when possible. For Supabase adapters, parse the base URL before appending `/rest/v1/` and reject localhost/private/metadata targets. Avoid treating non-auth HTTP errors as valid unless the endpoint is known and trusted.
- Suggested command: `/harden` — put credential verification under the same outbound policy as API/web ingest and add host allowlisting for secret-bearing probes.
- How I found this: the credential scan flagged two verifier modules that send secret-bearing headers through `reqwest`. I traced the adapter enums and CLI parser into the HTTP calls. Fixed-provider checks like OpenAI/GitHub/Slack use constant URLs, but the generic HTTP and Supabase adapters accept caller-provided URLs and currently have no SSRF or redirect boundary.
- Fix: both verifier implementations now validate custom HTTP/Supabase endpoints with `validate_outbound_url()`, disable automatic redirects on verifier clients, build Supabase REST URLs through parsed URL joining, and the CLI generic HTTP verifier no longer treats arbitrary non-auth HTTP errors as optimistic credential validity.

### AUD-021: Workflow contract routes are not tenant-scoped

- Severity: High
- Confidence: High
- File path and lines: `src/company_os/workflow_contract.rs:153-170`, `src/company_os/workflow_contract.rs:221-239`, `src/company_os/workflow_contract.rs:427-558`, `migrations/20260508000000__context_engineering.sql:13-42`, `migrations/20260512000000__workflow_contracts.sql:28-50`
- Status: Fixed.
- What the problem is: workflow state routes are company-scoped (`/api/company/companies/:company_id/workflows/...`) and query by both `id` and `company_id`, but workflow contract routes are mounted as `/api/company/workflows/:workflow_id/...` with no `company_id` path segment or tenant check. `evaluate_contract()`, `get_contract()`, `list_violations()`, `record_violation()`, and `resolve_violation()` all operate by `workflow_id` alone, then derive `company_id` from the row for inserts. The database schema records `company_id`, but the HTTP contract surface does not require the caller to prove the company context.
- Impact: any caller with access to a workflow UUID can read its contract, evaluate constraints, insert contract violations, resolve violations, or mark a workflow failed through `record_violation(action_taken = "aborted")`, regardless of the company-scoped route pattern used elsewhere. UUIDs reduce accidental discovery, but they are not a tenant boundary and can leak through logs, traces, screenshots, links, or evidence packs.
- Recommendation: move contract routes under `/api/company/companies/:company_id/workflows/:workflow_id/...`, require every query/update to include `company_id = $company_id`, and preserve backwards compatibility only through a guarded deprecated route if needed. Also validate child-workflow parent ownership in `workflow_state.rs` while touching the workflow tenant boundary.
- Suggested command: `/harden` — align workflow contract APIs with Company OS tenant-scoped route and query conventions.
- How I found this: the route scan showed `workflow_state.rs` using `:company_id` while `workflow_contract.rs` does not. I traced the contract handlers into their SQL and confirmed the queries filter only by `workflow_id`. The migrations confirm both workflow states and violations have `company_id`, so the missing boundary is in the route/query contract, not the data model.
- Fix: workflow contract routes now live under `/api/company/companies/:company_id/workflows/:workflow_id/...`, and evaluate/get/list/record/resolve paths bind both `workflow_id` and `company_id`. Violation resolution and abort-state updates also include `company_id`, with an explicit workflow-company existence check for mutation/listing paths.

### AUD-022: Provider browser/scrape tools bypass shared outbound redirect and response-size policy

- Severity: Medium
- Confidence: High
- File path and lines: `src/tools/browser_use_tool.rs:28-36`, `src/tools/browser_use_tool.rs:79-128`, `src/tools/firecrawl_tool.rs:35-43`, `src/tools/firecrawl_tool.rs:62-76`, `src/tools/firecrawl_tool.rs:162-181`
- Status: Fixed.
- What the problem is: `browser_use_run` and `firecrawl_scrape` both send credentialed HTTP requests to provider base URLs controlled by environment variables (`BROWSER_USE_API_BASE`, `FIRECRAWL_API_URL`, `FIRECRAWL_API_BASE`). They validate user-supplied target URLs, but the provider endpoint itself is not validated with the shared outbound URL guard. Their clients also use default redirect behavior and read response bodies with `resp.text().await` before applying output truncation.
- Impact: a bad local/provider configuration can send API keys or scrape requests to private-network endpoints, follow redirects to unexpected hosts, or allocate large provider responses before truncation. This is lower severity than user-controlled SSRF because the base URL is environment-controlled, but it is still a credentialed server-side HTTP boundary and should follow the same policy as hardened generic HTTP/OpenAPI/MCP tools.
- Recommendation: validate provider base URLs at tool construction or first use, disable automatic redirects with `reqwest::redirect::Policy::none()`, explicitly reject 3xx responses, and cap raw response reads before JSON parsing. Keep localhost/self-hosted Firecrawl possible only through an explicit allow flag or a separate local-provider policy.
- Suggested command: `/harden` — put provider bridges under the shared outbound URL and response-budget policy.
- How I found this: the tools batch scan flagged `reqwest::Client::builder()` and `resp.text()` in `browser_use_tool.rs` and `firecrawl_tool.rs`. I traced user-controlled URL fields and confirmed those are guarded, then checked the provider base URL and redirect/body policies. The gap is not the scrape target; it is the credentialed provider endpoint and unbounded body read.
- Fix: `browser_use_run` and `firecrawl_scrape` now disable automatic redirects, validate provider endpoints with `validate_outbound_url()`, explicitly reject 3xx responses, and read provider responses through a 4 MiB capped streaming body reader before JSON parsing/truncation.

### AUD-023: Email and Maildir tools read arbitrary server-local paths outside the workspace resolver

- Severity: High
- Confidence: High
- File path and lines: `src/tools/email_tools.rs:145-168`, `src/tools/email_tools.rs:220-261`, `src/tools/email_tools.rs:292-316`
- Status: Fixed.
- What the problem is: `read_eml`, `maildir_list`, and `maildir_read` accept raw absolute or relative paths and pass them directly to `tokio::fs::read()` / `tokio::fs::read_dir()` without using `crate::harness::resolve_tool_fs_path()`. Other file/system tools have moved to the shared workspace resolver after AUD-001, but these email-specific readers still bypass that containment boundary.
- Impact: any agent/tool caller with access to these tools can read arbitrary `.eml`-like local files or list/read arbitrary Maildir-shaped directories on the server, subject only to OS permissions and a 20 MiB per-message cap. That can leak local mail, configuration, workspace-adjacent secrets, or evidence files from outside the intended task workspace.
- Recommendation: route every email path through `resolve_tool_fs_path()`, require `maildir_read` paths to remain under a previously resolved Maildir root or configured mail root, and consider rejecting absolute paths unless an explicit operator policy enables host-mail inspection. Keep the existing message-size caps.
- Suggested command: `/harden` — align email file tools with the shared workspace path resolver.
- How I found this: after checking provider HTTP tools, I reviewed the pending email tool file end to end. The direct `Path::new(path)` and raw `tokio::fs::read(path)` calls stood out because neighboring `system_tools` file operations already call `resolve_tool_fs_path()`. I ruled out the MIME parser size cap as a mitigation because it runs after the arbitrary file has already been opened.
- Fix: `read_eml`, `maildir_list`, and `maildir_read` now resolve caller-provided paths through `crate::harness::resolve_tool_fs_path()` before opening or listing files.

### AUD-024: Git tools accept unchecked working directories and run unbounded subprocesses

- Severity: Medium
- Confidence: High
- File path and lines: `src/tools/git_tools.rs:9-25`, `src/tools/git_tools.rs:42-620`
- Status: Fixed.
- What the problem is: all git tools accept an optional `working_dir` and pass it directly to `Command::current_dir()` without resolving it through the shared workspace path policy. The helper also runs git without timeout, kill-on-timeout behavior, or stdout/stderr caps. Several operations mutate state or touch remotes (`git_add`, `git_commit`, `git_push`, `git_pull`, `git_checkout`, `git_clone`).
- Impact: an agent can run git operations against arbitrary local repositories outside the active workspace, block the runtime on long-running network or hook operations, or return large outputs. The tool permission system may gate whether git tools are available, but once available the path and subprocess lifetime boundaries are weaker than the rest of the hardened tool layer.
- Recommendation: resolve `working_dir` through `resolve_tool_fs_path()` or a dedicated repo-root allowlist, apply bounded subprocess execution with timeout and output caps, and require an explicit approval/policy tier for mutating or networked git commands (`push`, `pull`, `clone`, branch delete, commit with hooks). Keep read-only status/log/diff cheaper but still path-scoped.
- Suggested command: `/harden` — scope git subprocesses to approved workspaces and add timeout/output budgets.
- How I found this: the tools batch scan flagged `tokio::process::Command::new("git")`. I traced the shared `run_git()` helper and saw every tool inherits the unchecked `working_dir` behavior. I did not mark this High because git tools are explicit power tools and registry policy can block them, but their implementation does not enforce the workspace/subprocess boundaries itself.
- Fix: the shared git helper now resolves `working_dir` through `sanitize_working_dir_input()` plus `resolve_tool_fs_path()`, uses `kill_on_drop(true)`, applies a 120s timeout to subprocess execution, and caps stdout/stderr at 256 KiB each.

### AUD-025: BaseLayer browser session tool has provider URL, redirect, and raw body gaps

- Severity: Medium
- Confidence: High
- File path and lines: `src/tools/company_os_tools.rs:399-430`, `src/tools/company_os_tools.rs:481-660`
- Status: Fixed.
- What the problem is: `baselayer_browser_session` accepts an `api_base` parameter and can attach an API key from either parameters or `HSM_BASELAYER_API_KEY` / `BASELAYER_API_KEY`. The shared `company_client()` currently does not disable redirects, and the tool reads provider responses with `res.text().await` before applying an 800-character error preview or JSON parsing. Unlike the newly hardened Browser Use and Firecrawl tools, this provider bridge has not yet been placed under an explicit provider outbound/body policy.
- Impact: a caller or bad config can send BaseLayer credentials to an unintended provider endpoint, follow redirects to an unexpected host, or allocate large provider responses before truncation. This is particularly relevant because the tool supports mutating session creation/deletion and can use environment-provided credentials.
- Recommendation: give BaseLayer the same hardened provider boundary as Browser Use/Firecrawl: no automatic redirects, explicit 3xx rejection, capped streaming body reads, and a clear policy for custom/private/self-hosted `api_base` values. Preserve local self-hosted development only through an explicit private-provider allow flag or local-provider branch.
- Suggested command: `/harden` — align the BaseLayer provider bridge with the shared outbound and response-budget policy.
- How I found this: while continuing the pending audit into `company_os_tools.rs`, the scan flagged `baselayer_api_base()`, `baselayer_apply_auth()`, and the `res.text().await` path in `BaseLayerBrowserSessionTool`. This is the same class as AUD-022, but in a different AgentChat-facing provider bridge.
- Fix: custom/env BaseLayer `api_base` values now pass through `validate_outbound_url()`, shared Company OS clients disable automatic redirects, BaseLayer 3xx responses are rejected, and BaseLayer responses are read through a 4 MiB capped streaming body reader before JSON parsing/error previews. The built-in no-config local dev default remains `http://127.0.0.1:3000/v1`.

### AUD-026: RLM document processing bypassed workspace and outbound source policies

- Severity: High
- Confidence: High
- File path and lines: `src/tools/rlm_tool.rs:137-207`, `src/rlm_v2/context.rs:269-304`, `src/personal/enhanced_agent.rs:3143-3253`
- Status: Fixed.
- What the problem is: AgentChat `/rlm` and the `rlm_process` tool accepted file, directory, glob, and URL sources directly. File-like sources went into `RlmContext::from_file()`, `from_directory()`, or `from_glob()` without `resolve_tool_fs_path()`, and URL sources used a default `reqwest` client that followed redirects and read the full body with `text().await`.
- Impact: an agent/tool caller could make RLM read server-local files outside the active workspace or fetch private/redirecting/oversized URLs through the RLM URL loader. This sits on a high-value document-analysis path, so the bypass could leak local files into model context or create an SSRF/body-allocation boundary separate from the already hardened browser/API tools.
- Recommendation: keep all RLM file, directory, and glob sources behind the shared workspace resolver, and keep RLM URL sources behind the shared outbound URL policy with redirects disabled and a raw response byte cap. Add characterization tests for absolute outside-workspace paths and workspace-relative glob reconstruction.
- Suggested command: `/harden` — keep RLM document ingestion aligned with the shared workspace and outbound policies used by other agent tools.
- How I found this: while finishing the `src/personal/enhanced_agent.rs` audit, I traced `/rlm` path extraction into `RlmProcessTool`. The caller only extracts a path string, so the trust boundary belongs in the tool; `rlm_tool.rs` and `rlm_v2/context.rs` had direct path and URL loads instead.
- Fix: `rlm_process` now resolves file/directory/glob sources through `crate::harness::resolve_tool_fs_path()`, reconstructs glob patterns under the resolved workspace path, and RLM URL loading now validates URLs with `validate_outbound_url()`, disables redirects, rejects 3xx responses, and caps response reads at 4 MiB.

### AUD-027: Personal gateway/backend bridges had credentialed provider URL and body-policy gaps

- Severity: Medium
- Confidence: High
- File path and lines: `src/gateways/matrix.rs:43-290`, `src/gateways/signal.rs:43-116`, `src/personal/hypergraph_client.rs:17-133`, `src/personal/gateway.rs:104-129`
- Status: Fixed.
- What the problem is: Matrix, Signal, and the optional Hypergraph backend client take configured base URLs, attach bearer/access tokens or send privileged backend actions, and previously used default redirect behavior. Matrix/Signal error paths and Hypergraph JSON reads used uncapped response-body reads. The personal gateway wires these configured clients into the agent runtime.
- Impact: a bad local/provider configuration could send gateway tokens or backend action requests to private-network or redirect targets, and oversized responses could be read before parsing/truncation. Hypergraph operations include event injection, council deliberation, and DKS agent spawning, so this is more than a read-only health check.
- Recommendation: validate final provider/backend URLs through the shared outbound URL policy, disable redirects, and cap response bodies before diagnostics or JSON parsing. Preserve localhost/self-hosted operation through the explicit shared private-egress opt-in rather than silent bypasses.
- Suggested command: `/harden` — align personal gateway and backend bridge HTTP clients with Company OS provider-bridge policy.
- How I found this: while continuing the pending audit after fixing AUD-020/021, I reviewed the adjacent personal gateway files and traced `matrix_homeserver_url`, `signal_api_base`, and `HypergraphClient::new(url)` into credentialed `reqwest` calls.
- Fix: Matrix and Signal clients now disable redirects, validate final send/probe URLs with `validate_outbound_url()`, and cap error/JSON response reads. HypergraphClient now validates every endpoint URL, disables redirects, and reads JSON through a 4 MiB capped body helper.

### AUD-028: Federation peer and callback HTTP paths bypassed outbound and browser-origin policy

- Severity: High
- Confidence: High
- File path and lines: `src/federation/client.rs:13-252`, `src/federation/server.rs:30-185`, `src/federation/types.rs:45-62`, `src/meta_graph.rs:423-426`
- Status: Fixed.
- What the problem is: the federation client accepted peer URLs and stored subscription callback URLs as raw strings, used a default `reqwest` client that followed redirects, and parsed peer JSON responses with unbounded `resp.json().await`. The federation server also accepted arbitrary callback URLs on `/subscribe` and exposed federation routes behind `CorsLayer::permissive()`. The default federation config listens on `0.0.0.0:8787`, and CLI flags can launch the server with operator-supplied peers, so these paths are reachable outside a purely in-process test harness.
- Impact: a malicious peer/subscriber or bad operator configuration could make the federation runtime call private/local endpoints, follow redirects to unintended destinations, retain unsafe callback URLs for later broadcasts, or allocate oversized peer responses. The permissive CORS layer also let arbitrary browser origins interact with federation routes when the service was exposed.
- Recommendation: validate every peer and callback URL through the shared outbound URL policy, disable automatic redirects on the federation HTTP client, cap peer response bodies before JSON parsing, reject unsafe subscription callbacks at registration and broadcast time, and use explicit configured CORS origins for federation endpoints.
- Suggested command: `/harden` — keep federation networking under the same outbound and browser-origin boundaries as other Company OS provider bridges.
- How I found this: after fixing AUD-020/AUD-021, the next pending federation batch showed `reqwest::Client::new()`, raw `peer_url`/`callback_url` formatting, `resp.json().await`, and `CorsLayer::permissive()` in the cross-instance code. I traced callback storage through `MetaGraph::add_subscription()` and later broadcast fan-out, confirming the raw URL survived into outbound requests.
- Fix: federation clients now disable redirects, build all peer endpoints through `validate_outbound_url()`, validate subscription callback URLs before sending/recording/broadcasting, and read peer JSON through a 4 MiB capped body helper. Federation server subscriptions now reject unsafe callbacks with `400`, and the router uses `build_cors_layer("HSM_FEDERATION_CORS_ORIGINS", ...)` with local-console defaults instead of permissive CORS. Added unit tripwires for invalid schemes and loopback peers without explicit private-egress opt-in.

### AUD-029: Feature-flag rollout percentages accepted invalid values on create/core evaluation

- Severity: Medium
- Confidence: High
- File path and lines: `src/flags/mod.rs:77-101`, `src/tools/flags_tools.rs:68-126`, `src/tools/flags_tools.rs:298-309`
- Status: Fixed.
- What the problem is: `FeatureFlag::is_enabled()` used the raw `f64` rollout percentage directly, and `create_feature_flag` accepted `initial_rollout` / `error_threshold` values without finite/range validation. The update tool rejected out-of-range percentages, but the create path and any direct store caller could persist negative, `NaN`, infinite, or over-100 rollout values. Over-100 behaved like full rollout and non-finite values behaved inconsistently with the user-facing 0-100 contract.
- Impact: feature flags are used as progressive rollout and rollback controls for agent capabilities. Invalid create/core values can silently route too much or too little traffic, weakening the "safe rollout" promise and making operational evidence misleading.
- Recommendation: enforce finite range validation at every tool boundary, and make the core evaluator defensively normalize percentages so stored/configured values cannot exceed `0..=100` semantics even if they arrive from non-tool callers.
- Suggested command: `/harden` — preserve rollout safety invariants at both tool and core evaluation layers.
- How I found this: while continuing the post-federation pending batch, I reviewed `src/flags/mod.rs`, `src/flags/demo.rs`, and the flag tools. The update tool had a 0-100 guard, but create/core did not, confirming an inconsistent invariant.
- Fix: `FeatureFlag::is_enabled()` now defensively normalizes non-finite/out-of-range rollout percentages, uses a 10,000-bucket fractional rollout check, and treats invalid values as 0%. `create_feature_flag` now rejects non-finite or out-of-range initial rollout and error-threshold values; `update_flag_rollout` now explicitly rejects non-finite percentages. Added a regression test for defensive rollout normalization.

### AUD-030: CC orchestrator endpoint bridge bypassed outbound and response-size policy

- Severity: Medium
- Confidence: High
- File path and lines: `src/harness/cc_orchestrator.rs:161-168`, `src/harness/cc_orchestrator.rs:482-540`, `src/harness/cc_orchestrator.rs:661-677`
- Status: Fixed.
- What the problem is: `CcOrchestrator` supports routing draft/review slots to HTTP endpoints from `HSM_CC_AGENT_ENDPOINTS`. Those endpoints receive task instructions, context, peer drafts, and critiques, but the previous implementation accepted raw URLs, used default redirect behavior, and read success/error responses without a byte cap.
- Impact: a bad local configuration could send sensitive task context to private-network, local, non-HTTP, or redirect targets, and a large/untrusted endpoint response could be buffered before parsing. This is lower severity than user-controlled SSRF because the endpoints come from environment configuration, but it is a live multi-agent execution bridge and should follow the same provider-boundary policy as other Company OS HTTP integrations.
- Recommendation: validate configured endpoints with the shared outbound URL policy at parse time and again before POST, disable automatic redirects, and cap response body reads before JSON/plain-text handling.
- Suggested command: `/harden` — keep collaboration harness HTTP endpoints under the shared outbound and response-budget policy.
- How I found this: in the remaining-1,770 harness batch, `rg` flagged `reqwest::Client` and `HSM_CC_AGENT_ENDPOINTS` in `cc_orchestrator.rs`. I traced the endpoint env parser into `post_agent()` and confirmed task/context payloads were posted to unvalidated URLs with default redirects and uncapped body reads.
- Fix: the CC harness HTTP client now disables redirects, endpoint parsing and POST execution both call `validate_outbound_url()`, and success/error responses go through a 4 MiB streaming body cap. Added regression tests rejecting non-HTTP endpoints and loopback endpoints unless the shared private-egress opt-in is set.

### AUD-031: External table connectors accepted arbitrary local paths and unbounded subprocess output

- Severity: High
- Confidence: High
- File path and lines: `src/external_connectors.rs:27-80`
- Status: Fixed.
- What the problem is: `JsonArrayConnector` read caller-supplied paths directly with `fs::read_to_string()`, and the DuckDB connector passed raw database paths into the `duckdb` CLI. The DuckDB/Postgres connectors also used `Command::output()` with inherited environment, no timeout, and no explicit stdout/stderr cap.
- Impact: any graph runtime path that reached `GraphRuntime::ExternalScan` could read server-local JSON files or DuckDB databases outside the active workspace, hang the process on a stuck connector command, or buffer large connector output before parsing. This weakens the workspace containment and cost-control guarantees around external evidence ingestion.
- Recommendation: resolve file/database paths through the shared workspace resolver, cap input/output sizes, run connector subprocesses with a minimal environment, and enforce a kill-on-timeout boundary.
- Suggested command: `/harden` — align external evidence connectors with the shared filesystem and subprocess policies.
- How I found this: the prior graph-runtime audit explicitly left `src/external_connectors.rs` pending because `GraphRuntime::ExternalScan` delegates to it. Full-file review showed raw path reads and unbounded `duckdb`/`psql` subprocess execution.
- Fix: JSON and DuckDB paths now pass through `crate::harness::resolve_tool_fs_path()`, JSON files are capped at 8 MiB, DuckDB/Postgres subprocesses use `apply_minimal_env_std()`, stdout/stderr are capped at 8 MiB each, and connector commands time out after 60 seconds. Added a regression test proving `/etc/passwd` is rejected.

### AUD-032: HNSW-like vector index could panic on non-finite vectors

- Severity: Medium
- Confidence: High
- File path and lines: `src/hnsw_index.rs:21-77`
- Status: Fixed.
- What the problem is: `HnswLikeIndex` accepted `NaN`/infinite vector components and sorted similarities with `partial_cmp(...).unwrap()`. Non-finite scores can make `partial_cmp()` return `None`, causing an availability-impacting panic during insert or search.
- Impact: malformed embeddings or upstream model/vector bugs could crash an indexing/search path instead of producing a safe empty result or rejecting the bad vector. This is a correctness and resilience issue rather than a data-exfiltration bug.
- Recommendation: reject non-finite vectors and queries at the boundary, and use total ordering for floating-point score sorting where possible.
- Suggested command: `/harden` — enforce numeric input invariants in vector search primitives.
- How I found this: while auditing the next pending Rust primitives after harness/Honcho, the `partial_cmp(...).unwrap()` pattern in score sorting stood out. Tracing `normalize()` and cosine scoring confirmed non-finite inputs could survive into sorting.
- Fix: inserts now reject vectors with non-finite components, searches return an empty result for non-finite queries, and score sorting uses `f32::total_cmp()`. Added a regression test covering non-finite insert/search behavior.

### AUD-033: Hyper-stigmergy role/vertex ranking paths could panic on malformed numeric state

- Severity: Medium
- Confidence: High
- File path and lines: `src/hyper_stigmergy.rs:2631-2706`, `src/hyper_stigmergy.rs:3140-3150`, `src/hyper_stigmergy.rs:3878-3882`, `src/hyper_stigmergy.rs:4018-4028`
- Status: Fixed.
- What the problem is: role bidding and Pareto selection used unchecked floating-point values from `BidConfig` and sorted/ranked values with `partial_cmp(...).unwrap()`. `top_beliefs()` also unwrapped a partial float comparison, and `VertexSplitting` treated an agent id as a vector index (`self.agents[agent_id as usize]`) even though imported/federated worlds can have sparse agent ids.
- Impact: malformed config, non-finite confidence values, or sparse agent ids could crash self-improvement or belief-ranking paths. In production this would turn bad state into an availability failure instead of a contained no-op/fallback.
- Recommendation: sanitize non-finite/negative bidding config values, use total floating-point ordering for resilience, return deterministic fallback roles when sampling cannot build valid weights, and look up agents by id instead of assuming dense vector indices.
- Suggested command: `/harden` — make world-state and self-improvement primitives robust to malformed numeric or imported graph state.
- How I found this: while reading the next pending `src/hyper_stigmergy.rs` batch, the audit scan flagged `WeightedIndex::new(...).unwrap()`, two `partial_cmp(...).unwrap()` rankings, and the sparse-id indexing assumption in `VertexSplitting`. The surrounding code accepts deserialized configs/world state, so these were not test-only panics.
- Fix: role bidding now sanitizes config fields and falls back to `Role::Architect` for invalid sampling weights; Pareto and belief ranking use `total_cmp`; vertex splitting now finds the source agent by id and allocates the next id from the current max id. Added regression tests for sparse ids, bad bidding config, and non-finite belief confidence.

### AUD-034: LCM map operators could hang or panic on zero concurrency

- Severity: Medium
- Confidence: High
- File path and lines: `src/lcm/operators.rs:54-430`
- Status: Fixed.
- What the problem is: `LlmMap`, `AgenticMap`, and `ParallelTasks` used caller-provided `MapConfig.concurrency` directly for `tokio::sync::mpsc::channel()` and `Semaphore::new()`. A zero value is a malformed but representable config; depending on the path it can panic at channel construction or block forever waiting for a semaphore permit.
- Impact: LCM/operator-level recursion is meant to be a safe execution primitive for context management and parallel work. A bad config value could turn a user-visible map/delegation operation into an availability failure rather than a bounded one-worker execution.
- Recommendation: normalize concurrency to at least one at every execution boundary, avoid unwraps on semaphore acquisition, and preserve worker error messages in `MapResult.error`.
- Suggested command: `/harden` — enforce execution-primitive config invariants before spawning worker tasks.
- How I found this: while auditing the pending LCM batch, the scan flagged `acquire_owned().await.unwrap()` in the operator execution paths. Tracing the code showed the deeper issue was direct use of `MapConfig.concurrency` without a lower bound.
- Fix: `MapConfig` now exposes an internal `effective_concurrency()` that clamps concurrency to at least one. All LCM map/parallel execution paths use it for channel and semaphore construction, handle permit acquisition without unwrap, and report worker errors instead of discarding them. Added async regression tests for zero-concurrency `llm_map`, `agentic_map`, and parallel task execution.

### AUD-035: LLM provider client followed redirects and parsed unbounded response bodies

- Severity: High
- Confidence: High
- File path and lines: `src/llm/client.rs:590-1518`
- Status: Fixed.
- What the problem is: `LlmClient` built default `reqwest` clients, so provider requests carrying OpenAI/OpenRouter/xAI/Gemini/Anthropic credentials could follow redirects. Non-streaming success/error paths used `response.json().await` or `response.text().await` directly, including chat, streaming-open error handling, and embeddings.
- Impact: a compromised or misconfigured provider endpoint could redirect token-bearing requests to an unintended host, and oversized provider responses could be buffered before parsing/truncation. This is on the AgentChat/model execution path, so it affects core runtime availability and credential containment.
- Recommendation: disable automatic redirects for LLM provider clients and cap response bodies before JSON parsing or error rendering. Keep streaming bodies on the streaming parser path, but cap non-streaming open/error responses.
- Suggested command: `/harden` — align LLM provider HTTP behavior with the shared provider-bridge policy used by other Company OS integrations.
- How I found this: while auditing the pending LLM batch, the scan highlighted provider `reqwest::Client` construction and direct `text()` / `json()` reads in `src/llm/client.rs`. The code attaches bearer or API-key headers before sending requests, confirming this is a credentialed provider boundary.
- Fix: both regular and streaming-open HTTP clients now use `RedirectPolicy::none()`. Non-streaming provider responses, streaming-open error bodies, and embedding responses now go through an 8 MiB capped streaming reader before error formatting or JSON parsing.

### AUD-036: Code navigation search/indexing could panic on malformed semantic state

- Severity: Medium
- Confidence: High
- File path and lines: `src/navigation/indexer.rs:44-419`, `src/navigation/search.rs:47-355`
- Status: Fixed.
- What the problem is: the semantic navigation index assumed topic counts, embeddings, and scores were always finite and non-empty. `build_topics(0)` could index an empty centroid set, similarity sorting used `partial_cmp(...).unwrap()`, empty queries divided by zero in keyword scoring, and snippet generation sliced strings by byte offset, which panics on multi-byte UTF-8 at the truncation boundary.
- Impact: Code navigation is used by the local console/runtime as an operator-facing code-intelligence primitive. A malformed embedding, empty query, zero topic request, or unicode-heavy snippet could turn a search/index request into an availability failure instead of a bounded empty/low-score result.
- Recommendation: treat semantic scores as untrusted numeric state, sanitize non-finite embeddings/scores before sorting, guard zero-topic and empty-query paths, and truncate snippets on character boundaries.
- Suggested command: `/harden` — enforce panic-free behavior around semantic code navigation inputs.
- How I found this: while full-reading the next pending navigation batch, the audit scan flagged `partial_cmp(...).unwrap()`, `embedding.as_ref().unwrap()`, and byte slicing in the search/indexer paths. Tracing the code showed these were reachable from the `CodeNavigator` API used by the runtime snapshot/navigation surface.
- Fix: topic building now clears stale topic state, ignores zero-topic requests, skips missing/non-finite embeddings, and uses `total_cmp` for ranking. Semantic search now finite-normalizes scores, handles empty queries, and truncates snippets on UTF-8 boundaries. Added regression tests for zero-topic builds, non-finite embedding sorting, empty queries, and unicode snippets.

### AUD-037: Hybrid memory recall could panic on non-finite vectors or unicode truncation

- Severity: Medium
- Confidence: High
- File path and lines: `src/embedding_index.rs:20-166`, `src/memory.rs:330-1289`
- Status: Fixed.
- What the problem is: the shared in-memory embedding index accepted `NaN`/infinite vector components and ranked similarities with `partial_cmp(...).unwrap()`. `HybridMemory` also sorted several strategy scores with `partial_cmp(...).unwrap()` and used byte offsets when deriving L0/L1 summaries or truncating progressive recall content to a token budget.
- Impact: malformed model embeddings, imported memory state, empty/non-finite query vectors, or unicode-heavy memory content could crash memory recall/rendering. This is on the agent context path, so the failure mode is user-visible AgentChat/runtime availability rather than a contained low-score result.
- Recommendation: reject non-finite vectors at the embedding-index boundary, finite-normalize fused strategy scores, use total floating-point ordering, and truncate memory content only on valid UTF-8 character boundaries.
- Suggested command: `/harden` — make memory recall resilient to malformed numeric/model state and non-ASCII customer evidence.
- How I found this: while continuing the pending audit through `src/memory.rs`, the scan flagged repeated `partial_cmp(...).unwrap()` rankings and byte slicing in `derive_hierarchy()` / progressive rendering. Tracing semantic recall showed the shared `InMemoryEmbeddingIndex` had the same non-finite vector issue.
- Fix: `InMemoryEmbeddingIndex` now rejects non-finite inserts/queries, filters non-finite similarities, and uses `total_cmp`. `HybridMemory` now uses character-boundary truncation, finite-normalizes scores, and ranks with `total_cmp`. Added regression tests for non-finite embedding search, non-finite memory recall, and unicode-safe hierarchy/progressive rendering.

### AUD-038: Observability alert webhooks bypassed outbound URL policy

- Severity: High
- Confidence: High
- File path and lines: `src/observability.rs:329-520`
- Status: Fixed.
- What the problem is: `AlertManager` read comma-separated `ALERT_WEBHOOKS` and posted alerts with a default `reqwest::Client`, without the shared outbound URL validator, redirect blocking, or request timeout.
- Impact: alert webhooks carry operational incident context and run from the server process. A misconfigured or compromised webhook URL could target local/private network services or redirect alert posts to an unintended host.
- Recommendation: validate alert webhook URLs through the shared SSRF policy, disable redirects, and bound request duration.
- Suggested command: `/harden` — align observability egress with the same outbound policy used by provider/browser/webhook integrations.
- How I found this: full-reading `src/observability.rs` after the memory batch showed raw `reqwest::Client::new()` use on an env-configured webhook egress path. Earlier AUD fixes established this as a shared trust-boundary pattern.
- Fix: alert webhooks now pass through `validate_outbound_url`, use a no-redirect client, and apply a 10-second timeout. Added a unit test proving non-HTTP webhook URLs are rejected.

### AUD-039: Ollama cloud chat provider path followed redirects and parsed unbounded bodies

- Severity: High
- Confidence: High
- File path and lines: `src/ollama_client.rs:430-532`
- Status: Fixed.
- What the problem is: the `call_cloud_chat` OpenRouter/OpenAI-compatible path built a default `reqwest::Client`, posted bearer credentials to a formatted provider URL, followed redirects by default, and parsed success/error bodies with unbounded `json().await` / `text().await`.
- Impact: this path is used when AgentChat/runtime routes provider-namespaced or cloud models through `OllamaClient`. A compromised or misconfigured base URL could redirect credentialed requests, and oversized provider responses could consume memory before parsing.
- Recommendation: validate cloud provider URLs through the shared outbound policy, disable redirects, set a request timeout, and cap non-streaming response bodies before JSON parsing or error rendering.
- Suggested command: `/harden` — align the Ollama cloud fallback path with the LLM provider HTTP policy already applied to `src/llm/client.rs`.
- How I found this: full-reading the pending `src/ollama_client.rs` batch surfaced `reqwest::Client::new()`, direct bearer headers, and direct response body reads in `call_cloud_chat`.
- Fix: cloud chat URLs now pass through `validate_outbound_url`, the client uses `RedirectPolicy::none()` and a 120-second timeout, and response bodies are streamed through an 8 MiB cap before JSON parsing or error formatting. Added a regression test proving non-HTTP base URLs are rejected before request dispatch.

### AUD-040: Onboarding document ingestion read arbitrary local files without size caps

- Severity: High
- Confidence: High
- File path and lines: `src/onboard.rs:470-637`
- Status: Fixed.
- What the problem is: `ingest_file` accepted a raw `file_path`, checked `Path::exists()`, then called `std::fs::read_to_string()` for text/CSV/JSON/HTML/fallback formats without workspace resolution or a file-size limit.
- Impact: onboarding/document ingestion can be driven by operator or tool input. Without the shared path resolver, it could read server-local files outside approved workspace roots; without a size cap, a large local file could cause avoidable memory pressure before chunking.
- Recommendation: resolve paths through the shared workspace filesystem policy, require a regular file, and cap bytes before reading.
- Suggested command: `/harden` — align onboarding ingestion with the document/tool file-access policy.
- How I found this: full-reading `src/onboard.rs` after the runtime client batch showed repeated raw `read_to_string(path)` calls on caller-provided paths.
- Fix: ingestion now resolves `file_path` with `crate::harness::resolve_tool_fs_path()`, rejects non-regular files, and enforces an 8 MiB input cap before reading. Added a regression test proving oversized files are rejected before ingestion.

### AUD-041: Optimize-anything reflection proposer could panic on non-finite scores

- Severity: Medium
- Confidence: High
- File path and lines: `src/optimize_anything/proposer.rs:115-185`
- Status: Fixed.
- What the problem is: `LLMProposer::propose_with_reflection` sorted candidate scores with `partial_cmp(...).unwrap()`. Candidate scores are runtime evaluation outputs and can become `NaN` if an evaluator or upstream scorer emits malformed numeric state.
- Impact: a bad score could crash an optimization/reflection run instead of producing a deterministic ordering and continuing with degraded feedback.
- Recommendation: rank scores with total floating-point ordering or sanitize scores at the boundary.
- Suggested command: `/harden` — make optimization loops resilient to malformed evaluator outputs.
- How I found this: after reading the optimize-anything batch, the audit scan flagged the `partial_cmp(...).unwrap()` ranking path in the proposer.
- Fix: reflection ranking now uses `f64::total_cmp()`. Added a focused regression test covering a candidate list that includes `NaN`.

### AUD-042: Memory prefetch trusted model-selected file paths instead of manifest membership

- Severity: High
- Confidence: High
- File path and lines: `src/personal/agent_memory_pipeline.rs:107-220`
- Status: Fixed.
- What the problem is: memory prefetch listed markdown files under the agent home, asked the LLM to choose relevant paths, then joined each model-returned string back onto `home` and read it if it was a file. The prompt asked the model to use exact manifest paths, but the code did not enforce exact membership. The manifest walker also used `Path::is_file()`, which follows symlinks.
- Impact: a malformed or prompt-injected model response could attempt to read an arbitrary relative local file outside the intended memory manifest, and a symlinked markdown entry under `memory/` could expose content outside the memory tree.
- Recommendation: treat the LLM only as a ranker over server-built candidates. Read only exact manifest entries, and ignore symlink entries while building the manifest.
- Suggested command: `/harden` — enforce path authority at the code boundary rather than relying on prompt instructions.
- How I found this: the next personal-agent audit batch flagged `prefetch_memory_context` as an LLM-selected file-read path using raw `home.join(&rel)`.
- Fix: prefetch now builds a candidate path map from the server-generated manifest and skips any model-selected path that is not an exact key. The manifest walker now uses `walkdir` entry file type checks so symlink entries are ignored. Added regression tests for exact manifest enforcement and symlink exclusion.

### AUD-043: Operations tools accepted arbitrary local config paths

- Severity: High
- Confidence: High
- File path and lines: `src/tools/ops_tools.rs:69-227`
- Status: Fixed.
- What the problem is: `read_operations` and `list_tickets` accepted an optional `path` parameter, converted it directly to a `PathBuf`, and passed it into `load_ops_config`. The tool schema even advertised absolute paths.
- Impact: a model/tool caller could read and parse arbitrary server-local YAML files as operations config, leaking file existence, parse errors, and any valid config-shaped content outside the bound agent home.
- Recommendation: keep operator-controlled defaults such as `HSM_OPERATIONS_YAML`, but constrain model/tool-supplied path overrides to existing files under the agent home.
- Suggested command: `/harden` — enforce filesystem authority at tool input boundaries.
- How I found this: tracing `personal::ops_config::load_ops_config` callers from the pending personal config batch showed `src/tools/ops_tools.rs` was already marked done but still exposed a raw path override.
- Fix: tool path overrides now canonicalize the bound agent home and requested file and reject anything outside that home. Added focused tests for allowed in-home config paths and rejected outside paths.

### AUD-044: Markdown hygiene could overwrite symlinked instruction files outside agent home

- Severity: High
- Confidence: High
- File path and lines: `src/personal/md_hygiene.rs:148-504`
- Status: Fixed.
- What the problem is: `instruction_files` discovered top-level instruction markdown, `skills/*.md`, and `agents/*/AGENTS.md` with `exists()`, `is_dir()`, and extension checks that follow symlinks. When `HSM_MD_HYGIENE=1`, the hygiene pass backs up and overwrites selected files after LLM distillation.
- Impact: a symlinked instruction file under the agent home could cause the hygiene pass to copy and overwrite a file outside the home. This is especially risky because the feature is an automated background maintenance path.
- Recommendation: make discovery reject symlinks and require every discovered instruction file or directory to canonicalize under the canonical agent home.
- Suggested command: `/harden` — keep autonomous maintenance write paths inside their declared authority.
- How I found this: full-reading `src/personal/md_hygiene.rs` in the personal-agent batch showed the discovery funnel was later used by `std::fs::copy` and `std::fs::write`.
- Fix: `instruction_files` now canonicalizes the agent home, only accepts regular non-symlink files, only descends into non-symlink directories, and confirms canonical paths remain under the home. Added a regression test for symlinked markdown entries.

### AUD-045: Business pack file caps were applied after unbounded reads and followed symlinks

- Severity: High
- Confidence: High
- File path and lines: `src/personal/business_pack.rs:119-426`
- Status: Fixed.
- What the problem is: business pack `policy_files`, `knowledge_files`, and persona `extra_files` are intended to be relative, capped prompt attachments. The async loader used `tokio::fs::read` and then truncated, while persona rendering used `std::fs::read` and then truncated. Validation and reads also accepted symlinks through `is_file()`.
- Impact: a large configured attachment could be read fully into memory before cap enforcement, and a symlinked pack attachment could inject content from outside the business pack root into prompts.
- Recommendation: resolve pack attachments through a canonical regular-file check under the pack root and stream only `max + 1` bytes before truncating.
- Suggested command: `/harden` — enforce configured prompt/file caps before allocation and reject symlink escapes.
- How I found this: full-reading `src/personal/business_pack.rs` after the memory-prefetch fix showed similar “relative attachment” semantics, but with cap enforcement after file reads.
- Fix: added `resolve_pack_file`, async and sync capped readers, canonical pack-root checks, symlink rejection, and regression tests for symlink rejection and capped reads.

### AUD-046: Pi compatibility tools had weak path and subprocess boundaries

- Severity: High
- Confidence: High
- File path and lines: `src/pi_tools.rs`
- Status: Fixed.
- What the problem is: the exported Pi-style read/write/edit/grep/find/list/bash tools used lexical current-directory checks, followed symlinked paths, read files or command output before enforcing useful caps, and accepted a bash timeout parameter that was not actually enforced.
- Impact: an agent/tool caller could escape the project through symlinks, traverse unexpected filesystem surfaces during search/list operations, allocate excessive memory from large files or subprocess output, or leave long-running shell commands alive despite an apparent timeout.
- Recommendation: canonicalize the project root, reject symlinked file and directory targets, cap reads before full allocation, enforce command timeout with process kill/wait, and bound captured stdout/stderr.
- Suggested command: `/harden` — align Pi compatibility tools with the same filesystem and subprocess guardrails used by the rest of Company OS.
- How I found this: full-reading `src/pi_tools.rs` after the personal-agent batch showed the same raw path and subprocess classes already fixed in other tool surfaces: `Path::starts_with` checks, `read_to_string`, recursive search through symlinks, and `Command::output()` without timeout control.
- Fix: added canonical project-root helpers, existing-file/directory and write-target resolvers, symlink rejection, capped text reads, char-safe truncation, enforced bash timeout, capped stdout/stderr readers, and regression tests for symlink rejection, parent escape rejection, timeout, output cap, and unicode-safe truncation.

### AUD-047: Prolog embedding bridge could panic on non-finite vectors

- Severity: Medium
- Confidence: High
- File path and lines: `src/prolog_embedding_bridge.rs`
- Status: Fixed.
- What the problem is: `FactEmbeddingIndex::search_similar` sorted cosine scores with `partial_cmp(...).unwrap()`, while embeddings and confidence values were accepted without finite-number validation.
- Impact: malformed runtime embedding state containing `NaN` or infinities could panic the Prolog embedding bridge instead of producing deterministic degraded retrieval.
- Recommendation: reject non-finite fact embeddings at insertion, sanitize query similarity calculations, and use total floating-point ordering for ranking.
- Suggested command: `/harden` — make semantic retrieval resilient to malformed numeric state.
- How I found this: while continuing the pending audit through the Pi/Prolog batch, the scan flagged the familiar `partial_cmp(...).unwrap()` ranking pattern. Tracing insertion showed there was no finite-number guard before facts reached the index.
- Fix: `add_fact` now ignores non-finite embeddings/confidence, cosine scoring returns `0.0` for non-finite inputs/norms/results, search filters non-finite scores, sorting uses `total_cmp`, and regression tests cover non-finite facts and query vectors.

### AUD-048: Policy YAML loader read unbounded symlink-following config files

- Severity: Medium
- Confidence: High
- File path and lines: `src/policy_config.rs:75-94`
- Status: Fixed.
- What the problem is: `HSM_POLICY_FILE` is an operator-selected config path, but the loader followed symlinks and used `std::fs::read_to_string()` without a size cap before parsing YAML.
- Impact: a misconfigured policy path could read unexpected symlink targets, and an oversized policy file could cause avoidable startup/runtime memory pressure before falling back to built-in policy defaults.
- Recommendation: require a regular non-symlink policy file, cap bytes before full allocation, and reject invalid UTF-8 explicitly.
- Suggested command: `/harden` — keep startup/config file readers inside bounded, explicit file contracts.
- How I found this: while reviewing the pending Pi/Prolog/query slice, `src/policy_config.rs` was the only direct filesystem trust boundary in the group. The path is env-selected rather than model-selected, so the fix is mostly robustness and config-hardening, not a remote exploit class.
- Fix: added `read_policy_file`, a 1 MiB cap, symlink and non-regular file rejection, bounded reads, UTF-8 validation, and regression tests for oversized files and symlinked policy files.

### AUD-049: RLM Ollama bridges followed redirects and parsed unbounded response bodies

- Severity: High
- Confidence: High
- File path and lines: `src/rlm.rs:1056-1096`, `src/rlm_v2/llm_bridge.rs:134-394`
- Status: Fixed.
- What the problem is: the legacy RLM reflection path and RLM-v2 LLM bridge created default reqwest clients or direct endpoint strings for Ollama calls, followed redirects, and parsed provider JSON with `response.json().await` without a response-size cap.
- Impact: `OLLAMA_HOST`/endpoint configuration is usually local, but it is still an HTTP provider boundary. A bad endpoint or redirecting intermediary could move requests to an unintended host, and oversized non-streaming responses could consume memory before parsing.
- Recommendation: require http/https endpoints, construct API paths structurally, disable redirects, preserve request timeouts, and stream response bodies through a fixed cap before JSON parsing.
- Suggested command: `/harden` — align RLM provider calls with the hardened LLM/provider client policy used elsewhere in Company OS.
- How I found this: the RLM runtime scan showed direct `reqwest::Client` construction and `json().await` in both the old RLM reflection loop and the RLM-v2 sub-query bridge. These paths sit outside the central tool registry, so previous tool hardening did not cover them.
- Fix: added no-redirect clients, structured endpoint URL builders, http/https scheme validation, capped JSON readers, and regression tests for malformed/non-http endpoints and path/query/fragment replacement.

### AUD-050: RLM trajectory and output contracts allowed path escape or unsafe growth

- Severity: High
- Confidence: High
- File path and lines: `src/rlm_v2/trajectory.rs:199-267`, `src/rlm_v2/executor.rs:219-234`, `src/rlm_v2/mod.rs:157-169`
- Status: Fixed.
- What the problem is: `TrajectoryStore::load` and `delete` joined caller-provided IDs directly into `base_path`, allowing `../` traversal. Trajectory listing loaded JSON files without symlink or size checks. Separately, `SandboxConfig.max_output_size` was not applied to tool outputs, and `truncate_for_llm` sliced strings by byte index, which could panic on multibyte text.
- Impact: a malformed trajectory ID could escape the trajectory store for read/delete operations, symlinked or oversized trajectory files could be read during listing/loading, and unbounded or unicode-malformed output paths could degrade or crash RLM prompt assembly.
- Recommendation: validate trajectory IDs as opaque slugs, reject symlinked/non-regular trajectory files, cap trajectory reads/writes, enforce tool output caps, and make truncation char-safe.
- Suggested command: `/harden` — make RLM persistence and output boundaries match the sandbox contract advertised by the runtime.
- How I found this: full-reading the RLM-v2 trajectory and executor files after the bridge fix showed raw `base_path.join(format!("{id}.json"))`, direct `read_to_string`, an unused `max_output_size` setting, and a byte-slice truncation helper.
- Fix: added trajectory ID validation, bounded regular-file reads, symlink rejection, write-size checks, output clamping in the executor, unicode-safe truncation, and regression tests for traversal IDs, symlinked trajectory JSON, output caps, and multibyte truncation.

### AUD-051: Runtime completion callback bypassed outbound URL policy

- Severity: High
- Confidence: High
- File path and lines: `src/runtime_control.rs:274-281`
- Status: Fixed.
- What the problem is: `HSM_COMPLETION_CALLBACK_URL` was posted with a default `reqwest::Client`, so it accepted any configured URL, followed redirects, and had no request timeout.
- Impact: a bad callback configuration could send completion events to unintended internal/metadata/private hosts or hang a spawned callback task longer than intended.
- Recommendation: validate callback URLs through the shared outbound URL policy, disable redirects, and add a bounded timeout.
- Suggested command: `/harden` — keep every server-side HTTP callback behind one egress policy.
- How I found this: while reviewing the next runtime-control file, the only live I/O boundary was `publish_completion`. It bypassed the hardened URL validation already used by other Company OS HTTP surfaces.
- Fix: added shared outbound URL validation, a no-redirect client builder, and a 10-second timeout before posting completion events.

### AUD-052: Skill markdown catalog followed symlinks and read files before hard caps

- Severity: Medium
- Confidence: High
- File path and lines: `src/skill_markdown.rs:146-166`, `src/skill_markdown.rs:318-420`
- Status: Fixed.
- What the problem is: skill discovery followed symlinked directories/files and `SKILL.md` plus resource reads used full `read_to_string()` before truncating returned content.
- Impact: an operator-supplied skill root could accidentally traverse outside the intended catalog through symlinks, and oversized skill/resource files could cause avoidable memory pressure before progressive disclosure caps applied.
- Recommendation: skip symlinked catalog entries, reject symlinked/non-regular files, and enforce byte caps before allocating full file contents.
- Suggested command: `/harden` — make progressive-disclosure skill loading bounded at the filesystem edge.
- How I found this: the skill-markdown audit slice showed catalog recursion using path-level directory checks and reader functions that truncated only after full reads. The skill roots are configurable, so filesystem hygiene belongs in the catalog itself.
- Fix: added capped regular-file reading, symlink/non-regular rejection, symlink-skipping catalog traversal, and regression tests for symlinked `SKILL.md` and oversized resource files.

### AUD-053: Skill and social-memory ranking was not resilient to non-finite scores

- Severity: Medium
- Confidence: High
- File path and lines: `src/social_memory.rs:402-471`, `src/skill.rs:743-774`, `src/skill.rs:1827-2049`
- Status: Fixed.
- What the problem is: social delegation and skill retrieval/ranking accepted non-finite JW, confidence, or embedding scores and used partial floating-point comparisons on ranking paths.
- Impact: malformed serialized state or generated embedding vectors containing `NaN`/infinity could panic or produce unstable retrieval/delegation ordering instead of degrading deterministically.
- Recommendation: sanitize non-finite numeric inputs at ranking boundaries, use total ordering for floats, and return neutral scores for invalid vectors.
- Suggested command: `/harden` — treat model/state numeric output as untrusted until finite-checked.
- How I found this: the scan for `partial_cmp(...).unwrap()` and ranking paths in the current skills/social-memory slice showed the same non-finite score class fixed in earlier graph and memory modules.
- Fix: sanitized JW and cosine inputs/results, switched ranking paths to `total_cmp`, added finite fallbacks for skill confidence sorting, and added regression tests for non-finite JW, non-finite cosine vectors, and finite-score fallback.

### AUD-054: Team API prompt preview could panic on multibyte system prompts

- Severity: Medium
- Confidence: High
- File path and lines: `src/team_api.rs:292-299`
- Status: Fixed.
- What the problem is: `get_member` previewed long system prompts with `&prompt[..500]`, slicing by bytes rather than UTF-8 character boundaries.
- Impact: a tenant role prompt containing multibyte characters past the 500-byte boundary could panic the member-detail API instead of returning a preview.
- Recommendation: truncate prompt previews by characters or use a shared unicode-safe truncation helper.
- Suggested command: `/harden` — remove byte slicing from user/tenant-visible strings.
- How I found this: the team API review flagged direct byte slicing in a route handler. The prompt is generated from tenant/team configuration, so it can reasonably contain non-ASCII text.
- Fix: added `preview_chars` and a regression test with repeated multibyte characters.

### AUD-055: Scheduler workers executed lowest priority jobs before critical jobs

- Severity: Medium
- Confidence: High
- File path and lines: `src/scheduler/mod.rs:437-444`
- Status: Fixed.
- What the problem is: workers sorted queued jobs highest-first and then used `Vec::pop()`, which removes from the end. That inverted execution order and ran the lowest-priority job first.
- Impact: critical scheduled jobs could sit behind low-priority work, undermining scheduler semantics during operational load.
- Recommendation: either sort lowest-first before `pop()` or remove from the front after sorting highest-first, and pin the behavior with a regression test.
- Suggested command: `/harden` — verify scheduling invariants with behavior tests, not just type-level checks.
- How I found this: full-reading `src/scheduler/mod.rs` after the handoff showed the sort/pop mismatch in the worker loop. The priority values are explicit, so the intended order was unambiguous.
- Fix: changed the queue sort to lowest-first so `pop()` returns the highest-priority job and added `worker_dequeues_highest_priority_first`.

### AUD-056: Opt-in telemetry endpoint bypassed shared outbound policy

- Severity: High
- Confidence: High
- File path and lines: `src/telemetry.rs:112-126`, `src/telemetry.rs:368-383`
- Status: Fixed.
- What the problem is: `HSM_TELEMETRY_ENDPOINT` was opt-in, but once enabled it accepted any endpoint string and posted with a default redirect-following HTTP client.
- Impact: a bad telemetry endpoint configuration could send telemetry envelopes to private/internal/metadata hosts or follow redirects to a different destination.
- Recommendation: validate telemetry endpoints with the shared outbound URL policy, reject unsupported schemes, and disable redirects on telemetry clients.
- Suggested command: `/harden` — keep optional analytics egress behind the same SSRF policy as other server-side callbacks.
- How I found this: while reviewing the next pending `src/telemetry.rs`, the HTTP boundary mirrored earlier provider/callback issues: env-selected URL, bearer key, default reqwest client, no shared URL validation.
- Fix: telemetry now validates the endpoint through `validate_outbound_url`, disables redirects, and disables telemetry if endpoint validation fails; regression coverage rejects a non-http endpoint.

### AUD-057: Tenant and usage persistence accepted path-like identifiers

- Severity: High
- Confidence: High
- File path and lines: `src/tenant.rs:253-364`, `src/tenant.rs:393-397`, `src/usage_tracker.rs:142-198`
- Status: Fixed.
- What the problem is: tenant and usage persistence joined tenant IDs directly into filesystem paths. Tenant IDs are generated as UUIDs in the create path, but persisted `tenants.json`, direct registry calls, and usage tracker callers could provide path-like IDs.
- Impact: malformed tenant/usage IDs could escape the intended `tenants/` or `usage/` directories during load/save/delete/flush operations, especially after persisted state corruption or a bad auth/context boundary.
- Recommendation: validate tenant IDs before all tenant filesystem operations, drop invalid persisted tenant records, and only flush/load usage files with filename-safe identifiers.
- Suggested command: `/harden` — treat persisted IDs as untrusted before turning them into paths.
- How I found this: the tenant and usage audit scan showed direct `base_dir.join(...).join(tenant_id)` and `format!("{tenant_id}.json")` writes. Tracing create showed UUID generation, but load and public methods still needed defense in depth.
- Fix: added UUID validation for tenant registry filesystem methods and persisted tenant loading, filename-safe usage ID checks, symlink/non-file skipping on usage load, and regression tests for path-like tenant and usage IDs.

### AUD-058: TypeDB score writes and delegation ranking accepted non-finite floats

- Severity: Medium
- Confidence: High
- File path and lines: `src/typedb/agent_graph.rs:132-178`, `src/typedb/memory_graph.rs:34-110`, `src/typedb/promise_graph.rs:144-315`
- Status: Fixed.
- What the problem is: TypeDB write/query helpers interpolated proficiency, importance, confidence, reliability, and composite scores into TypeQL or sorted them without first checking for `NaN`/infinity.
- Impact: malformed runtime numeric state could produce invalid TypeQL, unstable ranking, or a panic in delegation candidate sorting.
- Recommendation: clamp TypeDB score-like values to finite `[0, 1]` at write/read/ranking boundaries and use total float ordering.
- Suggested command: `/harden` — sanitize model/runtime numeric output before database writes and ranking.
- How I found this: the scan flagged `partial_cmp(...).unwrap()` in `typedb/promise_graph.rs`; reading adjacent TypeDB modules showed the same score-like values were also interpolated into TypeQL writes.
- Fix: added finite `[0, 1]` guards in agent, memory, and promise graph helpers; delegation candidate sorting now uses `total_cmp`; regression tests cover non-finite score fallback.

### AUD-059: Vault import/export read unbounded symlink-following files

- Severity: Medium
- Confidence: High
- File path and lines: `src/vault.rs:165-168`, `src/vault.rs:461-527`
- Status: Fixed.
- What the problem is: vault note parsing and graph export merging used full `read_to_string()` reads without explicit size caps or symlink/non-regular file rejection.
- Impact: a vault directory or export graph containing unexpectedly large or symlinked files could cause memory pressure or read outside the intended vault/export file boundary during import/merge.
- Recommendation: use capped regular-file readers for vault notes and export graphs, reject symlinks/non-regular files at the read boundary, and validate UTF-8 explicitly.
- Suggested command: `/harden` — make all markdown/import surfaces bounded before parsing.
- How I found this: after reviewing the TypeDB slice, `src/vault.rs` was the remaining pending file with real filesystem import/export I/O. It had the same full-read-before-cap pattern fixed in skill markdown and policy readers.
- Fix: added capped text reads for vault notes and export graphs, symlink/non-regular file rejection, UTF-8 validation, and regression tests for oversized and symlinked vault files.

### AUD-060: RLS scaffold enabled policies before tenant GUC rollout was universal

- Severity: High
- Confidence: High
- File path and lines: `migrations/20260520150000__rls_scaffolding.sql:1-103`, `src/company_os/tenant.rs:1-26`
- Status: Fixed.
- What the problem is: the RLS scaffold migration said it was non-enforcing/disabled until the Rust layer universally sets `app.current_company_id`, but the SQL ran `ALTER TABLE ... ENABLE ROW LEVEL SECURITY` and only used `NO FORCE ROW LEVEL SECURITY`. In Postgres, enabled RLS still applies to ordinary non-owner roles; `NO FORCE` only lets table owners bypass.
- Impact: deployments using a non-owner application role could start getting empty reads or rejected writes on tenant tables before all query paths use `tenant_tx` / `SET LOCAL app.current_company_id`. That is a production availability risk and can create confusing partial tenant isolation.
- Recommendation: keep the helper and policies as scaffold, but explicitly disable RLS until a later cutover migration can prove every tenant-scoped transaction sets the GUC and then re-enable/force RLS.
- Suggested command: `/harden` — make staged security migrations fail closed only after runtime wiring is complete.
- How I found this: full SQL migration review flagged the mismatch between the migration comments and Postgres semantics; a repo scan found the intended tenant GUC helper exists, but the rollout is still documented as staged rather than universal.
- Fix: added `migrations/20260615120000__disable_rls_until_guc_rollout.sql`, which leaves policies in place and explicitly runs `NO FORCE ROW LEVEL SECURITY` plus `DISABLE ROW LEVEL SECURITY` for the scaffolded tables.

### AUD-061: AgentChat request caps counted notes but not note/body size

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/api/agent-chat-reply/route.ts:119-178`, `web/company-console/app/api/agent-chat-reply/stream/route.ts:22-83`
- Status: Fixed.
- What the problem is: AgentChat JSON and NDJSON routes limited the notes array to 500 entries, but accepted arbitrarily large request bodies and arbitrarily long note text before compaction.
- Impact: an operator-authenticated or dev-open route could parse very large chat payloads into memory, tying up the Next.js server and making the UI appear hung before the worker/runtime path even starts.
- Recommendation: reject declared oversized request bodies before JSON parse and enforce per-note text caps consistently across JSON and streaming routes.
- Suggested command: `/harden` — apply explicit request-size contracts at expensive parsing boundaries.
- How I found this: the Company Console API batch focused on AgentChat runtime routes. Both routes had `MAX_NOTES` comments for memory exhaustion but no byte/text cap, so the guard did not actually bound payload size.
- Fix: added `MAX_REQUEST_BYTES` and `MAX_NOTE_TEXT_CHARS` guards to both AgentChat routes, returning `413` for oversized declared bodies and `400` for too-large notes; added a product-surface contract test so the guards remain present.

### AUD-062: Company Console proxy routes bypassed operator-token auth

- Severity: High
- Confidence: High
- File path and lines: `web/company-console/app/api/company-search/route.ts:1-127`, `web/company-console/app/api/company/[[...path]]/route.ts:1-73`, `web/company-console/app/api/company/companies/[companyId]/memory/[memoryId]/delete/route.ts:1-53`, `web/company-console/app/api/company/companies/[companyId]/workspace/file/delete/route.ts:1-52`, `web/company-console/app/api/company/delete-workspace-file/route.ts:1-71`, `web/company-console/app/api/paperclip/[[...path]]/route.ts:1-40`
- Status: Fixed.
- What the problem is: several Company Console routes proxied Company OS search/data/delete and Paperclip upstream APIs without calling `verifyOperatorToken`, while adjacent routes such as console proxy, companies.sh, council, and dictation were guarded.
- Impact: in a production console deployment with `OPERATOR_SECRET` configured, these unguarded routes could still expose Company OS task/search data or forward destructive workspace/memory delete requests through the Next.js server if the upstream Rust service accepted the request.
- Recommendation: require the same operator-token gate on all Next.js routes that expose Company OS data or proxy mutating requests.
- Suggested command: `/harden` — centralize proxy auth requirements and keep contract tests for sensitive route families.
- How I found this: the Company Console route audit compared imports/call sites for `verifyOperatorToken` across adjacent API routes and found the Company OS proxy/search/delete family missing the guard.
- Fix: added `verifyOperatorToken` / `unauthorizedResponse("json")` to the search, company proxy, memory delete, workspace file delete, flat workspace delete, and Paperclip proxy routes; extended the product-surface contract test to require auth on those files.

### AUD-063: Operator dictation accepted unbounded audio/transcript payloads

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/api/operator-dictation/route.ts:1-97`
- Status: Fixed.
- What the problem is: the dictation route accepted multipart audio and JSON transcripts, then converted the uploaded audio to a `Buffer`, without request-byte, audio-byte, or transcript-length caps.
- Impact: an operator-authenticated or dev-open route could allocate large buffers or spend unnecessary transcription/cleanup work on oversized dictation payloads.
- Recommendation: reject declared oversized requests before parsing, enforce a maximum audio upload size before `arrayBuffer()`, and bound transcript length on JSON requests.
- Suggested command: `/harden` — apply upload limits to every route that calls `formData()`, `arrayBuffer()`, or model cleanup.
- How I found this: the route scan flagged `formData()` followed by `Buffer.from(await audioEntry.arrayBuffer())`; unlike AgentChat, the route had rate limiting but no payload-size contract.
- Fix: added `MAX_DICTATION_REQUEST_BYTES`, `MAX_AUDIO_BYTES`, and `MAX_TRANSCRIPT_CHARS` guards, returning `413` for oversized requests; added a product-surface contract test for the limits.

### AUD-064: Company Console skill/context panels rendered locale-dependent values during hydration

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/CompanySkillsPanel.tsx:30-177`, `web/company-console/app/components/CompanyContextPanel.tsx:82-88`
- Status: Fixed.
- What the problem is: the skill panel rendered `Date.toLocaleString()` timestamps and the context panel rendered `draft.length.toLocaleString()` directly in client components. Those values can differ between the server render and browser hydration when locale or time-zone settings do not match.
- Impact: these panels could trigger React hydration mismatch warnings and force client regeneration, matching the class of browser errors operators were seeing in the workspace UI.
- Recommendation: avoid locale-dependent formatting in server-rendered client component output; use deterministic formatting or defer browser-local presentation until after hydration.
- Suggested command: `/harden` — add hydration-safe render contracts for operator-critical panels.
- How I found this: the component batch scan checked for SSR hydration risks (`Date.now`, random values, browser-only branches, and locale formatting) after the browser had previously reported hydration failures.
- Fix: replaced the skill timestamps with deterministic UTC formatting, replaced the context character count with a plain numeric render, and added a product-surface contract test forbidding locale-dependent render output in these panels.

### AUD-065: Company Console policy queue rendered locale-dependent due dates during hydration

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/PolicyQueuePanel.tsx:95-304`
- Status: Fixed.
- What the problem is: the policy/human-inbox queue rendered task due dates with `Date.toLocaleDateString()` during the component render path.
- Impact: server-rendered date text could differ from the browser locale/time-zone output, causing React hydration mismatch warnings and client-side regeneration on an operator-critical queue.
- Recommendation: keep SSR-visible date output deterministic unless it is intentionally hydrated after mount.
- Suggested command: `/harden` — continue enforcing hydration-safe output in high-traffic console panels.
- How I found this: the follow-up component scan looked for locale/time/random render paths after AUD-064 and found the same hydration class in the policy queue due-date display.
- Fix: replaced the rendered due-date label with a deterministic UTC `YYYY-MM-DD` formatter and extended the product-surface hydration contract to include `PolicyQueuePanel`.

### AUD-066: Agent console panels rendered locale/current-clock timestamps during hydration

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/console/AgentInstructionsSkillsPanel.tsx:12-193`, `web/company-console/app/components/console/AgentRunsPanel.tsx:72-593`, `web/company-console/app/components/console/AgentWorkspacePanel.tsx:93-607`
- Status: Fixed.
- What the problem is: agent inventory/run/workspace panels rendered `Date.toLocaleString()`, `Date.toLocaleDateString()`, or `Date.now()`-derived "time ago" strings in SSR-visible render paths.
- Impact: timestamps could differ between server render and client hydration, producing mismatch warnings and regenerating important agent evidence/workspace panels.
- Recommendation: render deterministic UTC timestamps in SSR-visible UI, or explicitly defer relative/local time labels until after hydration.
- Suggested command: `/harden` — keep the hydration-safe timestamp contract expanding across console panels.
- How I found this: the console component audit scanned for locale/time/random render hazards after fixing the shared queue panels.
- Fix: replaced instruction-file, run, artifact, feedback, and workspace modified-time labels with deterministic UTC formatting, and expanded the product-surface contract to reject locale/current-clock rendering in those panels.

### AUD-067: Dead Star panel rendered locale-dependent date and currency text during hydration

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/console/DeadStarPanel.tsx:1-449`
- Status: Fixed.
- What the problem is: the Dead Star evidence panel rendered `Date.toLocaleDateString()` and `Number.toLocaleString()` currency values in SSR-visible output.
- Impact: operator-visible customer/evidence text could differ between server and browser locale settings, producing hydration mismatch warnings and client-side regeneration on the workspace console.
- Recommendation: render deterministic UTC dates and stable numeric text in SSR-visible product surfaces unless locale formatting is explicitly deferred until after hydration.
- Suggested command: `/harden` — keep extending the hydration-safe output contract across remaining console panels.
- How I found this: the next console component audit scanned for locale/time/random render hazards after AUD-066.
- Fix: replaced rendered dates with UTC `YYYY-MM-DD` strings, rendered USD values with deterministic fixed decimals, and added `DeadStarPanel` to the product-surface hydration contract.

### AUD-068: Kanban board rendered locale-dependent due dates during hydration

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/console/KanbanBoardPanel.tsx:1-636`
- Status: Fixed.
- What the problem is: board task cards and the task detail drawer rendered due dates with `Date.toLocaleDateString()` and `Date.toLocaleString()` in SSR-visible output.
- Impact: operator task-board text could differ between server and browser locale/time-zone settings, causing hydration mismatch warnings and regenerating the active board UI.
- Recommendation: keep due-date text deterministic in SSR-visible paths, and defer current-time-derived overdue styling until after hydration.
- Suggested command: `/harden` — continue expanding hydration-safe timestamp checks across task and evidence surfaces.
- How I found this: the next console-panel audit scanned for locale/time/random render hazards in remaining workspace panels.
- Fix: replaced due-date labels with deterministic UTC date/time text, deferred overdue state until after mount, and added `KanbanBoardPanel` to the product-surface hydration contract.

### AUD-069: Shared Button primitive implicitly submitted enclosing forms

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/components/ui/button.tsx:1-86`
- Status: Fixed.
- What the problem is: the shared `Button` primitive did not provide a default `type`, so plain `<Button>` instances inside forms inherited the browser default `submit` behavior.
- Impact: console action buttons used inside task-creation, labeling, upload, and dialog flows could accidentally submit enclosing forms or trigger validation when the operator intended a local action.
- Recommendation: shared button primitives should default native button rendering to `type="button"` and require callers to opt into `type="submit"`.
- Suggested command: `/harden` — keep form/control primitives defensive by default.
- How I found this: the shared UI primitive audit reviewed Radix/shadcn wrappers for high-leverage accessibility and form-behavior issues.
- Fix: defaulted plain Button and rendered native button clones to `type="button"` unless a caller supplies an explicit type, and added a product-surface contract test.

### AUD-070: AgentChat harness and temporal paths read unbounded response bodies before slicing

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/agent-chat-ax-gate.ts:1-169`, `web/company-console/app/lib/agent-chat-continual-stack.ts:1-409`, `web/company-console/app/lib/agent-chat-temporal.ts:1-248`
- Status: Fixed.
- What the problem is: optional Ax/harness, temporal LLM, and blob-store error paths used full `Response.text()` reads before slicing output for errors or NDJSON parsing.
- Impact: a wedged or compromised local harness/blob proxy or LLM-compatible endpoint could return a very large body and make the Company Console allocate unnecessary memory while AgentChat is already in a failure path.
- Recommendation: read external harness/proxy responses through bounded stream readers and cancel once the cap is reached.
- Suggested command: `/harden` — keep all AgentChat runtime and sidecar boundaries capped by size and time.
- How I found this: the AgentChat lib audit scanned harness/provider paths for fetches, secret-bearing requests, and unbounded body reads.
- Fix: added capped stream readers to `agent-chat-ax-gate`, `agent-chat-continual-stack`, and `agent-chat-temporal`, used them for Ax/temporal responses and blob-store errors, and added a product-surface contract test that rejects direct `res.text()` in those harness paths.

### AUD-071: AgentChat server and stream failure paths still read unbounded error bodies

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/agent-chat-server.ts:1-3521`, `web/company-console/app/lib/agent-chat-stream-server.ts:1-1905`
- Status: Fixed.
- What the problem is: the remaining AgentChat worker/LLM failure paths still used direct `Response.text()` reads for execute-worker and LLM error responses.
- Impact: a wedged local worker or LLM-compatible endpoint could return a very large error body and force unnecessary memory allocation while AgentChat was already handling a failure.
- Recommendation: all AgentChat runtime boundaries should read diagnostic/error bodies through bounded stream readers and cancel after the diagnostic cap.
- Suggested command: `/harden` — keep AgentChat provider, harness, and sidecar boundaries bounded by request size, response size, and timeout.
- How I found this: after AUD-070, the dedicated AgentChat server/stream audit scanned the remaining large runtime files for direct body reads.
- Fix: exported a shared `readTextCapped` helper from `agent-chat-server`, used it for execute-worker and LLM error bodies, reused it in `agent-chat-stream-server` retry/non-OK paths, and expanded the product-surface contract to reject direct named response `.text()` calls in AgentChat harness/server files.

### AUD-072: AgentChat intel-context subprocess output was accumulated without a size cap

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/hsm-intel-context.ts:1-77`
- Status: Fixed.
- What the problem is: the optional intel-context helper spawned `scripts/lib/hsm_intel_context.py` and appended stdout/stderr chunks until process exit or timeout without limiting accumulated text.
- Impact: a noisy, compromised, or wedged configured intel sidecar could make the Next.js AgentChat process allocate excessive memory during worker-dispatch prompt assembly.
- Recommendation: subprocess bridges that feed AgentChat context should cap stdout/stderr independently and keep timeout behavior.
- Suggested command: `/harden` — audit remaining subprocess and local sidecar bridges for bounded output and secret-safe diagnostics.
- How I found this: the Company Console lib audit reviewed spawned helper paths reachable from AgentChat dispatch after the response-body cap fixes.
- Fix: added stdout/stderr caps and an `appendCapped` helper in `hsm-intel-context.ts`, and added a product-surface contract test that prevents unbounded `out += String(c)` / `err += String(c)` patterns from returning.

### AUD-073: OpenCode escalation subprocess output was accumulated without a size cap

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/opencode-escalation.ts:1-93`
- Status: Fixed.
- What the problem is: optional OpenCode escalation appended stdout/stderr chunks until CLI close or timeout, then sliced only after accumulation.
- Impact: when enabled, a noisy or wedged escalation CLI could allocate excessive memory in the Next.js server during AgentChat recovery from missing tool evidence.
- Recommendation: all CLI sidecar bridges should cap stdout/stderr while reading, not only slice the final summary.
- Suggested command: `/harden` — keep subprocess bridges bounded and evidence-oriented.
- How I found this: after fixing the intel-context sidecar, the next Company Console lib audit scanned other spawned helper paths.
- Fix: added stdout/stderr caps plus `appendCapped` in `opencode-escalation.ts`, and expanded the product-surface contract to reject unbounded output accumulation in both sidecar bridge files.

### AUD-074: Dictation cleanup/STT error paths read full response bodies before slicing

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/operator-dictation-server.ts:1-287`
- Status: Fixed.
- What the problem is: Ollama cleanup and Groq transcription error handlers used `Response.text()` and only sliced the string after the full body was read.
- Impact: a failing local Ollama endpoint or remote STT provider could return a large diagnostic body and waste server memory during voice-to-AgentChat processing.
- Recommendation: dictation provider error bodies should use the shared capped response reader, same as AgentChat provider and harness paths.
- Suggested command: `/harden` — keep voice, LLM, and sidecar provider boundaries consistent.
- How I found this: the operator dictation server scan checked provider fetch paths for body caps, timeouts, and secret-bearing headers.
- Fix: reused `readTextCapped` from AgentChat server helpers for both dictation provider error paths and added a contract test that rejects direct `res.text()` in the dictation server.

### AUD-075: Memory citation fallback ids depended on current time

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/lib/memory-source-citations.ts:1-101`
- Status: Fixed.
- What the problem is: `parseMemorySearchCitations` generated fallback match ids using `Date.now()` when retrieval rows lacked stable ids.
- Impact: if citations are parsed in an SSR-visible render path, the same memory search payload could produce different ids between server render and client hydration, causing citation chip mismatch/regeneration.
- Recommendation: fallback ids in render-adjacent helpers should be deterministic from payload position/content.
- Suggested command: `/harden` — continue removing current-time fallback ids from render-adjacent data mappers.
- How I found this: the Company Console lib scan checked for `Date.now()`/locale/random hazards in remaining render-adjacent helpers.
- Fix: changed fallback ids to `match-${out.length}` and added a product-surface contract test preventing `Date.now()` in memory citation parsing.

### AUD-076: Hire page could redirect after a partial agent creation failure

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/workspace/hire/page.tsx:185-222`
- Status: Fixed.
- What the problem is: `hireSelected` called `setError(...)` inside the creation loop but later checked the stale `error` state from the current render before redirecting to `/workspace/agents`.
- Impact: when one agent was created and a later selected agent failed, the UI could navigate away from the error state, making the partial failure easy to miss.
- Recommendation: async mutation flows should use local success/failure state for same-turn control flow, and reserve React state for rendering.
- Suggested command: `/harden` — tighten user-visible mutation contracts and partial-failure behavior.
- How I found this: the workspace page audit read the hire flow after scanning task/agent mutation pages.
- Fix: added a local `failed` flag and gate the redirect on `!failed`.

### AUD-077: Intelligence page formatted currency with the runtime default locale

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/workspace/intelligence/page.tsx:47-50`
- Status: Fixed.
- What the problem is: `formatUsd` used `Intl.NumberFormat(undefined, ...)`, allowing server render and browser hydration to choose different locales.
- Impact: the Intelligence KPI strip could produce hydration mismatches or visible client regeneration when server and operator browser locales differ.
- Recommendation: SSR-visible formatting in client components should use explicit locales or precomputed server snapshots.
- Suggested command: `/harden` — continue removing locale/current-time hydration hazards.
- How I found this: the Intelligence page audit searched for `Intl`, `Date`, locale, and random render hazards.
- Fix: changed the formatter to `Intl.NumberFormat("en-US", ...)`.

### AUD-078: My Work computed the recent-activity cutoff during render

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/app/workspace/my-work/page.tsx:112-149`
- Status: Fixed.
- What the problem is: the "Recently Touched" list used `Date.now()` inside a render-time `useMemo`.
- Impact: the server-rendered task list could differ from the browser's first render around the 24-hour cutoff, causing hydration mismatch or client-side regeneration.
- Recommendation: any current-clock value that affects visible markup should be captured after hydration or supplied as a stable server snapshot.
- Suggested command: `/harden` — continue removing render-time clock reads from client components.
- How I found this: the remaining workspace route audit scanned for current-time, random, locale, raw HTML, and fetch hazards.
- Fix: initialized a `nowMs` state to `null`, set it in `useEffect`, and made the recent-task filter return an empty hydration-stable list until the client clock is available.

### AUD-079: Embedded dashboard UI package rendered clock and locale-dependent labels

- Severity: Medium
- Confidence: High
- File path and lines: `web/company-console/ui/src/components/ActiveAgentsPanel.tsx`, `web/company-console/ui/src/components/ActivityCharts.tsx`, `web/company-console/ui/src/components/ActivityRow.tsx`, `web/company-console/ui/src/lib/timeAgo.ts`, `web/company-console/ui/src/lib/utils.ts`, `web/company-console/ui/src/pages/Dashboard.tsx`
- Status: Fixed.
- What the problem is: the embedded dashboard package used render-time `Date.now()`, `new Date()`, and default-locale `toLocale*` formatting for visible activity dates, relative times, chart buckets, and currency strings.
- Impact: the dashboard could hydrate with different labels, recent-row membership, or chart buckets between server and browser, especially across locale/time-zone boundaries or near the 24-hour/recent-window cutoff.
- Recommendation: SSR-visible dashboard helpers should take an explicit clock/locale or render stable placeholders until client hydration supplies current time.
- Suggested command: `/harden` — keep shared UI package date/currency helpers deterministic by default.
- How I found this: the Company Console UI package audit scanned remaining dashboard widgets for current-time, random, locale, raw HTML, and browser-only render hazards.
- Fix: moved dashboard clock reads into `useEffect`, threaded the hydrated clock into relative-time and chart helpers, made helper defaults deterministic, used explicit `en-US` formatting, and added the missing `checked_out_until` field to the local dashboard task type.

### AUD-080: Desktop and Node harness service boundaries accepted unbounded bodies or unsafe external URLs

- Severity: High
- Confidence: High
- File path and lines: `services/agent-chat-harness/src/server.ts`, `services/agent-chat-harness/src/runner.ts`, `services/claude-harness/src/server.ts`, `services/claude-harness/src/company_runner.ts`, `services/company-os-mcp-server/src/client.ts`, `services/executor/src/server.ts`, `services/executor/src/runtime.ts`, `services/executor/src/sources.ts`, `services/executor/src/mcp-server.ts`, `web/company-console-desktop/src/main.ts`
- Status: Fixed.
- What the problem is: local harness/executor HTTP servers read request bodies without size caps, several service clients parsed full upstream error/spec/tool response bodies, and the Electron shell passed every `window.open` target directly to `shell.openExternal`.
- Impact: a local or configured upstream caller could exhaust memory with oversized request/response bodies, and a compromised or buggy renderer could ask the desktop shell to open non-web URL schemes.
- Recommendation: all service HTTP boundaries should enforce request and response body caps; desktop shells should allowlist external URL schemes before handing them to the OS.
- Suggested command: `/harden` — keep service/desktop trust boundaries explicit and bounded.
- How I found this: the desktop/services audit scanned for `readBody`, `.text()`, full `json()` response parsing, subprocess boundaries, and Electron external URL handling.
- Fix: added per-service request-body caps, capped upstream response readers, bounded MCP/Executor JSON parsing, and allowed only `http:`, `https:`, and `mailto:` external URLs from the desktop shell.

### AUD-081: Executor sandbox subprocess output was accumulated without caps

- Severity: High
- Confidence: High
- File path and lines: `services/executor/src/sandbox.ts`
- Status: Fixed.
- What the problem is: both local `tsx` sandbox runs and SmolVM-backed Python actions appended stdout/stderr chunks into strings without a maximum size.
- Impact: untrusted or model-generated sandbox code could produce very large output and force the executor process to retain it in memory until timeout or process exit.
- Recommendation: subprocess output capture should be byte-capped with explicit truncation markers, independent of execution timeout.
- Suggested command: `/harden` — continue bounding execution surfaces where model-written code can amplify output.
- How I found this: full executor sandbox review after the Node/TS service scan found `stdout +=` / `stderr +=` accumulation in both execution backends.
- Fix: added `HSM_EXECUTOR_MAX_OUTPUT_BYTES` with a 1 MiB default cap and routed sandbox stdout/stderr appends through a byte-capped helper.

### AUD-082: Imported Statica desktop shell disabled Electron web security and renderer sandboxing

- Severity: High
- Confidence: High
- File path and lines: `services/statica/apps/desktop/src/main/index.ts`
- Status: Fixed.
- What the problem is: the BrowserWindow set `webSecurity: false` and `sandbox: false` while exposing privileged desktop/daemon IPC to renderer code.
- Impact: any renderer compromise or loaded-content bug would have a weaker browser security boundary around desktop IPC, daemon token sync, and shell-open workflows.
- Recommendation: Electron windows that expose privileged IPC should keep `contextIsolation`, `nodeIntegration: false`, `sandbox`, and `webSecurity` explicitly enabled unless a narrowly documented exception exists.
- Suggested command: `/harden` — keep desktop shell security defaults explicit.
- How I found this: the Statica desktop audit scanned Electron main-process files for BrowserWindow security options and shell/IPC boundaries.
- Fix: set `contextIsolation: true`, `nodeIntegration: false`, `sandbox: true`, and `webSecurity: true`, and updated the stale security-boundary comment.

### AUD-083: Statica desktop CLI bootstrap and daemon auth paths had weak download/body boundaries

- Severity: High
- Confidence: High
- File path and lines: `services/statica/apps/desktop/src/main/cli-bootstrap.ts`, `services/statica/apps/desktop/src/main/daemon-manager.ts`
- Status: Fixed.
- What the problem is: first-run CLI bootstrap followed redirects and streamed archives without host or size limits before checksum verification, and the daemon token-mint path accepted renderer-supplied API URLs plus unbounded token response bodies.
- Impact: compromised release/network metadata or renderer-controlled configuration could force large downloads/responses or send credential-bearing token-mint requests to unsupported URL schemes.
- Recommendation: updater/bootstrap downloads should pin allowed HTTPS hosts, cap response sizes, and validate renderer-supplied API origins before sending credentials.
- Suggested command: `/harden` — keep desktop bootstrap/auth network paths bounded and origin-validated.
- How I found this: the Statica desktop audit scanned CLI bootstrap and daemon manager code for `fetch`, redirects, raw response reads, and renderer-to-main IPC trust boundaries.
- Fix: added allowed-host validation for CLI download redirects, archive/checksum size caps, bounded token response reads, and `http`/`https` validation/normalization for target API URLs.

### AUD-084: Statica core API client parsed remote JSON bodies without caps

- Severity: High
- Confidence: High
- File path and lines: `services/statica/core/api/client.ts`
- Status: Fixed.
- What the problem is: the shared Statica `ApiClient` used `res.json()` directly for normal responses, upload responses, and error payloads.
- Impact: a compromised, misconfigured, or hostile API endpoint could force the browser/Electron renderer to buffer and parse oversized JSON/error bodies, creating avoidable memory pressure on the user-facing process.
- Recommendation: central API clients should enforce response-size limits before JSON parsing and reuse that bounded reader for success and error bodies.
- Suggested command: `/harden` — keep remote response parsing bounded at shared client boundaries.
- How I found this: while continuing the Statica core audit, the response-body scan flagged `res.json()` in the central client. Tracing call sites showed all API, upload, and error paths flowed through the same file, making this a confirmed shared-boundary issue rather than endpoint-specific style.
- Fix: added a 4 MiB bounded text/JSON reader, applied it to success responses, upload responses, and error-message parsing, and added focused ApiClient tests for oversized success/error responses.

### AUD-085: Statica WebSocket client parsed untrusted frames without syntax or size guards

- Severity: Medium
- Confidence: High
- File path and lines: `services/statica/core/api/ws-client.ts`
- Status: Fixed.
- What the problem is: every incoming WebSocket frame was passed directly to `JSON.parse(event.data)` and assumed to have a usable `type`.
- Impact: a malformed or unexpectedly large realtime frame from a server/proxy bug could throw inside the message handler or force unnecessary parse work in the browser/Electron renderer, interrupting realtime cache synchronization.
- Recommendation: realtime clients should discard unsupported, malformed, missing-type, and oversized frames at the socket boundary before dispatching to application handlers.
- Suggested command: `/harden` — keep realtime/event ingestion boundaries defensive.
- How I found this: while auditing the Statica realtime slice, the WebSocket provider looked clean but the lower-level `WSClient` still owned frame parsing. The direct `JSON.parse` was reachable for all realtime events.
- Fix: added a 1 MiB WebSocket message cap, support checks for string/ArrayBuffer/Blob frames, malformed JSON handling, and type-field validation before dispatch.

### AUD-086: Statica runtime update checker parsed GitHub release JSON without a cap

- Severity: Medium
- Confidence: High
- File path and lines: `services/statica/core/runtimes/queries.ts`
- Status: Fixed.
- What the problem is: `latestCliVersionOptions()` fetched GitHub's latest-release endpoint directly and called `resp.json()` without a response-size guard or runtime shape check.
- Impact: even though this is a fixed public, credentialless URL, an oversized or malformed release response could still waste memory/parse work in the browser/Electron client and return a non-string value into version comparison.
- Recommendation: direct external fetches outside the shared API client should apply the same bounded-read pattern and validate the fields they consume.
- Suggested command: `/harden` — keep all client-side external fetches bounded, not only authenticated API fetches.
- How I found this: after fixing AUD-084, the remaining Statica core scan showed a direct `fetch()`/`resp.json()` in the runtime update checker that bypassed the shared capped `ApiClient`.
- Fix: added a 256 KiB bounded JSON reader for the GitHub release response and return `tag_name` only when it is actually a string.

### AUD-087: Statica E2E fixture had an orphaned ensure-workspace method body

- Severity: High
- Confidence: High
- File path and lines: `services/statica/e2e/e2e/fixtures.ts`
- Status: Fixed.
- What the problem is: the `ensureWorkspace` method declaration was missing, leaving raw `const res = ...` statements directly inside the `TestApiClient` class body.
- Impact: the E2E helper could not typecheck or run, so tests using `loginAsDefault()` / `createTestApi()` were structurally broken before reaching browser assertions.
- Recommendation: keep E2E fixtures covered by package-local typecheck/tests and avoid marking e2e coverage healthy when helper modules fail to parse.
- Suggested command: `/harden` — keep test infrastructure itself in the verification path.
- How I found this: while reading the smaller Statica e2e files to continue the pending audit, the class body in `fixtures.ts` showed method statements at class scope. `helpers.ts` calls `api.ensureWorkspace(...)`, confirming the intended method contract.
- Fix: restored `async ensureWorkspace(name, slug): Promise<TestWorkspace>`, and now records both workspace id and slug for newly created or reused workspaces.

### AUD-088: Statica inbox archive action was not keyboard reachable

- Severity: Medium
- Confidence: High
- File path and lines: `services/statica/views/inbox/components/inbox-list-item.tsx`
- Status: Fixed.
- What the problem is: the archive affordance rendered as `<span role="button" tabIndex={-1}>` inside a row button. The element had keyboard handling, but keyboard users could not focus it; replacing it with a nested button would also have produced invalid nested interactive markup.
- Impact: keyboard and assistive-technology users could select inbox rows, but could not independently archive a row from the list affordance.
- Recommendation: use one keyboard-accessible row control and a real `type="button"` for the archive action, with event propagation stopped on archive.
- Suggested command: `/harden` — enforce interactive semantics during UI audits.
- How I found this: the Statica UI/views audit scan flagged `role="button"` and `tabIndex={-1}` patterns; manual review confirmed the archive control was unreachable by keyboard.
- Fix: converted the outer row from a native button into a focusable `div role="button"` with Enter/Space handling, and converted the archive affordance into a real button.

### AUD-089: Agent core proxy transport bypassed outbound and response-size boundaries

- Severity: High
- Confidence: High
- File path and lines: `src/agent_core/transport.rs`
- Status: Fixed.
- What the problem is: `ProxyTransport` accepted an arbitrary proxy URL, used the default reqwest redirect policy, and parsed the whole response body with `resp.json().await`.
- Impact: a reused proxy transport could follow redirects outside the intended endpoint and allocate/parse unbounded remote response bodies during agent execution.
- Recommendation: validate proxy URLs with the shared outbound policy, disable redirects, set a request timeout, and stream JSON responses through a fixed byte cap.
- Suggested command: `/harden` — keep outbound LLM/proxy edges on the same SSRF and body-size contract as other Company OS HTTP clients.
- How I found this: the first Rust core audit tranche scanned `agent_core` for HTTP clients and direct `json().await` reads after earlier AUD fixes had established the same risk pattern.
- Fix: `ProxyTransport` now validates the proxy URL, uses a no-redirect reqwest client with a timeout, rejects HTTP redirects, and parses response JSON via a 4 MiB capped stream.

### AUD-090: Agent attachment helper read symlinked or oversized files into memory

- Severity: Medium
- Confidence: High
- File path and lines: `src/agent_core/attachments.rs`
- Status: Fixed.
- What the problem is: the exported `Attachment::from_path` helper read the full target file with `tokio::fs::read` and cloned the bytes when extracting text, with no symlink, regular-file, or size guard.
- Impact: future AgentChat/file-surface reuse could accidentally turn this public helper into an arbitrary symlink-following local read or memory pressure path.
- Recommendation: reject symlinks and non-regular files, enforce a byte cap before and during reads, and avoid cloning attachment bytes for UTF-8 extraction.
- Suggested command: `/harden` — keep public file ingestion helpers bounded before wiring them into user-visible upload/review flows.
- How I found this: the same Rust core audit tranche scanned file helpers for unbounded `fs::read` and verified the helper is publicly re-exported from `src/lib.rs` even though it has no current direct call sites.
- Fix: `Attachment::from_path` now refuses symlinked/non-regular files, caps reads at 16 MiB, and derives text content from the existing byte buffer.

### AUD-091: Appliance uploads, skill zip installs, and PKCE token exchange used unbounded reads

- Severity: High
- Confidence: High
- File path and lines: `src/api/appliance.rs`
- Status: Fixed.
- What the problem is: appliance multipart uploads and `.skill` zip installs used `field.bytes().await`, zip extraction copied entries without per-file/total unpacked caps, and OAuth PKCE token exchange used `resp.text().await` against the configured token endpoint.
- Impact: authenticated operators could accidentally or maliciously drive memory/disk pressure through oversized multipart bodies, zip archives, zip-bomb-like unpacking, or oversized token endpoint responses; the PKCE exchange also lacked outbound URL validation and redirect blocking.
- Recommendation: stream multipart fields and HTTP responses through byte caps, constrain zip file counts and unpacked size, and put token endpoint POSTs behind the shared outbound URL policy with redirects disabled.
- Suggested command: `/harden` — appliance routes are operator-friendly but still need bounded ingestion and outbound contracts.
- How I found this: the API tranche scan flagged `field.bytes().await`, `resp.text().await`, and zip extraction in the same public appliance route file after reviewing the surrounding route/auth setup.
- Fix: added capped multipart readers for uploads and skill zips, capped PKCE token response reads at 256 KiB, validated OAuth URLs, disabled token endpoint redirects, and added zip file-count/per-file/total-unpacked limits.

### AUD-092: Core API accepted non-finite scores and read Honcho peer JSON without caps

- Severity: Medium
- Confidence: High
- File path and lines: `src/api/mod.rs`
- Status: Fixed.
- What the problem is: several public API paths normalized 0-1 scores with plain `clamp`, which still allowed non-finite values through, while Honcho peer listing/context endpoints read peer JSON with unbounded `read_to_string`/`UserRepresentation::load`.
- Impact: malformed numeric inputs could poison belief relevance, skill confidence, trust edges, council proposal routing, or Paperclip signal severity; oversized or symlinked peer JSON files could waste memory or expose unintended local content through the API.
- Recommendation: normalize public score-like inputs with finite checks, cap local JSON file reads, reject symlinks/non-regular files, and cap context budgets before packing.
- Suggested command: `/harden` — keep API state mutation and local JSON-backed memory views bounded and finite.
- How I found this: the full `src/api/mod.rs` audit scanned mutation endpoints, ranking paths, Honcho file reads, and route auth after the previous appliance-only pass intentionally left the large module pending.
- Fix: added `finite_unit_or`, capped Honcho peer JSON reads at 512 KiB, capped Honcho context budgets, and normalized belief/skill/trust/council/signal scores before storage or response generation.

### AUD-093: AutoContext frontier calls, persistence, and previews lacked bounded/Unicode-safe contracts

- Severity: High
- Confidence: High
- File path and lines: `src/autocontext/{agent_loop,distillation,harness,mod,storage,validation}.rs`
- Status: Fixed.
- What the problem is: AutoContext frontier LLM calls used redirect-following default HTTP clients and unbounded `json().await`; storage read full JSON files and exported training data without byte caps; preview snippets sliced UTF-8 strings by byte index; and ranking/validation accepted non-finite scores.
- Impact: autonomous learning runs could follow unexpected provider redirects, parse oversized remote/local JSON, write oversized training exports, panic on multibyte artifacts, or let non-finite scores distort playbook/hint ranking and validation.
- Recommendation: disable redirects, cap response/file/export sizes, preview strings by characters, and use finite score normalization plus total ordering for scoring paths.
- Suggested command: `/harden` — AutoContext is a self-improvement loop, so its storage and scoring boundaries must be boringly strict.
- How I found this: the autocontext tranche scan covered `reqwest`, `read_to_string`, `fs::write`, `partial_cmp`, `clamp`, and byte slicing across all six subsystem files, then manual review traced the reachable learning-loop paths.
- Fix: added capped frontier JSON reads, no-redirect frontier HTTP client, capped autocontext JSON/training persistence, Unicode-safe previews, finite score normalization, and deterministic total ordering for retrieval/pruning.

### AUD-094: Agent/conductor daemons used unbounded HTTP JSON reads and non-finite routing scores

- Severity: High
- Confidence: High
- File path and lines: `src/bin/agentd.rs`, `src/bin/conductord.rs`
- Status: Fixed.
- What the problem is: the daemon binaries built default redirect-following reqwest clients, parsed peer daemon responses with direct `json().await`, and routed bids/objectives with plain `clamp` / floating comparisons that allowed `NaN` or infinite values to distort selection.
- Impact: if these local services were pointed at a bad or compromised hypergraph/conductor endpoint, they could follow unexpected redirects, allocate/parse oversized JSON responses, or let non-finite scores affect bid selection, GRPO rewards, objectives, role-prompt optimization, and action weights.
- Recommendation: daemon-to-daemon HTTP clients should use timeouts, no redirects, capped streaming JSON readers, and finite score normalization before comparisons or persistence.
- Suggested command: `/harden` — keep autonomous execution services bounded even when they are primarily local.
- How I found this: the pending Rust daemon tranche scan flagged `reqwest::Client::new`, direct `.json().await`, `partial_cmp`, and score-like `clamp` usage in the `agentd` / `conductord` paths.
- Fix: added no-redirect 10-second daemon clients, 1 MiB capped JSON readers, finite score/objective/reward normalization, finite softmax handling, and deterministic `total_cmp` role optimizer ordering.

### AUD-095: Experiment CLI and benchmark reports accepted non-finite numeric values

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/batch_experiment.rs`, `src/bench/mod.rs`
- Status: Fixed.
- What the problem is: `batch_experiment` accepted `NaN`/`inf` numeric CLI flags into `BatchConfig`, while the benchmark harness reported `f64::INFINITY` ops/sec when a measured duration was zero and sorted benchmark scores with `partial_cmp`.
- Impact: experiment runs and generated benchmark JSON could contain non-finite values that break downstream analysis, make comparisons nondeterministic, or hide bad input in evaluation artifacts.
- Recommendation: reject non-finite CLI numeric inputs at parse time and keep benchmark report values/comparators finite and deterministic.
- Suggested command: `/harden` — keep eval and benchmark artifact generation machine-parseable.
- How I found this: the same tranche scan covered experiment/benchmark paths for non-finite `parse::<f64>()`, `INFINITY`, and `partial_cmp` patterns after the daemon fixes.
- Fix: added finite numeric parsers for experiment knobs, clamped unit-like values, returned finite ops/sec for zero-duration measurements, and sorted benchmark scores with finite `total_cmp`.

### AUD-096: A2A adapter used request-controlled filenames, unbounded logs, and unbounded subprocess output

- Severity: High
- Confidence: High
- File path and lines: `src/bin/hsm_a2a_adapter.rs`
- Status: Fixed.
- What the problem is: JSON-RPC `task_id`, `delegation_id`, and `artifact_id` values were interpolated into state filenames without a filename-segment contract; status updates rewrote an ever-growing JSONL file; capabilities JSON was read without a size/symlink guard; and Hermes subprocess stdout/stderr were collected through `Command::output()` without an output cap.
- Impact: a caller could write outside the intended adapter state subdirectories via path-like IDs, force repeated full-file status rewrites, feed an oversized capabilities file, or let a noisy subprocess exhaust memory while the adapter waits for completion.
- Recommendation: treat all agent/task/artifact IDs as filename segments, append logs instead of read-modify-write, cap state artifacts and config reads, and stream subprocess output through bounded readers.
- Suggested command: `/harden` — A2A/process sidecars need strict file and output contracts before becoming agent-execution infrastructure.
- How I found this: the next executable audit batch scanned the A2A adapter for filename construction, filesystem reads/writes, process spawning, and non-finite routing comparisons, then traced each JSON-RPC method.
- Fix: added safe ID segment validation, capped capabilities/artifact/status payloads, append-only status writes with symlink/regular-file checks, capped Hermes stdout/stderr stream readers, and finite `total_cmp` capability/peer routing.

### AUD-097: Autoreason and CC orchestration CLIs read task/context files without caps

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/hsm_autoreason.rs`, `src/bin/hsm_cc_orchestrate.rs`
- Status: Fixed.
- What the problem is: `--prompt-file`, `--jsonl`, `--task-file`, and `--context-file` inputs were loaded with direct `read_to_string`, with no regular-file, symlink, or byte-size guard.
- Impact: local eval/orchestration runs could accidentally ingest an oversized or symlinked file and waste memory before the LLM/harness path even starts.
- Recommendation: cap CLI-supplied text inputs by purpose and reject symlinks/non-regular files at the CLI boundary.
- Suggested command: `/harden` — even operator CLIs should keep eval and agent-orchestration inputs bounded.
- How I found this: the same executable audit batch scanned small CLI bins for `read_to_string` on user-provided paths after the larger A2A adapter fix.
- Fix: added capped text readers for autoreason prompt/JSONL files and CC task/context files.

### AUD-098: Credential imports and source redaction read unbounded secret files

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/hsm_creds.rs`
- Status: Fixed.
- What the problem is: `vault import`, `vault import-backup`, and `--redact-source` read the source file with direct `read_to_string`, without rejecting symlinks/non-regular files or capping size.
- Impact: credential import/redaction could accidentally follow an unintended local symlink or load a very large secret/source file into memory before vault validation.
- Recommendation: credential tooling should apply the same conservative file-ingestion boundary as document and agent evidence paths.
- Suggested command: `/harden` — credential tooling should be boringly strict about local file input.
- How I found this: the credential/daemon executable audit scanned for secret handling and direct file reads after the previous A2A sidecar hardening.
- Fix: added a 2 MiB capped text reader that rejects symlinks and non-regular files before import or source redaction.

### AUD-099: Local daemon API and CLI execution paths lacked bounded response/output contracts

- Severity: High
- Confidence: High
- File path and lines: `src/bin/hsm_daemon.rs`
- Status: Fixed.
- What the problem is: the Company OS daemon used a redirect-following reqwest client, parsed task-list JSON and error bodies without byte caps, and accumulated local CLI stdout/stderr without an output limit.
- Impact: a bad Company OS endpoint or overly noisy local agent CLI could make the daemon follow unintended redirects, allocate oversized API bodies, or grow memory while executing a task.
- Recommendation: daemon execution bridges should disable redirects, cap all API bodies, and enforce a bounded local process output budget.
- Suggested command: `/harden` — local execution infrastructure still needs production-grade resource boundaries.
- How I found this: the daemon audit traced polling, checkout, registration, state updates, and CLI streaming after the scan flagged `resp.json().await`, `resp.text().await`, and process spawning.
- Fix: disabled redirects on the daemon HTTP client, added 1 MiB capped API JSON/text readers, and enforced a 2 MiB combined CLI output cap with process kill on overflow.

### AUD-100: Meta-harness candidate loading and ranking allowed oversized configs and non-finite sort keys

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/hsm_meta_harness.rs`
- Status: Fixed.
- What the problem is: candidate config JSON was loaded without a file-size/symlink boundary, and leaderboard/Pareto ranking used `partial_cmp` on score fields.
- Impact: large or symlinked candidate files could waste memory, while `NaN` or infinite metrics could make optimizer rankings nondeterministic or hide bad candidate outputs in promotion evidence.
- Recommendation: cap candidate config reads and normalize score comparisons with finite total ordering before writing promotion artifacts.
- Suggested command: `/harden` — eval promotion machinery is evidence infrastructure and should stay deterministic.
- How I found this: the meta-harness audit scanned optimizer/promotion paths for config reads and floating-point ordering after the daemon/credential fixes.
- Fix: added a 2 MiB capped candidate config reader and finite `total_cmp` ordering for leaderboard and Pareto frontier exports.

### AUD-101: Eval and outer-loop ingestion paths trusted oversized files and API bodies

- Severity: High
- Confidence: High
- File path and lines: `src/bin/hsm_eval.rs`, `src/bin/hsm_hil_eval.rs`, `src/bin/hsm_longmemeval.rs`, `src/bin/hsm_longmemeval_agent_chat.rs`, `src/bin/hsm_native_eval.rs`, `src/bin/hsm_outer_loop.rs`, `src/bin/hsm_transcript_indexer.rs`, `src/eval/memory_graph_sqlite.rs`, `src/eval/run_store.rs`
- Status: Fixed.
- What the problem is: evaluation CLIs and their delegated storage helpers accepted benchmark specs, resume outputs, transcript adapter records, memory graph JSON, and run-index JSONL via direct `read_to_string` calls. The AgentChat eval clients also followed redirects and parsed Company OS API JSON through `resp.json().await` without a response-size contract.
- Impact: malformed or oversized local artifacts could waste memory during evidence generation, and a bad local Company OS endpoint could redirect or return unbounded bodies into eval runners. These tools sit on the TRL/evidence path, so reliability and bounded failure modes matter even when inputs are mostly operator-controlled.
- Recommendation: keep every eval artifact import symlink-safe and byte-capped, and make local API eval clients no-redirect with bounded JSON parsing.
- Suggested command: `/harden` — evidence-generation infrastructure should fail small and explainably.
- How I found this: continuing the executable eval audit after AUD-100, scans flagged direct `read_to_string` in eval CLIs plus delegated `memory_graph_sqlite::ingest_json_file` and `run_store::ingest_jsonl`, and `resp.json().await` in the AgentChat eval harnesses.
- Fix: added capped regular-file readers to the eval CLIs and delegated eval stores; disabled redirects on AgentChat eval HTTP clients; added 4 MiB capped response parsing for Company OS company-list and agent-chat responses.

### AUD-102: Small CLI tools had unsafe filename and Unicode boundary assumptions

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/hsm_inbox_draft.rs`, `src/bin/investigate.rs`, `src/bin/integration_test.rs`
- Status: Fixed.
- What the problem is: `hsm_inbox_draft` used the IMAP UID directly in `.eml` and draft output filenames, so a hostile or unusual UID containing path separators could escape the intended staging/drafts directory. `investigate list` truncated titles with byte slicing, which can panic on non-ASCII investigation names. `integration_test` unwrapped `SystemTime` conversion even though the standard API returns a fallible result.
- Impact: these are operator-facing tools, but they still sit in workflows that ingest external mail and user-created titles. Path-safe filenames and Unicode-safe display keep Company OS evidence/admin tools from failing in surprising ways.
- Recommendation: sanitize every external identifier before it becomes a filename, and truncate display strings by characters rather than bytes.
- Suggested command: `/harden` — small operator tools should share the same defensive I/O posture as the main runtime.
- How I found this: while continuing the pending executable audit after AUD-101, scans found output writes in `hsm_inbox_draft`, byte slicing in `investigate`, and an avoidable unwrap in `integration_test`; full reads of the small declared binaries found no other promoted issues.
- Fix: added ASCII allowlisted filename fragments for IMAP UID/subject output names, switched investigation list truncation to character iteration, and replaced the system-time unwrap with `unwrap_or_default()`.

### AUD-103: CASS semantic memory ranking and persistence trusted non-finite scores and raw SQL literals

- Severity: High
- Confidence: High
- File path and lines: `src/cass/mod.rs`, `src/cass/semantic_graph.rs`
- Status: Fixed.
- What the problem is: CASS search and graph traversal sorted floating-point scores with `partial_cmp(...).unwrap()`, so `NaN` or infinite similarity/edge weights could panic or destabilize rankings. CASS persistence also interpolated skill IDs, serialized embeddings, edge endpoints, and edge types directly into SQL strings sent through `RooDb::execute`.
- Impact: CASS is part of the Company OS memory/skill evidence story. Imported or distilled skills with unusual IDs or non-finite scores could break retrieval, corrupt evidence ranking, or inject SQL into CASS persistence.
- Recommendation: finite-filter all learned scores before ranking/persistence, use total ordering for floats, and avoid raw SQL interpolation for skill-controlled strings.
- Suggested command: `/harden` — learned memory systems need deterministic ranking and safe persistence boundaries.
- How I found this: while auditing the CASS pending slice, targeted scans flagged `partial_cmp(...).unwrap()` in search/graph paths and raw `INSERT INTO cass_*` formatting in persistence.
- Fix: filtered non-finite scores/weights, replaced float sorting with `total_cmp`, skipped non-finite persisted edges, added SQL string literal escaping for the current raw-`execute` RooDB path, and added a focused escaping regression test.

### AUD-104: Coder assistant sessions trusted path-shaped IDs and unbounded local context reads

- Severity: High
- Confidence: High
- File path and lines: `src/coder_assistant/session.rs`, `src/coder_assistant/agent_loop.rs`, `src/coder_assistant/renderer.rs`
- Status: Fixed.
- What the problem is: coder-assistant session IDs were used directly in `{session_id}.json` paths for save/load/delete, and loaded session payloads could replace the requested ID after parsing. Project context indexing also read matching files without a byte cap. Adjacent runtime code had avoidable panic edges when emitting the just-pushed user message or writing through a poisoned output mutex.
- Impact: path-shaped session IDs could escape the session directory or alias unexpected files, large source files could be loaded while summarizing project context, and avoidable panics reduce confidence in AgentChat/coder-assistant observability.
- Recommendation: validate file-backed identifiers before path construction, cap project summary reads, ensure loaded payload IDs match their filenames, and avoid panics in runtime message/output paths.
- Suggested command: `/harden` — coder-agent memory/session boundaries are user-facing evidence surfaces.
- How I found this: while auditing the smaller coder-assistant tranche, scans flagged session file reads/writes, `read_to_string` during project indexing, and avoidable `unwrap()` calls in agent-loop/renderer code. The 2,078-line `tools.rs` file remains pending for a dedicated pass.
- Fix: added session-id validation, capped regular-file reads for session JSON and project context summaries, rejected loaded session ID mismatches, removed the agent-loop last-message unwrap, handled poisoned output mutexes, and added regression tests for path-like IDs and payload mismatch.

### AUD-105: Communication messages could collide by timestamp and grow unbounded queues

- Severity: Medium
- Confidence: High
- File path and lines: `src/communication/protocol.rs`, `src/communication/gossip.rs`, `src/communication/swarm.rs`
- Status: Fixed.
- What the problem is: `MessageEnvelope::new` generated IDs from sender and seconds-resolution timestamp only, so multiple messages from the same sender in one second could share an ID and be dropped by gossip as duplicate rumors. Gossip and swarm outgoing queues also accepted unlimited enqueues, and swarm pheromone/dance inputs accepted non-finite values.
- Impact: fast AgentChat/swarm dispatch could silently lose work, and pathological message or field inputs could grow memory or poison field calculations.
- Recommendation: make message IDs collision-resistant, cap protocol queues, and reject non-finite stigmergic values.
- Suggested command: `/harden` — multi-agent coordination needs bounded queues and stable identity contracts.
- How I found this: while auditing the communication pending slice, the code was quiet for file/HTTP risks, so I traced message identity and queue lifecycle through `CommunicationHub`, `GossipProtocol`, and `SwarmCommunication`.
- Fix: added UUID entropy to message IDs, capped gossip/swarm queues at 10,000 entries with oldest-drop behavior, rejected non-finite pheromone strength and waggle-dance quality, and added focused regression tests for same-sender ID bursts and NaN pheromone deposits.

### AUD-106: Coder assistant tool executor trusted uncapped bodies, lexical paths, and byte slicing

- Severity: High
- Confidence: High
- File path and lines: `src/coder_assistant/tools.rs`
- Status: Fixed.
- What the problem is: the coder-assistant god-file executor handled MCP HTTP providers with the default redirect-following reqwest client and unbounded response bodies, file tools relied on lexical `starts_with` path checks, read/edit loaded full files before size checks, output truncation sliced UTF-8 strings by byte index, and bash timeout cancellation did not explicitly opt child processes into kill-on-drop behavior.
- Impact: AgentChat/coder-assistant runs could follow unexpected provider redirects, allocate on oversized provider/file responses, panic on multibyte output truncation, or let model-controlled paths escape the intended workspace boundary. This is a core Company OS trust surface because it is the bridge between the agent planner, workspace files, MCP/plugin providers, WASM tools, and audited tool evidence.
- Recommendation: centralize workspace path resolution through canonical relative paths, cap file and provider body reads before decoding, disable provider redirects, make truncation character-safe, and keep subprocess lifetime tied to the async task.
- Suggested command: `/harden` — the agent tool executor is the runtime boundary for safe workspace writes and evidence-bearing tool calls.
- How I found this: the dedicated `tools.rs` review followed the earlier AUD-104 note that this 2,000+ line file needed its own pass. Targeted scans found `reqwest::Client::new`, `response.text().await`, `tokio::fs::read_to_string`, byte-indexed string truncation, prefix-only path checks, and timeout-wrapped subprocess execution in the built-in and MCP provider paths.
- Fix: added a defaulted `max_read_bytes` policy, capped UTF-8 file reads with symlink/regular-file checks, replaced lexical path checks with relative-only canonical workspace resolution for read/write/edit/grep/ls/WASM module paths, disabled MCP redirects and capped MCP response bodies, made output truncation character-safe, set bash/sandbox child processes to `kill_on_drop(true)`, and added focused regression tests for path traversal, oversized reads, and Unicode truncation.

### AUD-107: Council routing could panic or over-read when scores/endpoints were malformed

- Severity: High
- Confidence: High
- File path and lines: `src/council/mode_switcher.rs`, `src/council/orchestrate.rs`, `src/council/trace_summarizer.rs`, `src/council/llm_deliberation.rs`
- Status: Fixed.
- What the problem is: council mode selection, orchestrated commander/subtask assignment, and trace summarization still sorted or selected on floating-point scores with `partial_cmp(...).unwrap()`, so `NaN` or infinite values from imported traces, social memory, learned mode history, or agent expertise could panic the decision path. The mode switcher also allocated four history buckets for five modes, so recording a Ralph outcome could index out of bounds. In LLM deliberation, Ollama tag/generate calls used redirect-following clients plus direct `.json()` / `.text()` body reads.
- Impact: Company OS council decisions are part of the governance and human-in-the-loop story. Malformed learned scores could crash mode routing or evidence summarization, while a misconfigured LLM endpoint could follow redirects or allocate on oversized provider responses during council review.
- Recommendation: sanitize learned/model-derived scores before ordering, make five-mode history accounting explicit, disable redirects for LLM deliberation calls, validate endpoint scheme, and cap provider response bodies before decoding.
- Suggested command: `/harden` — governance/routing code needs deterministic behavior under malformed memory and provider inputs.
- How I found this: continuing the pending audit after the coder-assistant god-file pass, targeted scans over the next core/council slice flagged `partial_cmp(...).unwrap()` in mode routing/orchestration/trace summarization and direct provider response reads in LLM deliberation. Tracing `CouncilMode::Ralph` through the history updater exposed the four-bucket/five-mode mismatch.
- Fix: replaced council float ordering with finite-normalized `total_cmp`, made Ralph outcome history update a five-bucket path, sanitized trace confidence/reliability scores, added no-redirect capped-body HTTP handling for LLM deliberation tag/generate calls, rejected non-http endpoint schemes, and added focused regressions for Ralph history, NaN commander selection, NaN trace confidence, and non-http LLM URLs.

### AUD-108: Conductor and council execution paths trusted oversized local state and non-finite scores

- Severity: High
- Confidence: High
- File path and lines: `src/conductor.rs`, `src/consensus.rs`, `src/council/debate.rs`, `src/council/ralph.rs`, `src/council/simple.rs`
- Status: Fixed.
- What the problem is: the conductor reward-report JSONL loader used unbounded `read_line`, Ralph prompt builders inserted full local state files into prompts, and the consensus/debate/simple council paths trusted non-finite bids, trust scores, confidences, participation weights, Bayesian priors, and correlation history. A malformed reward line or Ralph state file could allocate too much memory/context, while `NaN`/infinite values could poison utility scores, correlation averages, guardian checks, and visible council decisions.
- Impact: These files sit on the Company OS execution and governance path. Bad local state or federated/learned numeric values could make agentchat runs harder to diagnose, produce non-actionable decisions, or silently spread invalid scores through the ledger and evidence surfaces.
- Recommendation: cap local execution-state reads before decoding/inserting into prompts, clamp or neutralize malformed numeric inputs at aggregation boundaries, and add focused regressions around every non-finite/oversized input class.
- Suggested command: `/harden` — this is defensive runtime hardening for the agent execution/governance loop.
- How I found this: continuing the pending audit after AUD-107, targeted scans over `src/conductor.rs`, `src/consensus.rs`, and the remaining council modules found `read_line`, raw Ralph `read_to_string`, and repeated floating-point aggregation/comparison sites fed by learned, remote, or model-derived values.
- Fix: capped conductor reward-report lines at 1 MiB and skips oversized lines while advancing the offset, capped Ralph prompt state reads at 1 MiB with a truncation marker, added finite/default helpers to consensus Bayesian priors, bid aggregation, cross-system votes/bids, correlation history, respec, verdict application, and guardian checks, and sanitized simple/debate council voting weights/confidences.

### AUD-109: Credential and governance utilities trusted ambient file modes and malformed scores

- Severity: High
- Confidence: High
- File path and lines: `src/creds/vault.rs`, `src/ouroboros_compat/phase3_council_bridge.rs`, `src/ouroboros_compat/phase4_evidence_contract.rs`, `src/ouroboros_compat/phase5_ops_memory.rs`, `src/disk_backed_vector_index.rs`
- Status: Fixed.
- What the problem is: the encrypted credential vault created its SQLite DB and new vault directory through default OS umask behavior instead of forcing private modes, the Ouroboros approval/evidence/SLO gates accepted `NaN`/infinite operator or evidence scores into threshold checks, and the disk-backed vector index sorted similarities with `partial_cmp(...).unwrap()` while accepting non-finite embeddings.
- Impact: Credentials could be stored with weaker-than-intended local filesystem permissions on permissive environments, malformed governance scores could make evidence/SLO checks pass or behave inconsistently, and malformed vectors could panic a retrieval path used by local memory/indexing flows.
- Recommendation: enforce private permissions at credential-vault creation, treat non-finite governance/evidence/SLO scores as invalid/failing, and reject non-finite vectors before normalization/search.
- Suggested command: `/harden` — this closes defensive boundaries around credentials, governance gates, and vector ranking.
- How I found this: continuing the pending audit from 511 files, targeted scans over the next small executable/credential/index slice flagged credential vault creation without explicit permissions, Ouroboros CLI scores flowing into shared threshold modules, and `partial_cmp(...).unwrap()` in `disk_backed_vector_index`.
- Fix: set new vault DB files to `0600` and newly created vault directories to `0700` on Unix, made Ouroboros approval/evidence/SLO checks fail closed on non-finite values, repaired the phase3 council bridge test so assertions execute, and made disk-backed vector insert/search reject non-finite inputs with `total_cmp` sorting.

### AUD-110: Autonomous-team and experiment feedback state trusted path-shaped IDs, oversized JSON, and malformed scores

- Severity: High
- Confidence: High
- File path and lines: `src/autonomous_team.rs`, `src/batch_runner.rs`
- Status: Fixed.
- What the problem is: autonomous-team local state readers loaded brand context, campaign, team-member, channel metrics, and activity JSON without a byte/symlink/regular-file contract; local connector publishing used `content.id` directly in filenames; learned quality/sentiment/routing scores could accept `NaN` or infinite values; and batch credit feedback loaded and wrote unbounded JSON biases without finite/clamp hygiene.
- Impact: operator/local evidence workflows could allocate on oversized state files, write content artifacts outside the intended connector directory when IDs contained path separators, or poison routing and experiment feedback with non-finite scores. These paths feed the Company OS agent persona, campaign, and batch-evaluation loops, so bad local state could make AgentChat behavior less explainable and harder to recover.
- Recommendation: cap all local JSON evidence/state reads, sanitize external IDs before filename construction, and clamp or neutralize learned numeric feedback at every load/write/ranking boundary.
- Suggested command: `/harden` — local-state and learned-feedback boundaries need deterministic failure modes.
- How I found this: continuing the pending audit from 506 files, targeted scans over `src/autonomous_team.rs` and `src/batch_runner.rs` found direct local JSON reads, filename construction from content IDs, zero-conversion `INFINITY`, `partial_cmp` ranking, and unvalidated credit-feedback bias loading.
- Fix: added capped regular-file JSON readers for autonomous-team state and credit feedback, sanitized local connector content filenames, converted zero-conversion CAC to finite `0.0`, normalized non-finite quality/sentiment/routing inputs, switched engagement/routing ordering to finite `total_cmp`, clamped loaded/written credit feedback biases, and added focused regressions for path-shaped IDs, oversized state, and non-finite learned values.

### AUD-111: Hypergraph daemon trusted proxy responses, local evidence files, and malformed learned scores

- Severity: High
- Confidence: High
- File path and lines: `src/bin/hypergraphd.rs`
- Status: Fixed.
- What the problem is: the hypergraph daemon used redirect-following HTTP clients for proxy/startup calls, parsed proxy JSON/binary responses without a response-size cap, loaded local state and visual JSON/files without a regular-file/byte cap, sliced prompt text by raw byte offsets, sorted learned skill scores through partial floating-point comparisons, and parsed a constant content-type header with `unwrap()`.
- Impact: malformed local evidence or upstream responses could allocate excessive memory, leak requests across redirects, panic on UTF-8 boundaries, or let non-finite learned scores affect visible skill ranking. This daemon is an operator-facing knowledge/visualization path, so these failures would make Company OS evidence review less reliable and harder to diagnose.
- Recommendation: use no-redirect timeout clients at trust boundaries, cap all proxy/local body reads before parsing, truncate prompt snippets on character boundaries, neutralize non-finite learned scores, and avoid panic-prone header construction.
- Suggested command: `/harden` — this is defensive hardening for an operator-visible daemon and evidence proxy.
- How I found this: continuing the pending audit from 504 files, targeted scans over `src/bin/hypergraphd.rs` found `reqwest::Client::new`, direct `.json()`/`.bytes()` response handling, direct local state reads, raw `[..2048]` string slicing, `partial_cmp(...).unwrap_or(...)`, and a header parse `unwrap()`.
- Fix: added explicit byte ceilings for world/local/visual/proxy reads, introduced no-redirect HTTP clients, capped response streaming before JSON/image parsing, constrained local reads to regular files, made prompt truncation UTF-8 safe, normalized learned scores before sorting with `total_cmp`, and inserted response content-types only when header parsing succeeds.

### AUD-112: Personal-agent prediction and TUI paths could panic or leave the terminal in raw mode

- Severity: Medium
- Confidence: High
- File path and lines: `src/bin/personal_agent.rs`
- Status: Fixed.
- What the problem is: prediction summaries displayed branch text through byte-index slicing, which can panic on valid non-ASCII model output. The Codex-style TUI loop also used `?` inside the event/render loop before terminal cleanup, so a draw/input error could return while raw mode and the alternate screen were still active.
- Impact: international/customer-facing prediction text could crash the CLI, and a transient terminal error could leave the operator shell in a broken state. This is not a remote exploit path, but it directly affects Company OS operator reliability and confidence.
- Recommendation: truncate display text on character boundaries and always attempt terminal restoration before propagating loop errors.
- Suggested command: `/harden` — this closes CLI robustness gaps in the operator-facing personal agent.
- How I found this: the dedicated `src/bin/personal_agent.rs` audit scanned long CLI/TUI flows, process launch, prediction output formatting, and terminal lifecycle paths after the larger daemon checks.
- Fix: added `truncate_display_chars` with UTF-8 boundary tests, replaced both prediction byte slices with that helper, and wrapped the TUI loop so `disable_raw_mode` and `LeaveAlternateScreen` run before returning the loop result.

### AUD-113: DKS/dream learned-state paths could propagate non-finite scores and oversized advisor state

- Severity: High
- Confidence: High
- File path and lines: `src/dks/flux.rs`, `src/dks/mod.rs`, `src/dks/multifractal.rs`, `src/dks/population.rs`, `src/dks/replicator.rs`, `src/dks/selection.rs`, `src/dream/engine.rs`, `src/dream/survival.rs`, `src/dream_advisor.rs`
- Status: Fixed.
- What the problem is: DKS and dream consolidation code accepted non-finite learned/configured floats into replication, flux, persistence, multifractal analysis, selection sorting, dream pattern scoring, and advisor routing adjustments. `dream_advisor.json` was also loaded with an unbounded `read_to_string`, and dream insight injection sliced narratives by raw byte offsets.
- Impact: malformed persisted state, bad config, or model/feedback-derived values could poison Company OS memory routing, panic ranking paths, produce invalid DKS metrics, allocate too much memory from a local advisor file, or crash on non-ASCII customer/operator-facing pattern narratives.
- Recommendation: sanitize learned numeric values at ranking/aggregation boundaries, use `total_cmp` on finite-normalized scores, cap local advisor state reads, and truncate display text on character boundaries.
- Suggested command: `/harden` — this is defensive hardening for memory, routing, and learned execution behavior.
- How I found this: continuing the pending audit from 501 files, targeted scans over the DKS/dream batch found `partial_cmp(...).unwrap()`, raw finite math on learned scores, unbounded advisor JSON loading, and byte slicing in dream prompt injection.
- Fix: clamped or neutralized non-finite rates/scores/resources, replaced panic-prone float sorting with finite `total_cmp`, guarded multifractal partition math and zero box sizes, capped `dream_advisor.json` at 1 MiB regular files, sanitized advisor adjustments from campaign/crystallized patterns, and added UTF-8-safe dream narrative truncation.

### AUD-114: Meta-harness promotion scripts trusted unbounded local inputs and model-proposed edit paths

- Severity: High
- Confidence: High
- File path and lines: `scripts/meta-harness/company_os_promote_runtime_policy.py`, `scripts/meta-harness/company_os_promote_trace_router.py`, `scripts/meta-harness/company_os_task_overlay.py`, `scripts/meta-harness/company_os_training_dry_run.py`, `scripts/meta-harness/company_os_training_export.py`, `scripts/meta-harness/proposer.py`
- Status: Fixed.
- What the problem is: several promotion/training/overlay CLIs loaded user-selected JSON/text/JSONL files without byte ceilings, and `proposer.py` applied model-proposed edits by joining `mutation.target_file` to a harness directory without proving the resolved path remained inside that directory.
- Impact: malformed or accidentally huge local artifacts could exhaust memory during meta-harness promotion/training workflows, and a bad model proposal could write outside the intended harness directory when `--apply` is enabled. These scripts feed the Company OS eval-to-runtime path, so proposed-action boundaries must be conservative.
- Recommendation: cap local artifact reads by file type, reject non-regular files, and hash/path-anchor any model-proposed edit target to the intended root before writing.
- Suggested command: `/harden` — this closes local trust-boundary gaps in the eval/runtime promotion toolchain.
- How I found this: the script-batch audit scanned pending meta-harness Python/shell files for subprocess, network, credential, file-read/write, and mutation-application boundaries, then inspected the promotion, overlay, training, and proposer implementations around those hits.
- Fix: added capped readers for runtime-policy JSON, trace-router policy JSON, task-overlay text files, training shard JSON, and training-turn JSONL files; constrained proposer targets with `Path.resolve().relative_to(root)`; rejected oversized harness files; and wrote mutation outputs with explicit UTF-8 encoding.

### AUD-115: Trace-router and company-pack maintenance scripts trusted oversized exports and upstream symlinks

- Severity: High
- Confidence: High
- File path and lines: `scripts/trace-router/train_router.py`, `scripts/update_company_packs.py`
- Status: Fixed.
- What the problem is: `train_router.py` loaded trace-router exports with whole-file `read_text()` and no per-line cap, while `update_company_packs.py --fetch` copied upstream markdown files from cloned repos without rejecting symlinks, oversized files, or destinations that resolved outside the local pack root.
- Impact: an oversized trace export could exhaust memory during training, and a malicious or malformed upstream repo could make the pack fetcher read symlink targets or write outside the intended pack directory. These tools operate in local operator workflows, but they touch Company OS routing policy and generated company-pack content.
- Recommendation: stream JSONL with file/line byte ceilings, reject non-regular files, skip symlinks, cap copied markdown, and verify destination paths remain inside the pack root after resolution.
- Suggested command: `/harden` — this closes local toolchain trust boundaries around routing and pack maintenance.
- How I found this: the follow-up script tranche scan covered shell smoke scripts, telemetry tests, trace-router utilities, company-pack updaters, and verified-task smoke files, then inspected the `read_text`, `rm -rf`, `curl`, subprocess, and write paths manually.
- Fix: added trace-router export file/line byte caps, skipped symlinked upstream markdown, capped fetched markdown at 1 MiB, and added an explicit destination root guard before writing into a company pack.

### AUD-116: Legacy production compose exposed optional observability/model services too broadly

- Severity: Medium
- Confidence: High
- File path and lines: `infrastructure/docker/docker-compose.yml`
- Status: Fixed.
- What the problem is: the older production-oriented compose file published metrics, Ollama, and Grafana on all host interfaces, and Grafana defaulted to `admin` when `GRAFANA_PASSWORD` was missing.
- Impact: a self-hosted operator using this compose file could accidentally expose metrics/model/Grafana surfaces beyond localhost, and Grafana could start with a known default password. The current Company OS local compose already binds its database/API to loopback, so this finding is limited to the legacy infrastructure compose.
- Recommendation: bind optional observability/model ports to loopback unless an operator explicitly fronts them with a gateway, and fail fast when Grafana password is not configured.
- Suggested command: `/harden` — this is deployment surface hardening.
- How I found this: the static config/template tranche scan covered compose files, deployment TOML, eval packs, schemas, lock files, and business templates for secrets, broad binds, default credentials, and parse errors.
- Fix: changed metrics/Ollama/Grafana port mappings to `127.0.0.1` bindings and replaced the Grafana `admin` fallback with a required `GRAFANA_PASSWORD` environment variable.

### AUD-117: GEPA artifact optimization loader trusted unbounded artifact inputs and traversal-shaped skill refs

- Severity: High
- Confidence: High
- File path and lines: `skills/gepa-optimize-anything/scripts/artifact_io.py`, `skills/gepa-optimize-anything/tests/integration_test.py`
- Status: Fixed.
- What the problem is: the GEPA optimization artifact resolver loaded `file:`, `skill:`, `memory:`, and URL artifacts without byte ceilings. Skill references also accepted path-shaped slugs such as `../...`, and absolute `file:` references outside the repo could crash while building a relative display label.
- Impact: an operator or agent-triggered optimization run could exhaust memory on huge artifacts, fetch oversized memory/URL responses, or traverse outside the intended skill catalog lookup path. This affects Company OS skill/prompt optimization paths that may be invoked from AgentChat or local skill workflows.
- Recommendation: cap local and remote artifact reads, reject non-regular files, validate skill slugs before joining paths, and keep absolute file labels stable for operator-provided temp artifacts.
- Suggested command: `/harden` — this closes local artifact trust-boundary gaps in the optimization skill toolchain.
- How I found this: the 50-file skills/agent-tools tranche scan focused on `read_text`, `urlopen`, subprocess, shell, and artifact persistence paths. `artifact_io.py` was the confirmed issue because it sits on the executable GEPA path and combines local files, memory, URL, and skill catalog inputs.
- Fix: added configurable 2 MiB local/remote artifact caps, regular-file checks, traversal-safe skill slug validation, capped memory/URL response reads, stable absolute file labels, and regression tests for oversized file refs and traversal-shaped skill refs.

### AUD-118: Operator docs encouraged broad local service exposure and default observability credentials

- Severity: Medium
- Confidence: High
- File path and lines: `documentation/guides/DEPLOYMENT.md`, `documentation/integrations/HERMES_INTEGRATION_QUICKSTART.md`, `documentation/integrations/TELEGRAM_OLLAMA_EXAMPLE.md`, `docs/company-os/OPERATIONS.md`, `docs/company-os/nemotron-labs-diffusion-sglang-lane.md`
- Status: Fixed.
- What the problem is: several operator-facing docs showed local model/API/bridge services bound to all interfaces, or documented Grafana's `admin/admin` default without immediately requiring a replacement password. These are documentation bugs, but they are executable operator inputs because users copy/paste these commands into local or production environments.
- Impact: an operator could accidentally expose `hsm_console`, SGLang, Ollama, Hermes bridge, metrics, or Grafana beyond localhost. For model/agent APIs this can become unauthorized model execution; for Grafana/metrics it can leak operational state.
- Recommendation: default all local examples to loopback, and describe `0.0.0.0` only as an explicit production/private-network choice behind TLS/auth/firewall boundaries. Require non-default observability credentials.
- Suggested command: `/harden` — this is operator-surface hardening in docs that double as runbooks.
- How I found this: the docs/operator-input scan searched pending docs for `0.0.0.0`, default credentials, token examples, curl-pipe install commands, and service exposure language, then inspected the matching runbooks manually.
- Fix: changed copy/paste examples to loopback binds, added explicit private/authenticated-boundary notes for `0.0.0.0`, and replaced the Grafana default-login guidance with a requirement to set a unique `GRAFANA_PASSWORD`.

### AUD-119: Harbor tool-evidence fixture and hosted API quickstart had weak executable input contracts

- Severity: Medium
- Confidence: High
- File path and lines: `eval/harbor-tasks/hsm-tool-evidence-gate/environment/turn_summary.json`, `examples/python_quickstart.py`
- Status: Fixed.
- What the problem is: the Harbor tool-evidence fixture's `turn_summary.json` did not carry the explicit schema/tool list expected by the verifier and oracle task shape. The hosted API quickstart also accepted any `HSM_COMPANY_API_URL` and then sent the bearer token to derived endpoints without checking for HTTPS, localhost-only HTTP, or embedded credentials.
- Impact: the eval fixture could drift away from the Company OS tool-evidence contract, and a copied API smoke example could be pointed at an unsafe HTTP endpoint or credential-bearing URL by mistake. The quickstart is operator-run code, so its safety boundary matters even though the URL is environment-provided.
- Recommendation: keep Harbor fixtures self-describing and machine-parseable, and validate API base URLs before sending bearer tokens.
- Suggested command: `/harden` — this closes executable-example and eval-fixture trust-boundary gaps.
- How I found this: the tests/evals/examples audit parsed JSON/TOML fixtures, compiled Python validators, parsed shell verifiers, and ran a broad Rust test check. The JSON validator isolated the tool-evidence summary fixture, and the executable quickstart review found the missing URL guard on bearer-token requests.
- Fix: filled `turn_summary.json` with a schema-tagged positive tool-evidence fixture, and added `validate_base_url()` to require HTTPS or localhost HTTP while rejecting embedded credentials.

### AUD-120: Docs-site sync scripts trusted manifest paths before reading, writing, or deleting generated files

- Severity: Medium
- Confidence: High
- File path and lines: `docs-site/sync-docs.mjs`, `docs-site/scripts/copy-to-web-interface.mjs`
- Status: Fixed.
- What the problem is: docs-site sync joined manifest-provided `repoPath`, `publicFile`, and `slug` values directly into source and generated-output paths. The web-interface copy script also removed the target directory without proving the resolved target stayed under `web_interface`.
- Impact: a malformed or edited sync manifest could read outside the intended repo root, write generated LLM markdown outside `docs-site/public/llm`, create unexpected reference-page paths, or delete/copy outside the intended static docs target. This is a local operator/build path, but it runs automatically in docs-site predev/prebuild scripts.
- Recommendation: validate manifest paths as relative non-`..` paths, restrict slugs to URL-safe tokens, and assert resolved read/write/delete targets stay under their intended roots.
- Suggested command: `/harden` — this closes local build-script filesystem trust boundaries.
- How I found this: the final pending audit scanned remaining install/docs-site/package/remotion files for filesystem writes, deletes, shell execution, secrets, and broad-bind instructions. The sync script was the confirmed issue because it mixed manifest data with `fs.readFileSync`, `fs.writeFileSync`, and `fs.rmSync`-adjacent generated output behavior.
- Fix: added `safeRelativePath()` and `assertInside()` checks, validated reference slugs, constrained public LLM output paths, constrained site markdown copies, and guarded the web-interface copy target before `rmSync`.

### AUD-121: Ladybug email storage trusted folder/message IDs as filesystem path segments

- Severity: High
- Confidence: High
- File path and lines: `src/email/ladybug_storage.rs`, `src/email/memory.rs`
- Status: Fixed.
- What the problem is: email `folder` and `id` fields were joined directly into storage paths, and email search/stat/vacuum code read local JSON files with uncapped `read_to_string`. In-memory email search also used `partial_cmp(...).unwrap()` on similarity scores.
- Impact: path-shaped email metadata such as `../outside` could write or read outside the email store, and malformed oversized local email JSON could consume memory during search, stats, or vacuum. Non-finite vector scores could panic email semantic search if future embedding code ever emits bad floats.
- Recommendation: treat email IDs and folders as path segments with strict validation, cap local JSON reads, and use total ordering for vector score sorting.
- Suggested command: `/harden` — this closes filesystem and learned-score robustness gaps in email memory/storage.
- How I found this: the final Rust pending audit scanned the email modules for joins, reads, removals, and float sorting. `src/email/ladybug_storage.rs` was the confirmed boundary because it stores user/email-derived metadata under local paths and later scans that directory recursively.
- Fix: added path-segment validation for email IDs/folders, centralized email path construction, capped JSON reads at 2 MiB, replaced repeated uncapped reads with the capped helper, and changed email memory sorting to `total_cmp`. Added regression tests for path-shaped folder and email ID rejection.

## Verification Log

- 2026-06-15: Ran the fresh live Company OS release smoke after the full audit. First sandboxed attempt failed because Postgres was unreachable and the sandbox could not access the Colima/Docker socket for `pgvector/pgvector:pg16`; reran with elevated local permissions. The live stack reached Postgres, built and started `hsm_console`, started Next on `127.0.0.1:3050`, selected OpenRouter `openai/gpt-oss-120b:free`, and passed `bash scripts/company-os-harness.sh smoke`. Smoke evidence: `/tmp/hsm-company-os-new-operator-smoke.json`, `run_id=5a9c64c8-f176-4e34-a863-adad06395685`, `task_id=900f589b-3a13-4a17-9f8c-c1eef9ac0c41`, `company_id=2d7afb33-a940-4cc4-a4f7-7db8e64efaab`, `outcome=verified_worker_completion`, `worker_evidence=true`, `finalized=true`, `execution_verified=true`, artifact grade score `1.0`, and 59 persisted evidence items. The run still used max-turn recovery for the final artifact, so repeated model-authored finalization quality remains a product-improvement target even though the verified worker completion gate passed. Sidecar status was also captured with `node scripts/company-os-persona-sidecar-dependencies.mjs`: `br`, `bd`, `bv`, `cm`, and `cass` ready; `asupersync` linked with the stable owned-region executor default and prior nightly `asupersync-runtime` compile proof.
- 2026-06-15: Completed the final 83-pending audit tranche and brought the ledger to zero pending. Reviewed and marked done the remaining Rust files (`src/console/mod.rs`, `src/database.rs`, `src/delegation.rs`, DSPy/email/embed/eval/experiment/main/mirofish/persistence slices), remaining Company Console god files (`WorkspaceRightRail`, `agent-chat-server`, `agent-chat-stream-server`, globals/page), package locks, docs-site/install/knowledge/native/remotion/web-interface files, and Node/TS service lockfiles. Confirmed and fixed AUD-120 and AUD-121. Verification: `cargo fmt -- src/email/ladybug_storage.rs src/email/memory.rs` passed; `bash scripts/cargo-reliable.sh test --lib email` passed 4/4 filtered tests; `bash scripts/cargo-reliable.sh check --lib` passed; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 21/21; `node --check docs-site/sync-docs.mjs && node --check docs-site/scripts/copy-to-web-interface.mjs` passed; `bash -n install.sh` passed; package-lock/sync-manifest JSON parse checks passed for the remaining lock/manifest files; `git diff --check` passed. Remotion TypeScript verification was limited because `web/remotion-company-console-ad/node_modules` is absent; package and lock JSON parsed, and source was inspected with targeted scans. New ledger count after this slice: 0 pending / 1944 done.
- 2026-06-15: Continued the 276-pending audit with the tests/evals/examples and docs-as-executable/operator-input tranches. Reviewed and marked done 193 files from `eval/harbor-tasks/README.md` through `tasks/worktree-management.md`; confirmed and fixed AUD-118 and AUD-119. Verification: `PYTHONPYCACHEPREFIX=/private/tmp/hsm-audit-pycache python3 -m py_compile examples/python_quickstart.py eval/harbor-tasks/hsm-tool-evidence-gate/tests/test_outputs.py eval/harbor-tasks/hsm-verdict-gate/tests/test_outputs.py` passed; `bash -n eval/harbor-tasks/hsm-tool-evidence-gate/solution/solve.sh eval/harbor-tasks/hsm-tool-evidence-gate/tests/test.sh eval/harbor-tasks/hsm-verdict-gate/solution/solve.sh eval/harbor-tasks/hsm-verdict-gate/tests/test.sh` passed; JSON parse checks passed for Harbor/sample/HIL/example/A2A schema JSON files; `company-files/manifest.toml` parsed with the local `toml` module; `python_quickstart` URL guard smoke passed; `bash scripts/cargo-reliable.sh check --tests` passed; targeted scans covered live-secret patterns, default credentials, broad binds, destructive shell examples, eval fixtures, executable examples, Harbor tasks, Company OS runbooks, deployment docs, and A2A schemas. New ledger count after this slice: 83 pending / 1861 done.
- 2026-06-15: Continued the 326-pending audit with the skills/agent-tools tranche. Reviewed and marked done 50 files from `agent_tools/manim-video/SKILL.md` through `skills/skillopt-skillclaw/SKILL.md`; confirmed and fixed AUD-117. Verification: `PYTHONPYCACHEPREFIX=/private/tmp/hsm-audit-pycache python3 -m py_compile skills/gepa-optimize-anything/scripts/artifact_io.py skills/gepa-optimize-anything/scripts/persist_results.py skills/gepa-optimize-anything/scripts/run_local.py skills/gepa-optimize-anything/scripts/run_remote.py skills/gepa-optimize-anything/tests/integration_test.py agent_tools/scripts/kuramoto_protocol_eval.py agent_tools/scripts/kuramoto_structural_tune.py agent_tools/scripts/kuramoto_sweep_select.py agent_tools/scripts/plot_results.py` passed; `bash -n skills/gepa-optimize-anything/scripts/self_optimize.sh agent_tools/scripts/test_model.sh agent_tools/scripts/test_abliterated.sh` passed; `python3 skills/gepa-optimize-anything/tests/integration_test.py` passed 11/11 local tests, with Ollama-dependent optimization tests gracefully skipped because Ollama was not reachable; `node --check scripts/company-os-asupersync-runtime-check.mjs` passed. Targeted scans covered skill instructions, creative agent tools, Kuramoto analysis scripts, Ollama model smoke scripts, visual explainer templates, Company OS context/document skills, GEPA local/remote optimization paths, artifact persistence, and skill-selection reasoning docs. New ledger count after this slice: 276 pending / 1668 done.
- 2026-06-15: Continued the 422-pending audit with the static config/schema/template tranche. Reviewed and marked done 96 files from `Cargo.toml` through `templates/hsmii/skills/plan/SKILL.md`; confirmed and fixed AUD-116. Verification: JSON parse check passed for 25 config/schema/lock files; YAML parse check passed for 24 compose/eval/template files; `cargo metadata --no-deps --format-version 1` validated `Cargo.toml`; secret/broad-bind scan found only placeholders/dev defaults after the compose patch; `git diff --check` passed. Targeted scans covered runtime configs, Company OS harness docs, Postgres/Company OS compose, Fly/Railway deploy files, eval packs, JSON schemas, business starter templates, onboarding contracts, and HSMII example policies/skills. New ledger count after this slice: 326 pending / 1618 done.
- 2026-06-15: Continued the 439-pending audit with the second scripts tranche. Reviewed and marked done 17 files from `scripts/run_company_eval.sh` through `scripts/verify-extracted-harnesses.sh`; confirmed and fixed AUD-115. Verification: `PYTHONPYCACHEPREFIX=/private/tmp/hsm-audit-pycache python3 -m py_compile scripts/test_refiner_jsonl_pass.py scripts/trace-router/train_router.py scripts/update_company_packs.py` passed; `node --check scripts/security-endpoint-telemetry-contract.test.mjs && node --check scripts/verified-task-run-alpha-pack-smoke.mjs` passed; `bash -n ...` passed for the shell tranche; direct `update_company_packs.is_relative_to` smoke passed; `git diff --check` passed. Targeted scans covered eval locks, destructive smoke scripts, trace-router curl/train/activate paths, company-pack updater GitHub/clone/copy behavior, security telemetry tests, PDF/OCR smoke, and verified task-run evidence output. New ledger count after this slice: 422 pending / 1522 done.
- 2026-06-15: Continued the 486-pending audit with the meta-harness/promotion script tranche. Reviewed and marked done 47 files from `scripts/meta-harness/company_os_promote_runtime_policy.py` through `scripts/run-meta-harness-then-harbor-ollama.sh`; confirmed and fixed AUD-114. Verification: `PYTHONPYCACHEPREFIX=/private/tmp/hsm-audit-pycache python3 -m py_compile ...` passed for the pending Python tranche; `bash -n ...` passed for the pending shell tranche; direct proposer smoke `apply_mutation(target_file="../escape.txt")` refused the outside-root target; `git diff --check` passed. Targeted scans covered subprocess calls, OpenRouter/Ollama/Company OS network clients, bearer handling, shell env sourcing, Docker/Ollama launches, mutation application, JSON/JSONL/text artifact reads, SQL migration DDL, and patch scripts writing to operator-owned company pack directories. New ledger count after this slice: 439 pending / 1505 done.
- 2026-06-15: Continued the 501-pending audit with the DKS/dream learned-state batch. Reviewed and marked done `src/dks/flux.rs`, `src/dks/mod.rs`, `src/dks/multifractal.rs`, `src/dks/population.rs`, `src/dks/replicator.rs`, `src/dks/selection.rs`, `src/dks/stigmergic_entity.rs`, `src/dream/crystallize.rs`, `src/dream/deposit.rs`, `src/dream/engine.rs`, `src/dream/mod.rs`, `src/dream/motif.rs`, `src/dream/survival.rs`, `src/dream/trajectory.rs`, and `src/dream_advisor.rs`; confirmed and fixed AUD-113. Verification: `cargo fmt -- src/dks/flux.rs src/dks/replicator.rs src/dks/population.rs src/dks/selection.rs src/dks/multifractal.rs src/dks/mod.rs src/dream/engine.rs src/dream/survival.rs src/dream_advisor.rs` passed; `bash scripts/cargo-reliable.sh test --lib non_finite` passed 33/33 filtered tests; `bash scripts/cargo-reliable.sh test --lib oversized_advisor_state_loads_default` passed; `bash scripts/cargo-reliable.sh test --lib dks` passed 7/7; `bash scripts/cargo-reliable.sh test --lib dream` passed 62/62; `bash scripts/cargo-reliable.sh check --lib` passed. Targeted scans covered DKS flux/replication/selection/multifractal math, dream trajectory/motif/crystallization/deposition/survival/engine ranking, advisor load/save/ingest/query behavior, UTF-8 display truncation, and remaining unwraps limited to tests or locally-proven non-empty branches. New ledger count after this slice: 486 pending / 1458 done.
- 2026-06-15: Continued the 502-pending audit with the dedicated `src/bin/personal_agent.rs` pass. Reviewed and marked done the file; confirmed and fixed AUD-112. Verification: `cargo fmt -- src/bin/personal_agent.rs` passed; `bash scripts/cargo-reliable.sh test --bin personal_agent truncate_display_chars_keeps_utf8_boundaries` passed; `bash scripts/cargo-reliable.sh check --bin personal_agent` passed; `git diff --check` passed. Targeted scans covered embedded console/API binds, gateway tasks, cron/heartbeat tasks, `$EDITOR` launch, ingest delegation, prediction display formatting, slash-command approvals, and TUI terminal cleanup. New ledger count after this slice: 501 pending / 1443 done.
- 2026-06-15: Continued the 504-pending audit with `src/bin/hsm_golden.rs` and the dedicated `src/bin/hypergraphd.rs` daemon pass. Reviewed and marked done both files; confirmed and fixed AUD-111. Verification: `bash scripts/cargo-reliable.sh check --features lbug --bin hsm_golden` passed; `cargo fmt -- src/bin/hypergraphd.rs` passed; `bash scripts/cargo-reliable.sh test --bin hypergraphd truncate_chars_keeps_utf8_boundaries` passed; `bash scripts/cargo-reliable.sh test --bin hypergraphd finite_non_negative_neutralizes_bad_scores` passed; `bash scripts/cargo-reliable.sh test --bin hypergraphd capped_reader_rejects_oversized_local_files` passed; `bash scripts/cargo-reliable.sh check --bin hypergraphd` passed; `git diff --check` passed. Targeted scans covered proxy HTTP redirects/body caps, local state and visual evidence reads, UTF-8 prompt slicing, content-type panic paths, non-finite learned scores, and Cargo feature verification for the previously blocked golden binary. New ledger count after this slice: 502 pending / 1442 done.
- 2026-06-15: Continued the 506-pending audit with the autonomous-team and batch-runner local-state slice. Reviewed and marked done `src/autonomous_team.rs` and `src/batch_runner.rs`; confirmed and fixed AUD-110. Verification: `cargo fmt -- src/autonomous_team.rs src/batch_runner.rs` passed; `bash scripts/cargo-reliable.sh test --lib autonomous_team` passed 36/36; `bash scripts/cargo-reliable.sh test --lib credit_feedback` passed 3/3; `bash scripts/cargo-reliable.sh check --lib` passed; `git diff --check` passed. Targeted scans covered local JSON state reads, connector filename construction, campaign metrics, routing bids, timestamp unwraps, and credit-feedback load/write paths. New ledger count after this slice: 504 pending / 1440 done.
- 2026-06-15: Continued the 511-pending audit with a small executable/credential/index slice. Reviewed and marked done `src/bin/hsm_console.rs`, `src/bin/ouroboros_gate.rs`, `src/creds/vault.rs`, `src/cypher_parser.rs`, and `src/disk_backed_vector_index.rs`; confirmed and fixed AUD-109. Verification: `cargo fmt -- src/creds/vault.rs src/ouroboros_compat/phase3_council_bridge.rs src/ouroboros_compat/phase4_evidence_contract.rs src/ouroboros_compat/phase5_ops_memory.rs src/disk_backed_vector_index.rs src/bin/ouroboros_gate.rs src/bin/hsm_console.rs src/bin/hsm_golden.rs` passed; `bash scripts/cargo-reliable.sh test --lib init_creates_private_vault_file` passed; `bash scripts/cargo-reliable.sh test --lib approval_rejects_non_finite_scores` passed; `bash scripts/cargo-reliable.sh test --lib rejects_non_finite_coverage` passed; `bash scripts/cargo-reliable.sh test --lib evaluates_non_finite_slos_as_failures` passed; `bash scripts/cargo-reliable.sh test --lib requires_council_for_high_risk_actions` passed; `bash scripts/cargo-reliable.sh test --lib disk_backed_vector_index` passed 2/2; `bash scripts/cargo-reliable.sh test --lib rejects_non_finite_vectors_without_panicking` passed 3/3 filtered tests; `bash scripts/cargo-reliable.sh check --bin hsm_console` passed; `bash scripts/cargo-reliable.sh check --bin ouroboros_gate` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `git diff --check` passed. `src/bin/hsm_golden.rs` remains pending because `bash scripts/cargo-reliable.sh check --features lbug --bin hsm_golden` was interrupted after several minutes of feature-stack compilation without a final result. New ledger count after this slice: 506 pending / 1438 done.
- 2026-06-15: Continued the 517-pending audit with the conductor/consensus/remaining-council slice. Reviewed and marked done `src/conductor.rs`, `src/consensus.rs`, `src/council/debate.rs`, `src/council/mod.rs`, `src/council/ralph.rs`, and `src/council/simple.rs`; confirmed and fixed AUD-108. Verification: `cargo fmt -- src/conductor.rs src/consensus.rs src/council/ralph.rs src/council/simple.rs src/council/debate.rs` passed; `bash scripts/cargo-reliable.sh test --lib non_finite` passed 21/21 filtered tests; `bash scripts/cargo-reliable.sh test --lib prompt_state_file_read_is_capped` passed; `bash scripts/cargo-reliable.sh test --lib reward_report_loader_skips_oversized_lines` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `git diff --check` passed. New ledger count after this slice: 511 pending / 1433 done.
- 2026-06-15: Continued the 521-pending audit with the council routing/deliberation slice. Reviewed and marked done `src/council/llm_deliberation.rs`, `src/council/mode_switcher.rs`, `src/council/orchestrate.rs`, and `src/council/trace_summarizer.rs`; confirmed and fixed AUD-107. Verification: `cargo fmt -- src/council/mode_switcher.rs src/council/orchestrate.rs src/council/trace_summarizer.rs src/council/llm_deliberation.rs` passed; `bash scripts/cargo-reliable.sh test --lib ralph_outcome_history_does_not_panic_or_poison_scores` passed; `bash scripts/cargo-reliable.sh test --lib commander_selection_ignores_non_finite_expertise` passed; `bash scripts/cargo-reliable.sh test --lib non_finite_trace_confidence_does_not_panic` passed; `bash scripts/cargo-reliable.sh test --lib ollama_url_rejects_non_http_schemes` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `git diff --check` passed. Adjacent larger files `src/autonomous_team.rs`, `src/batch_runner.rs`, `src/conductor.rs`, `src/consensus.rs`, and the remaining council modules stay pending for their own full passes.
- 2026-06-15: Completed the dedicated `src/coder_assistant/tools.rs` god-file audit. Reviewed and marked done the full coder-assistant tool executor, including built-in read/write/edit/bash/grep/find/ls, MCP provider execution, WASM provider execution, policy enforcement, audit logging, endpoint allowlisting, secret redaction, and test fixtures. Confirmed and fixed AUD-106. Verification: `cargo fmt -- src/coder_assistant/tools.rs` passed; `bash scripts/cargo-reliable.sh test --lib blocks_workspace_path_traversal` passed; `bash scripts/cargo-reliable.sh test --lib capped_file_reads_reject_oversized_files` passed; `bash scripts/cargo-reliable.sh test --lib output_truncation_is_utf8_safe` passed; `bash scripts/cargo-reliable.sh test --lib executes_wasm_provider_tools_in_capability_wasm_mode` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `git diff --check` passed. A broader `bash scripts/cargo-reliable.sh test --lib coder_assistant::tools` run passed 7/8 tests and only failed the pre-existing local MCP HTTP test because this sandbox denied binding a loopback listener (`Operation not permitted`), not because of a code assertion failure.
- 2026-06-15: Continued the 527-pending audit with the communication module. Reviewed and marked done `src/communication/gossip.rs`, `src/communication/message.rs`, `src/communication/mod.rs`, `src/communication/protocol.rs`, and `src/communication/swarm.rs`. Confirmed and fixed AUD-105. Verification: `cargo fmt -- src/communication/gossip.rs src/communication/message.rs src/communication/mod.rs src/communication/protocol.rs src/communication/swarm.rs` passed; `bash scripts/cargo-reliable.sh check --lib` passed after `cargo clean` freed generated build artifacts; `bash scripts/cargo-reliable.sh test --lib message_ids_are_unique_for_same_sender_burst` passed; `bash scripts/cargo-reliable.sh test --lib ignores_non_finite_pheromone_strength` passed; `git diff --check` passed. Note: `cargo clean` removed 103.5 GiB of generated Cargo artifacts after verification was blocked by `No space left on device`; no source files were deleted. Targeted scans covered message IDs, gossip rumor queues, swarm queues, TTL/expiry behavior, finite field inputs, broadcast/receive limits, and message metadata.
- 2026-06-15: Continued the 535-pending audit with the smaller coder-assistant and columnar-engine slice. Reviewed and marked done `src/coder_assistant/agent_loop.rs`, `src/coder_assistant/mod.rs`, `src/coder_assistant/plugin_lifecycle.rs`, `src/coder_assistant/renderer.rs`, `src/coder_assistant/schemas.rs`, `src/coder_assistant/session.rs`, `src/coder_assistant/streaming.rs`, and `src/columnar_engine.rs`; left `src/coder_assistant/tools.rs` pending for a dedicated full pass. Confirmed and fixed AUD-104. Verification: `cargo fmt -- src/coder_assistant/agent_loop.rs src/coder_assistant/mod.rs src/coder_assistant/plugin_lifecycle.rs src/coder_assistant/renderer.rs src/coder_assistant/schemas.rs src/coder_assistant/session.rs src/coder_assistant/streaming.rs src/columnar_engine.rs` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `bash scripts/cargo-reliable.sh test --lib session_` passed (4 filtered tests including the two new coder-assistant session regressions); `git diff --check` passed. Targeted scans covered session file path construction, session load/save/delete, project-context indexing reads, plugin manifest state/report writes, MCP endpoint validation, agent-loop message emission, renderer mutex behavior, streaming tests, schema registry tests, and columnar projection scans.
- 2026-06-15: Continued the 540-pending audit with the CASS semantic-memory slice. Reviewed and marked done `src/cass/context.rs`, `src/cass/embedding.rs`, `src/cass/mod.rs`, `src/cass/semantic_graph.rs`, and `src/clean.rs`. Confirmed and fixed AUD-103. Verification: `cargo fmt -- src/cass/context.rs src/cass/embedding.rs src/cass/mod.rs src/cass/semantic_graph.rs src/clean.rs` passed; `bash scripts/cargo-reliable.sh check --lib` passed; `bash scripts/cargo-reliable.sh test --lib sql_string_literal_escapes_quotes_and_backslashes` passed; `git diff --check` passed. A broader `bash scripts/cargo-reliable.sh test sql_string_literal_escapes_quotes_and_backslashes` attempt failed during binary linking with `ld: write() failed, errno=28`, so the successful narrower `--lib` test is the verification evidence. Targeted scans covered CASS similarity math, score ranking, semantic graph traversal, CASS SQL persistence, context scoring, embedding normalization, and model-response cleaning stubs.
- 2026-06-15: Continued the 547-pending audit with small declared executable tools. Reviewed and marked done `src/bin/hsm_inbox_draft.rs`, `src/bin/integrated_agent.rs`, `src/bin/integration_test.rs`, `src/bin/investigate.rs`, `src/bin/kb_builder.rs`, `src/bin/teamd.rs`, and `src/bin/tui_codex_demo.rs`. Confirmed and fixed AUD-102. Verification: `cargo fmt -- src/bin/hsm_inbox_draft.rs src/bin/integrated_agent.rs src/bin/integration_test.rs src/bin/investigate.rs src/bin/kb_builder.rs src/bin/teamd.rs src/bin/tui_codex_demo.rs` passed; `bash scripts/cargo-reliable.sh check --bin hsm_inbox_draft --bin integrated_agent --bin integration_test --bin investigate --bin kb_builder --bin teamd --bin tui_codex_demo` passed; `git diff --check` passed. Targeted scans covered external email filename writes, investigation title display/export paths, integration-test unwraps, fixed-path KB writes, Team API auth/CORS setup, integrated-agent command wrappers, and TUI raw-mode restoration. `src/bin/hypergraphd.rs`, `src/bin/ouroboros_gate.rs`, and `src/bin/personal_agent.rs` remain pending for dedicated passes; `hypergraphd` and `personal_agent` are large, and `ouroboros_gate` is not declared as a main Cargo bin target.
- 2026-06-15: Continued the 556-pending audit with eval, HiL, LongMemEval, outer-loop, transcript-index, memory-graph, and run-store evidence paths. Reviewed and marked done `src/bin/hsm_eval.rs`, `src/bin/hsm_hil_eval.rs`, `src/bin/hsm_longmemeval.rs`, `src/bin/hsm_longmemeval_agent_chat.rs`, `src/bin/hsm_native_eval.rs`, `src/bin/hsm_outer_loop.rs`, `src/bin/hsm_transcript_indexer.rs`, `src/eval/memory_graph_sqlite.rs`, and `src/eval/run_store.rs`. Confirmed and fixed AUD-101. Verification: `cargo fmt -- src/bin/hsm_eval.rs src/bin/hsm_hil_eval.rs src/bin/hsm_longmemeval.rs src/bin/hsm_longmemeval_agent_chat.rs src/bin/hsm_native_eval.rs src/bin/hsm_outer_loop.rs src/bin/hsm_transcript_indexer.rs src/eval/memory_graph_sqlite.rs src/eval/run_store.rs` passed; `bash scripts/cargo-reliable.sh check --bin hsm-eval --bin hsm-hil-eval --bin hsm-longmemeval --bin hsm-longmemeval-agent-chat --bin hsm-native-eval --bin hsm_outer_loop --bin hsm-transcript-indexer` passed; `git diff --check` passed. Targeted scans covered eval config reads, LongMemEval input/resume reads, HiL task reads, AgentChat eval API bodies/redirects, outer-loop external specs and run index display, transcript adapter JSON ingestion, memory graph JSON import, and run-store JSONL ingestion. `src/bin/hsm_golden.rs` remains pending because the prior feature check failed with `No space left on device` while building native `lbug` dependencies.
- 2026-06-15: Continued the 563-pending audit with credential/daemon/meta and adjacent small infrastructure binaries. Reviewed and marked done `src/bin/hsm_creds.rs`, `src/bin/hsm_daemon.rs`, `src/bin/hsm_diagnostic.rs`, `src/bin/hsm_gepa.rs`, `src/bin/hsm_meta_harness.rs`, `src/bin/hsm_skills.rs`, and `src/bin/hsm_trace2skill.rs`. Confirmed and fixed AUD-098 through AUD-100. Verification: `cargo fmt -- src/bin/hsm_creds.rs src/bin/hsm_daemon.rs src/bin/hsm_meta_harness.rs` passed; `bash scripts/cargo-reliable.sh check --bin hsm_creds --bin hsm_daemon --bin hsm_meta_harness` passed; `bash scripts/cargo-reliable.sh check --bin hsm_gepa --bin hsm_skills --bin hsm_trace2skill --bin hsm_diagnostic` passed; `git diff --check` passed. Targeted scans covered credential import/redaction, daemon API body parsing, daemon CLI execution output, meta-harness config loads/ranking, diagnostic environment redaction, skill catalog display, GEPA bundle paths, and Trace2Skill CLI wrappers. `src/bin/hsm_golden.rs` remains pending: source was read, but `bash scripts/cargo-reliable.sh check --features lbug --bin hsm_golden` required fetching/building native `lbug` dependencies and then failed with `No space left on device` in `target/debug`, so feature verification is not strong enough to mark it done.
- 2026-06-15: Continued the 571-pending audit with the next executable batch. Reviewed and marked done `src/bin/hsm_a2a_adapter.rs`, `src/bin/hsm_api.rs`, `src/bin/hsm_archviz.rs`, `src/bin/hsm_autoreason.rs`, `src/bin/hsm_bench.rs`, `src/bin/hsm_business_pack.rs`, `src/bin/hsm_cc_orchestrate.rs`, and `src/bin/hsm_council_demo.rs`. Confirmed and fixed AUD-096 and AUD-097. Verification: `cargo fmt -- src/bin/hsm_a2a_adapter.rs src/bin/hsm_autoreason.rs src/bin/hsm_cc_orchestrate.rs` passed; `bash scripts/cargo-reliable.sh check --bin hsm_a2a_adapter --bin hsm-api --bin hsm_archviz --bin hsm-autoreason --bin hsm-bench --bin hsm-business-pack --bin hsm_cc_orchestrate --bin hsm-council-demo` passed; `git diff --check` passed. Targeted scans covered request-controlled filenames, state artifact writes, status JSONL append behavior, capabilities file reads, subprocess output collection, direct user-file `read_to_string`, `partial_cmp`, server bind/CORS defaults, and demo/live LLM-only code paths.
- 2026-06-15: Continued the 577-pending audit with the Rust daemon/benchmark tranche. Reviewed and marked done `src/bench/mod.rs`, `src/bg_event.rs`, `src/bin/agentd.rs`, `src/bin/batch_experiment.rs`, `src/bin/conductord.rs`, and `src/bin/deep_test.rs`. Confirmed and fixed AUD-094 and AUD-095. Verification: `cargo fmt -- src/bench/mod.rs src/bin/agentd.rs src/bin/batch_experiment.rs src/bin/conductord.rs` passed; `bash scripts/cargo-reliable.sh check --bins` passed; `git diff --check` passed; targeted scans found no remaining `Client::new`, direct `.json::<...>`, `partial_cmp`, or `INFINITY` hits in the reviewed daemon/experiment/benchmark files. `conductord` mutation auth was reviewed but not promoted in this pass because the default bind is loopback and a non-loopback auth contract needs a separate compatibility decision.
- 2026-06-15: Continued the 584-pending audit with `src/api/mod.rs` and the full `src/autocontext/**` tranche. Reviewed and marked done `src/api/mod.rs` and `src/autocontext/{agent_loop,distillation,harness,mod,storage,validation}.rs`. Confirmed and fixed AUD-092 and AUD-093. Verification: `cargo fmt -- src/api/mod.rs src/autocontext/mod.rs src/autocontext/agent_loop.rs src/autocontext/harness.rs src/autocontext/distillation.rs src/autocontext/storage.rs src/autocontext/validation.rs` passed; `bash scripts/cargo-reliable.sh test autocontext` passed with 31 relevant tests; `bash scripts/cargo-reliable.sh check --lib` passed. Targeted scans covered route auth, mutation endpoints, non-finite score ingestion, Honcho peer JSON reads, context budget caps, frontier HTTP redirects/body caps, autocontext persistence reads/writes, Unicode-unsafe string slicing, and `partial_cmp` scoring paths.
- 2026-06-15: Continued the 589-pending audit with the next API/analysis tranche. Reviewed and marked done `src/analysis.rs`, `src/api/appliance.rs`, `src/api/llm_stream.rs`, `src/api/openai_v1.rs`, and `src/architecture_blueprint.rs`; left `src/api/mod.rs` pending because only the auth/router portions around this tranche were read. Confirmed and fixed AUD-091. Verification: `cargo fmt -- src/api/appliance.rs src/agent_core/attachments.rs src/agent_core/transport.rs` passed; `bash scripts/cargo-reliable.sh check --lib` passed; targeted scans covered multipart body accumulation, zip extraction bounds, OAuth token response reads, outbound URL/redirect policy, OpenAI passthrough auth, SSE serialization, blueprint file reads, and panic/unwrap hotspots.
- 2026-06-15: Continued the 600-pending audit with the first Rust core tranche. Reviewed and marked done `src/action.rs`, `src/agent.rs`, and `src/agent_core/{agent,attachments,checkpoint,context_cache,events,loop_core,mod,queue,transport}.rs`. Confirmed and fixed AUD-089 and AUD-090. Verification: `cargo fmt -- src/agent_core/attachments.rs src/agent_core/transport.rs` passed; `bash scripts/cargo-reliable.sh check --lib` passed after both fixes; targeted scans covered unbounded file reads, symlink-following attachment ingestion, direct `resp.json().await`, redirect-following reqwest clients, panic/unwrap hotspots, subprocess usage, and exported public API call sites. Note: `src/agent_core/attachments.rs` has no current direct call sites, but remains public API via `src/lib.rs`.
- 2026-06-15: Continued the pending audit to the 600-file target. Reviewed and marked done the remaining 307 `services/statica/**` pending files, all 20 `company-os-sdk/**` pending files, and the first 68 root/script pending files through `scripts/meta-harness/company_os_promote_delta.py`. Confirmed and fixed AUD-088 in the Statica inbox list item. Verification: `bash -n` passed for the audited shell scripts; `PYTHONPYCACHEPREFIX=/private/tmp/hsm-audit-pycache python3 -m py_compile ...` passed for the audited Python scripts; `node --check` passed for the audited MJS scripts/examples; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed. Targeted scans covered raw HTML injection, unsafe new-window navigation, role-button/tabindex a11y hazards, curl-pipe-shell docs/install risks, destructive `rm -rf` paths, and live-looking credential patterns.
- 2026-06-15: Tightened the Company OS AgentChat/workspace runtime contract after the audit pass: `agent-chat-runtime` now builds one normalized dependency summary for br/bd/beads, bv, cm/cass, and asupersync, while the runtime badge and beginner onboarding consume that shared summary instead of reparsing dependency internals. Beginner onboarding no longer leaks internal sidecar/lab language, and `/api/company/health` reads in the runtime snapshot are capped before JSON parsing. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 21/21; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed.
- 2026-06-15: Continued the AgentChat/workspace integration pass by bounding JSON reads in shared AgentChat runtime helpers. `agent-chat-server` now exposes `readJsonCapped`, and the stream server uses it for best-effort LLM-context/thread enrichment plus semantic routing responses, reducing another unstructured runtime edge. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 21/21; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed.
- 2026-06-15: Continued Statica core API/auth/storage audit. Reviewed and marked done 21 files covering the core API client/WebSocket wrapper, auth store/tests, platform storage/bootstrap files, logger, provider, query client, and core package manifest. Confirmed and fixed AUD-084. Verification: `git diff --check` passed; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git -C services/statica diff -- core/api/client.ts core/api/client.test.ts` confirms the nested Statica repo edits. Targeted `npm --prefix services/statica/core run test -- api/client.test.ts auth/store.test.ts` was attempted but blocked because the nested package has no local `vitest` binary installed in this checkout.
- 2026-06-15: Continued Statica core wrapper/type audit. Reviewed and marked done 41 additional files covering autopilot/chat/inbox/project/pin query and mutation wrappers, upload hook/config, core exports/configs, and all core type declarations. No new AUD was promoted; scans found only handled JSON parsing in chat draft storage and date sorting for already-string timestamps. Verification remains the same available local checks: `git diff --check` and `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed after the AUD-084 patch.
- 2026-06-15: Continued Statica core path/navigation/realtime audit. Reviewed and marked done 17 files covering centralized path builders/tests, reserved slugs, modal/navigation stores/tests, realtime provider/hooks/sync, and the shared WebSocket client already included in the API slice. Confirmed and fixed AUD-085. Verification: `git diff --check` passed; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git -C services/statica diff -- core/api/ws-client.ts` confirms the nested Statica repo socket hardening.
- 2026-06-15: Continued Statica core/issues/runtime/workspace/deployment/e2e audit. Reviewed and marked done 53 files covering issue query/mutation/stores/ws-updaters, runtime hooks/queries, workspace hooks/queries/mutations, dead-star helper/query files, Docker compose/entrypoint files, smaller e2e helpers/config, eslint config, package manifests, SDK stub, Playwright config, workspace catalog, and local scripts. Confirmed and fixed AUD-086 and AUD-087. Verification: `git diff --check` passed; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git -C services/statica diff -- core/runtimes/queries.ts e2e/e2e/fixtures.ts` confirms nested Statica repo edits. Full Statica-local typecheck/test remains blocked because `services/statica` / nested packages do not have installed local `node_modules` in this checkout.
- 2026-06-15: Continued Statica desktop audit. Reviewed and marked done 51 non-lockfile files under `services/statica/apps/desktop`, including Electron main/preload, daemon manager, CLI bootstrap, packaging scripts, renderer shell, desktop tab store, and desktop configs. Confirmed and fixed AUD-082 and AUD-083. Verification: `git diff --check` passed; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed before the Statica ledger update; targeted Statica scan now shows only the approved `openExternalSafely` wrapper, local `/health` JSON parsing, and the guarded `fetchAllowed` redirect call. `npm --prefix services/statica/apps/desktop run typecheck` was attempted but blocked by missing local `node_modules` / workspace dependencies (`electron-vite/node`, `@electron-toolkit/tsconfig`).
- 2026-06-15: Continued desktop/services execution-boundary audit. Reviewed and marked done 40 non-lockfile files across `web/company-console-desktop`, `services/agent-chat-harness`, `services/claude-harness`, `services/company-os-mcp-server`, and `services/executor`; package lockfiles remain pending for dependency-graph review. Confirmed and fixed AUD-080 and AUD-081. Verification: `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed; targeted scan found only gated `shell.openExternal` and capped raw-line helper hits. Service-local `npm run typecheck` commands were attempted but blocked because these service folders have no installed `node_modules` (`@types/node`, Electron, MCP SDK, and related package types missing in this checkout).
- 2026-06-15: Continued Company Console scripts/config/UI package audit. Reviewed and marked done Next/config/package files, Company Console test/dev scripts, and all non-lockfile files under `web/company-console/ui`; package lockfiles remain pending for dependency-graph review. Confirmed and fixed AUD-079. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed (21/21); `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` initially caught a missing local `checked_out_until` type and passed after the type fix; `git diff --check` passed; targeted scan found only post-hydration `Date.now()` calls under `web/company-console/ui/src`.
- 2026-06-15: Continued Company Console workspace route audit. Reviewed and marked done 28 files: agents index, marketplace, mission-control, models, my-work, notifications, workspace redirect, permissions, playbooks, promotion, eval-pack, eval-runs, quality dashboard, reflex, quality review, review redirect, routines, run detail, runs index, runtime, search, settings, snapshots, start, sync, trace, voice, and workflows. Confirmed and fixed AUD-078. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed (21/21); `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed.
- 2026-06-15: Continued Company Console workspace page audit. Reviewed and marked done 16 files: agent detail, approvals, architecture, automations, costs, council, credentials, dashboard, dead-star, dynamic-plans, gepa, graph, hire, intelligence, issues, and workspace layout. Confirmed and fixed AUD-076 and AUD-077. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed (21/21); `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` passed after AUD-001 and AUD-002 fixes.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` passed after AUD-003 fixes.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` passed after AUD-004 fix.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` initially caught the AUD-005 webhook URL type mismatch after patching.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` passed after AUD-005, AUD-006, and AUD-007 fixes.
- 2026-06-10: `bash scripts/cargo-reliable.sh check --lib` passed after AUD-008 fix.
- 2026-06-14: Continued pending audit on AgentChat/tool execution surfaces. `src/tools/mod.rs` and `src/tools/finalize_tool.rs` reviewed; `src/tools/company_os_tools.rs` and `src/personal/enhanced_agent.rs` remain pending for full-file audit, with focused review of the sidecar probe/finalize path.
- 2026-06-14: Continued pending audit batch over `document_parse`, `pdf_text`, `workspace_files`, `trigger_delivery`, `external_adapter`, `executor_bridge`, `rlm_repl`, runtime policy routes, `native_api`, `run_execution_events`, and two subprocess-spawning Next API routes. Confirmed pending count before this batch: 1,920; done count before this batch: 22.
- 2026-06-14: Secret-pattern scan over authored source found only placeholders/test fixtures (`sk-or-v1-...`, fake OpenAI/GitHub/AWS tokens) and no live-looking credential requiring immediate rotation.
- 2026-06-14: Active `package.json` script scan found only `services/statica/apps/desktop/package.json` using `postinstall: electron-builder install-app-deps`; no broad repo-level `curl | bash` install hook in active manifests. Documentation still contains `curl | bash` install examples for Statica, which should remain classified as docs/supply-chain review rather than active install behavior.
- 2026-06-14: `src/company_os/flat_intake.rs` is a new untracked source file from the flat-beads work and is not yet represented in the generated inventory; include it when regenerating the audit checklist.
- 2026-06-14: Continued the remaining-1,905 audit with a high-risk AgentChat/runtime/tool-policy batch. Reviewed and marked done 24 additional files: `agent_runs`, `agent_runtime`, `agents`, memory engine/retrieval/arbitration/summaries/hybrid, model gateway/API, execution controller/log, paperclip import/sync, rlm tools bridge, schema catalog, spend, trace router/store, worker lane, and tool harness/ops/secret scanner. Confirmed notable open issues as AUD-012 and AUD-013; `execution_controller.rs` duplicate-line concern from the handoff was not present in the live file.
- 2026-06-14: Continued the remaining-1,881 audit with a 20-file Company OS backend batch: `asupersync_region`, `blob_artifacts`, `board`, `bundle`, `canonical_promotion`, `colgrep_bridge`, `context_policy`, `context_repo`, `db_intelligence`, `eval_harness`, `eval_packs`, `hitl_scheduler`, `http_goals`, `http_governance`, `memory_jsonld`, `python_ffi`, `runtime_console`, `runtime_mesh`, `tool_catalog`, and `workspace_catalog`. Confirmed notable open issues as AUD-014 through AUD-017.
- 2026-06-14: Fixed all currently open AUD findings AUD-010 through AUD-017. Verification: `bash scripts/cargo-reliable.sh check --lib` passed; `npm --prefix web/company-console exec -- tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; targeted `rustfmt --edition 2021` passed on touched Rust files.
- 2026-06-14: Continued the remaining-1,861 audit with a 20-file Company OS governance/self-improvement batch: `agent_definitions`, `company_ralph`, `context_map_peek`, `context_map_promotion`, `cxo_insights`, `dead_star`, `dynamic_workflow`, `env_flags`, `gepa_service`, `identity`, `intelligence_operator`, `intelligence_signals`, `markdown_toc`, `onboarding_contracts`, `patch_registry`, `promotion_gates`, `promotion_registry`, `self_improvement`, `sentinel`, and `separate_verifier`. Confirmed notable open issues as AUD-018 and AUD-019.
- 2026-06-14: Continued the remaining-1,841 audit with a 20-file Company OS workflow/credential batch: `company_os/mod`, `snapshot_service`, `store_promotion`, `structured_runtime`, `tenant`, `trace2skill_bridge`, `trace_skill_promotion`, `traces`, `typed_combinator_controller`, `workflow_contract`, `workflow_state`, `context_manifest`, `credential_broker`, `credential_vault`, `credential_verifier`, `creds/broker`, `creds/mod`, `creds/scanner`, `creds/skill_gen`, and `creds/verifier`. Confirmed notable open issues as AUD-020 and AUD-021. Also checked `creds/skill_gen::write_skill`; it is path-sensitive in isolation, but the live `hsm_creds` skill-gen command uses caller-provided output path plus `generate()` rather than that helper, so no finding was promoted in this batch.
- 2026-06-14: Continued the remaining-1,821 audit with a 20-file Rust tools batch: `batch_tools`, `browser_use_tool`, `bundle`, `calculation_tools`, `connector_runtime`, `email_tools`, `firecrawl_tool`, `flags_tools`, `git_tools`, `integrated_executor`, `prediction_tool`, `registry`, `rlm_tool`, `schema_catalog_tools`, `scored_tool_router`, `skill_md_tools`, `subprocess_env`, `system_tools`, `text_tools`, and `web_search`. Confirmed notable open issues as AUD-022 through AUD-024. `company_os_tools.rs` intentionally remains pending for full-file audit because only selected runtime sidecar/finalize paths were reviewed in earlier passes.
- 2026-06-14: Fixed AUD-022 through AUD-024 and made LSP/DAP bridge tools real live process manager contracts for `start` / `status` / `stop` while keeping other LSP/DAP actions as typed request metadata. Verification: `cargo fmt -- src/tools/browser_use_tool.rs src/tools/firecrawl_tool.rs src/tools/email_tools.rs src/tools/git_tools.rs src/company_os/coding_primitives.rs src/tools/coding_primitives_tools.rs`; `node --test web/company-console/scripts/product-surface-contract.test.mjs`; `bash scripts/cargo-reliable.sh test coding_primitives`; `bash scripts/cargo-reliable.sh test test_register_all_tools`.
- 2026-06-14: Continued the remaining-1,801 audit. Completed focused full review of `src/trace2skill/analyst.rs`, `src/trace2skill/from_eval.rs`, `src/trace2skill/mod.rs`, and `src/transaction_layer.rs` with no promoted findings. Completed full high-risk review of `src/tools/company_os_tools.rs`; confirmed and fixed AUD-025 for the BaseLayer provider bridge, then also centralized Company OS HTTP clients on no-redirect behavior, capped internal Company OS tool response reads, and attached bearer auth to memory ingest/artifact/colgrep calls that were resolving company scope but not applying the bearer on the final API request. Verification: `cargo fmt -- src/tools/company_os_tools.rs`; `bash scripts/cargo-reliable.sh test coding_primitives`; `bash scripts/cargo-reliable.sh test company_workspace_session_run`.
- 2026-06-14: Continued the remaining-1,796 audit with the personal-agent/RLM source-policy slice. Reviewed and marked done `src/personal/enhanced_agent.rs`, `src/personal/harness_verification_gate.rs`, `src/personal/outbound.rs`, `src/personal/path_attachments.rs`, and `src/rlm_v2/context.rs`; `src/tools/rlm_tool.rs` was already marked done but received the AUD-026 fix. Verification: `cargo fmt -- src/personal/path_attachments.rs src/personal/outbound.rs src/tools/rlm_tool.rs src/rlm_v2/context.rs`; `bash scripts/cargo-reliable.sh test path_attachments`; `bash scripts/cargo-reliable.sh test harness_verification_gate`; `bash scripts/cargo-reliable.sh test rlm_`.
- 2026-06-14: Fixed AUD-020 and AUD-021, then continued the remaining-1,791 audit with personal gateway/backend bridge files. Reviewed and marked done `src/gateways/matrix.rs`, `src/gateways/signal.rs`, `src/personal/gateway.rs`, `src/personal/heartbeat.rs`, `src/personal/hsm_cron.rs`, and `src/personal/hypergraph_client.rs`; confirmed and fixed AUD-027. Verification: `cargo fmt -- src/credential_verifier.rs src/creds/verifier.rs src/company_os/workflow_contract.rs src/gateways/matrix.rs src/gateways/signal.rs src/personal/hypergraph_client.rs`; `bash scripts/cargo-reliable.sh test credential_verifier`; `bash scripts/cargo-reliable.sh test workflow_contract`; `bash scripts/cargo-reliable.sh test creds::verifier`; `bash scripts/cargo-reliable.sh test gateway`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,785 audit with the federation batch. Reviewed and marked done `src/federation/client.rs`, `src/federation/conflict.rs`, `src/federation/mod.rs`, `src/federation/partition.rs`, `src/federation/propagation.rs`, `src/federation/server.rs`, `src/federation/state_sync.rs`, `src/federation/trust.rs`, and `src/federation/types.rs`; confirmed and fixed AUD-028. Verification: `cargo fmt -- src/federation/client.rs src/federation/server.rs`; `bash scripts/cargo-reliable.sh test federation`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,776 audit with the flags/gateways batch. Reviewed and marked done `src/flags/demo.rs`, `src/flags/mod.rs`, `src/fs_atomic.rs`, `src/gateways/discord.rs`, `src/gateways/mod.rs`, and `src/gateways/telegram.rs`; confirmed and fixed AUD-029. Verification: `cargo fmt -- src/flags/mod.rs src/tools/flags_tools.rs`; `bash scripts/cargo-reliable.sh test flags`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,770 audit with the GEPA/governance/graph-runtime/harness batch. Reviewed and marked done `src/gepa/mod.rs`, `src/governance.rs`, `src/graph_runtime.rs`, `src/harness/agent_capabilities.rs`, `src/harness/anti_sycophancy.rs`, `src/harness/approval.rs`, `src/harness/cc_orchestrator.rs`, `src/harness/context_repo.rs`, `src/harness/context_tier.rs`, `src/harness/control_plane.rs`, `src/harness/coordinator.rs`, `src/harness/council_socratic.rs`, `src/harness/deeplink.rs`, `src/harness/docker_bash.rs`, `src/harness/events.rs`, `src/harness/lh_contract.rs`, `src/harness/lh_trace.rs`, `src/harness/migrations.rs`, `src/harness/mod.rs`, `src/harness/posix_sandbox.rs`, `src/harness/redact.rs`, `src/harness/resume.rs`, `src/harness/runtime.rs`, `src/harness/scheduler.rs`, `src/harness/session_persist.rs`, `src/harness/store.rs`, and `src/harness/tool_checkpoint.rs`; confirmed and fixed AUD-030. Note: `src/external_connectors.rs` remains pending and owns the delegated JSON/DuckDB/Postgres scan implementation used by `src/graph_runtime.rs`. Verification: `cargo fmt -- src/harness/cc_orchestrator.rs`; `bash scripts/cargo-reliable.sh test cc_orchestrator`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,743 audit with external connector, HNSW, SRT sandbox, harness types, and Honcho files. Reviewed and marked done `src/external_connectors.rs`, `src/harness/srt_sandbox.rs`, `src/harness/types.rs`, `src/hnsw_index.rs`, `src/honcho/context_packer.rs`, `src/honcho/inference_worker.rs`, `src/honcho/mod.rs`, `src/honcho/peer.rs`, `src/honcho/session_visibility.rs`, and `src/honcho/user_representation.rs`; confirmed and fixed AUD-031 and AUD-032. Verification: `cargo fmt -- src/external_connectors.rs src/hnsw_index.rs`; `bash scripts/cargo-reliable.sh test external_connectors`; `bash scripts/cargo-reliable.sh test hnsw_index`; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`.
- 2026-06-14: Continued the remaining-1,733 audit with hyper-stigmergy and investigation primitives. Reviewed and marked done `src/hyper_stigmergy.rs`, `src/hypergraph.rs`, `src/investigation/mod.rs`, `src/investigation_engine.rs`, and `src/investigation_tools.rs`; confirmed and fixed AUD-033. Verification: `cargo fmt -- src/hyper_stigmergy.rs`; `bash scripts/cargo-reliable.sh test hyper_stigmergy`; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`.
- 2026-06-14: Continued the remaining-1,728 audit with Kuramoto and LCM primitives. Reviewed and marked done `src/kuramoto.rs`, `src/lcm/mod.rs`, `src/lcm/operators.rs`, `src/lcm/recall_tools.rs`, and `src/lcm/storage.rs`; confirmed and fixed AUD-034. Verification: `cargo fmt -- src/lcm/operators.rs`; `bash scripts/cargo-reliable.sh test lcm::operators`; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`.
- 2026-06-14: Continued the remaining-1,723 audit with `src/lib.rs` and the LLM module batch: `llm/cache`, `llm/client`, `llm/engine`, `llm/eval_cache`, `llm/mod`, `llm/model`, `llm/policy`, `llm/streaming`, and `llm/tokenizer`; confirmed and fixed AUD-035. Verification: `cargo fmt -- src/llm/client.rs`; `bash scripts/cargo-reliable.sh test llm::client`; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`.
- 2026-06-14: Continued the remaining-1,713 audit with the navigation/metrics batch. Reviewed and marked done `src/loop_main.rs`, `src/main_snapshots.rs`, `src/metrics.rs`, `src/metrics_dks_ext.rs`, `src/navigation/indexer.rs`, `src/navigation/mod.rs`, `src/navigation/parser.rs`, and `src/navigation/search.rs`; confirmed and fixed AUD-036. Verification: `cargo fmt -- src/navigation/indexer.rs src/navigation/search.rs`; `bash scripts/cargo-reliable.sh test navigation`.
- 2026-06-14: Continued the remaining-1,705 audit with memory/embedding/observability primitives. Reviewed and marked done `src/embedding_index.rs`, `src/memory.rs`, `src/meta_graph.rs`, `src/object_storage.rs`, `src/observability.rs`, and `src/optimizer.rs`; confirmed and fixed AUD-037 and AUD-038. Verification: `cargo fmt -- src/memory.rs src/embedding_index.rs src/observability.rs`; `bash scripts/cargo-reliable.sh test memory`; `bash scripts/cargo-reliable.sh test embedding_index`; `bash scripts/cargo-reliable.sh test observability`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,699 audit with runtime/onboarding/optimizer files. Reviewed and marked done `src/ollama_client.rs`, `src/onboard.rs`, `src/optimize_anything/evaluator.rs`, `src/optimize_anything/mod.rs`, `src/optimize_anything/proposer.rs`, and `src/optimize_anything/types.rs`; confirmed and fixed AUD-039 through AUD-041. Verification: `cargo fmt -- src/ollama_client.rs src/onboard.rs src/optimize_anything/proposer.rs`; `bash scripts/cargo-reliable.sh test ollama_client`; `bash scripts/cargo-reliable.sh test onboard`; `bash scripts/cargo-reliable.sh test optimize_anything`; `bash scripts/cargo-reliable.sh check --lib`.
- 2026-06-14: Continued the remaining-1,693 audit with the Ouroboros compatibility, outcome inference, and Paperclip intelligence/template batch. Reviewed and marked done `src/ouroboros_compat/mod.rs`, `src/ouroboros_compat/phase1_policy.rs`, `src/ouroboros_compat/phase2_risk_gate.rs`, `src/ouroboros_compat/phase3_council_bridge.rs`, `src/ouroboros_compat/phase4_evidence_contract.rs`, `src/ouroboros_compat/phase5_ops_memory.rs`, `src/outcome_inference.rs`, `src/paperclip/capability.rs`, `src/paperclip/dri.rs`, `src/paperclip/goal.rs`, `src/paperclip/intelligence.rs`, `src/paperclip/mod.rs`, `src/paperclip/org.rs`, and `src/paperclip/template.rs`; no new AUD was promoted. `OutcomeInferenceEngine` persistence is rooted in the operator-selected `teamd` data directory, and `CompanyTemplate::load` is only reached from the personal agent's local config template path in this batch. Verification: `rg` scans for raw filesystem, subprocess, HTTP-client, and floating-point unwrap patterns in this batch; `git diff --check`.
- 2026-06-14: Continued the remaining-1,679 audit with the personal memory-prefetch path. Reviewed and marked done `src/personal/agent_memory_pipeline.rs`; confirmed and fixed AUD-042. Verification: `cargo fmt -- src/personal/agent_memory_pipeline.rs`; `bash scripts/cargo-reliable.sh test agent_memory_pipeline`.
- 2026-06-14: Continued the remaining-1,678 audit with small persistence/config files and an operations-tool caller trace. Reviewed and marked done `src/persistence/ladybug_native.rs`, `src/persistence/lbug_hsm_schema.rs`, `src/persistence/lbug_world_store.rs`, `src/personal/kairos.rs`, `src/personal/kb_manifest.rs`, `src/personal/ops_config.rs`, `src/personal/pairing_store.rs`, and `src/personal/prompt_defaults.rs`; confirmed and fixed AUD-043 in the already-reviewed `src/tools/ops_tools.rs` caller. `src/persistence/mod.rs` remains pending because only selected higher-risk sections were inspected. Verification: `cargo fmt -- src/tools/ops_tools.rs`; `bash scripts/cargo-reliable.sh test ops_tools`.
- 2026-06-14: Continued the remaining-1,670 audit with the personal-agent markdown/config batch. Reviewed and marked done `src/personal/autodream.rs`, `src/personal/business_pack.rs`, `src/personal/integrated_agent.rs`, `src/personal/md_hygiene.rs`, `src/personal/memory.rs`, `src/personal/mod.rs`, `src/personal/persona.rs`, `src/personal/prompt_assembly.rs`, and `src/personal/task_trail.rs`; confirmed and fixed AUD-044 and AUD-045. Verification: `cargo fmt -- src/personal/business_pack.rs src/personal/md_hygiene.rs`; `bash scripts/cargo-reliable.sh test md_hygiene`; `bash scripts/cargo-reliable.sh test business_pack`.
- 2026-06-14: Continued the remaining-1,661 audit with the Pi/Prolog bridge slice. Reviewed and marked done `src/pi_tools.rs` and `src/prolog_embedding_bridge.rs`; confirmed and fixed AUD-046 and AUD-047. Verification: `cargo fmt -- src/pi_tools.rs src/prolog_embedding_bridge.rs`; `bash scripts/cargo-reliable.sh test pi_tools`; `bash scripts/cargo-reliable.sh test prolog_embedding_bridge`.
- 2026-06-14: Continued the remaining-1,659 audit with the Pi compatibility, policy, Prolog, property graph, query, and real API slice. Reviewed and marked done `src/pi_ai_compat/mod.rs`, `src/policy_config.rs`, `src/prolog_engine.rs`, `src/property_graph.rs`, `src/query_engine.rs`, `src/real/api.rs`, and `src/real/mod.rs`; confirmed and fixed AUD-048. Verification: `cargo fmt -- src/policy_config.rs`; `bash scripts/cargo-reliable.sh test policy_config`.
- 2026-06-14: Continued the remaining-1,652 audit with reasoning/RLM runtime files. Reviewed and marked done `src/reasoning_braid.rs`, `src/reward.rs`, `src/rlm.rs`, `src/rlm_v2/executor.rs`, `src/rlm_v2/llm_bridge.rs`, `src/rlm_v2/mod.rs`, `src/rlm_v2/runtime.rs`, and `src/rlm_v2/trajectory.rs`; confirmed and fixed AUD-049 and AUD-050. Verification: `cargo fmt -- src/rlm.rs src/rlm_v2/llm_bridge.rs src/rlm_v2/trajectory.rs src/rlm_v2/mod.rs src/rlm_v2/executor.rs`; `bash scripts/cargo-reliable.sh test rlm_v2::llm_bridge`; `bash scripts/cargo-reliable.sh test rlm_v2::trajectory`; `bash scripts/cargo-reliable.sh test rlm_ollama_url`; `bash scripts/cargo-reliable.sh test truncate_for_llm_is_unicode_safe`; `bash scripts/cargo-reliable.sh test execute_single_tool_caps_output`.
- 2026-06-14: Continued the remaining-1,644 audit with runtime/scheduler/server/SFT/skills/social/team API files. Reviewed and marked done `src/runtime_control.rs`, `src/scenario_simulator.rs`, `src/scheduler/gardening.rs`, `src/scheduler/mod.rs`, `src/scheduler/worker.rs`, `src/server/bind.rs`, `src/server/cors.rs`, `src/server/mod.rs`, `src/sft/mod.rs`, `src/skill.rs`, `src/skill_markdown.rs`, `src/snapshots.rs`, `src/social_memory.rs`, `src/social_memory_demo.rs`, `src/stigmergic_policy.rs`, and `src/team_api.rs`; confirmed and fixed AUD-051 through AUD-055. Verification: `cargo fmt -- src/scheduler/mod.rs src/skill.rs src/runtime_control.rs src/skill_markdown.rs src/social_memory.rs src/team_api.rs src/social_memory_demo.rs`; `bash scripts/cargo-reliable.sh test skill_markdown`; `bash scripts/cargo-reliable.sh test preview_chars_is_unicode_safe`; `bash scripts/cargo-reliable.sh test non_finite_jw_candidate_does_not_panic_delegate_selection`; `bash scripts/cargo-reliable.sh test cosine_similarity_rejects_non_finite_vectors`; `bash scripts/cargo-reliable.sh test finite_f64_falls_back_for_non_finite_scores`; `bash scripts/cargo-reliable.sh test worker_dequeues_highest_priority_first`.
- 2026-06-14: Continued the remaining-1,628 audit with telemetry, tenant persistence, TypeDB, usage, vault, worker intent, workflow, and world-control files. Reviewed and marked done `src/telemetry.rs`, `src/tenant.rs`, `src/tui_agent_hub.rs`, `src/tui_codex_style.rs`, `src/typedb/agent_graph.rs`, `src/typedb/client.rs`, `src/typedb/memory_graph.rs`, `src/typedb/mod.rs`, `src/typedb/promise_graph.rs`, `src/typedb/schema.rs`, `src/usage_tracker.rs`, `src/vault.rs`, `src/worker_intent.rs`, `src/workflow.rs`, `src/world_controller.rs`, and `src/world_guardrails.rs`; confirmed and fixed AUD-056 through AUD-059. Verification: `cargo fmt -- src/telemetry.rs src/tenant.rs src/usage_tracker.rs src/typedb/agent_graph.rs src/typedb/memory_graph.rs src/typedb/promise_graph.rs src/vault.rs`; `bash scripts/cargo-reliable.sh test telemetry_config_rejects_non_http_endpoint`; `bash scripts/cargo-reliable.sh test rejects_path_like_tenant_id`; `bash scripts/cargo-reliable.sh test flush_skips_path_like_tenant_ids`; `bash scripts/cargo-reliable.sh test read_text_capped_rejects`; `bash scripts/cargo-reliable.sh check --lib`; `git diff --check`. Caveat: TypeDB-specific unit-test names and `typedb::` currently run zero tests because the `typedb` module is not wired into the active lib/main target.
- 2026-06-15: Continued the remaining-1,612 audit with API contract/native bridge and SQL migrations. Reviewed and marked done `crates/hsm-api-contract/src/lib.rs`, `crates/hsm-api-contract/src/tasks.rs`, `native/company_os_native/src/lib.rs`, `native/company_os_native/src/nif.rs`, all migration files through `migrations/20260610120000__customer_intake.sql`, plus new forward repair migration `migrations/20260615120000__disable_rls_until_guc_rollout.sql`; confirmed and fixed AUD-060. Inventory reconciliation: SQL migration checklist was corrected from 75 to 77 because `20260610120000__customer_intake.sql` was present but missing from the ledger and the AUD-060 fix added a new migration.
- 2026-06-15: Continued the remaining-1,533 audit with the standalone `web/` Next app batch. Reviewed and marked done all 28 files in `web/app`, `web/components`, `web/lib`, and the standalone app config/package files. No new AUD was promoted: the app is a local/demo operator dashboard, server-side API targets are env-configured, raw JSON rendering is escaped through React, and scanned client components did not use `dangerouslySetInnerHTML`, browser-only SSR branches, or random/time-based render values. Verification: source read plus `rg` scans for hydration/XSS/browser API patterns. Build verification was not run because `web/node_modules` is absent; `npm --prefix web run verify:gen-ui` and an incorrect `npm exec tsc` attempt both tried to reach npm registry and failed under restricted network.
- 2026-06-15: Continued the remaining-1,505 audit with the first Company Console API batch. Reviewed and marked done API adapters, AgentChat reply/stream/runtime routes, agent-run interaction/resume routes, architecture proxy route, and `product-surface-contract.test.mjs`; confirmed and fixed AUD-061. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 13/13; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,493 audit with the second Company Console API route batch: companies.sh install/catalog/submit/YC bench, Company OS search/proxy/delete routes, console proxy, council deliberation, operator dictation/vocabulary, Paperclip proxy, Sentinel reputation proxy, and skill-run. Confirmed and fixed AUD-062 and AUD-063. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 15/15; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,477 audit with the first Company Console component batch. Reviewed and marked done `ActionBar`, anti-sycophancy, automation suggestions, agent skills, agent roster, shared context, shared memory, imported skills, YC-Bench profile, and confidence bar components; confirmed and fixed AUD-064. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 16/16; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,467 audit with the second Company Console component batch. Reviewed and marked done `CouncilSocraticPanel`, `EmptyState`, `GoalGovernancePanel`, `OnboardingWizard`, `OrchestrationPanels`, and `PackMarketplacePanel`. No new AUD was promoted: the batch did not contain raw HTML rendering, locale/time/random hydration values, or missing external-link `rel` protections in reachable UI paths.
- 2026-06-15: Continued the remaining-1,461 audit with the third Company Console component batch. Reviewed and marked done `Panel`, `PolicyQueuePanel`, SOP composer/reference/vision components, `StatusChip`, `TaskListPanel`, and `TrailGraphView`; confirmed and fixed AUD-065. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 16/16; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,453 audit with the first console agent panel batch. Reviewed and marked done runtime badge, agent instructions/skills, operator chat, runs, scoped memory, workspace file panel, and task-history panel; confirmed and fixed AUD-066. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 16/16; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,446 audit with the next console batch. Reviewed and marked done `AttentionsDreamsPanel`, `CompanySearchCommand`, `ConsoleAppShell`, `CouncilChamberPanel`, `DeadStarPanel`, and `DocumentSourcesNotebook`; confirmed and fixed AUD-067. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 16/16; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; targeted scan found no remaining locale/current-clock render hazards in `DeadStarPanel`.
- 2026-06-15: Continued the remaining-1,440 audit with the next console-panel batch. Reviewed and marked done dynamic workflow plans, execution profile/trace panels, GEPA optimizer, Kanban board, lab capability grid, markdown footnotes, and memory source citations; confirmed and fixed AUD-068. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 16/16; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; targeted scan found no remaining locale/current-clock render hazards in `KanbanBoardPanel`.
- 2026-06-15: Continued the remaining-1,432 audit with smaller console runtime/task-creation panels. Reviewed and marked done mesh pairing, power mode, promotion experiments, runtime console/dashboard, snapshots, verified run timeline, document upload, new issue dialog/form, and projects navigation. No new AUD was promoted: current-time/browser-storage usage in this slice is confined to effects, event handlers, or mutation payload timestamps rather than SSR-visible render output. `WorkspaceRightRail` remains pending for a dedicated full-file pass because it is a 3,900-line component.
- 2026-06-15: Continued the remaining-1,421 audit with the first shared UI primitive batch. Reviewed and marked done avatar, badge, breadcrumb, button, card, checkbox, collapsible, command, dialog, dropdown-menu, and input primitives; confirmed and fixed AUD-069. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 17/17; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,410 audit with the second shared UI primitive batch. Reviewed and marked done label, popover, scroll-area, select, separator, sheet, skeleton, tabs, textarea, and tooltip primitives. No new AUD was promoted: the only semantic mismatch found (`PopoverTitle` renders a `div` despite `h2` props) is currently unused in reachable product surfaces.
- 2026-06-15: Continued the remaining-1,400 audit with the first workspace component batch. Reviewed and marked done connector integrations, credentials, company search, DB/CXO preview, first-run onboarding, notification connectors, plugin connector config, and protected assignment. No new AUD was promoted: browser APIs and current timestamps in this slice are effect-only or operator-triggered, and external links include `rel` protections.
- 2026-06-15: Continued the remaining-1,392 audit with the second workspace component batch. Reviewed and marked done reflex queue, routine engine, secret binding picker, sync activation, voice-to-verified-task, dashboard stats ribbon, diff review, hub links, page pattern, and quick start. No new AUD was promoted: localStorage access is post-hydration, generated timestamps are operator-triggered run-history/evidence values, and voice approval remains an intent record rather than a direct mutation.
- 2026-06-15: Continued the remaining-1,382 audit with Company Console context and eval setup files. Reviewed and marked done execution profile, power mode, workspace context, eval setup layout/page, and root layout. No new AUD was promoted: document/window access is guarded or effect-only, and eval run timestamps/random labels are generated only after an operator starts a review.
- 2026-06-15: Continued the remaining-1,376 audit with the first AgentChat lib batch. Reviewed and marked done Ax gate, company harness, continual stack, detectors, turn harness, integrations, prompt policy, and provider resolver; confirmed and fixed AUD-070. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 18/18; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed.
- 2026-06-15: Continued the remaining-1,368 audit with the smaller second AgentChat lib slice. Reviewed and marked done runtime snapshot, smol-code bridge, temporal two-pass helper, agent-loop routines, and agent templates; extended AUD-070 to cover the temporal LLM error body path. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 18/18; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed. `agent-chat-server`, `agent-chat-stream-server`, and stream policy remain pending for dedicated full-file review.
- 2026-06-15: Continued the remaining-1,363 audit with Company Console AgentChat/client lib tranche. Reviewed and marked done stream policy, SOP/apply/auth/turn-plan/canonical dispatch/worker promotion/Claude stream shaping/company API/runtime/search, console API base, catalog creation, example agents, execution controller/profile/fallback helpers, workspace/YC profile fetchers, harness repair, HSM API adapter/types/query hooks, intel context, inbox copy, and issue-label defaults. Confirmed and fixed AUD-071 and AUD-072. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 19/19; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed. `agent-chat-server` and `agent-chat-stream-server` remain pending for full-file chunked review beyond the bounded-read fixes.
- 2026-06-15: Continued the remaining-1,337 audit with the next Company Console lib tranche: lab capability metadata, LLM text extraction, memory citations, meta-harness path helpers, notebook sources, OpenCode escalation, operator chat/dictation/copy/stream helpers, Paperclip adapter, power mode/feature helpers, run events/output compression, runtime contract, SOP document/examples/storage/vision helpers, and strict security. Confirmed and fixed AUD-073 through AUD-075. Verification: `node --test web/company-console/scripts/product-surface-contract.test.mjs` passed 21/21; `web/company-console/node_modules/.bin/tsc -p web/company-console/tsconfig.json --noEmit --pretty false` passed; `git diff --check` passed.
- 2026-06-15: Continued the remaining-1,313 audit with the final small Company Console lib/provider batch: turn plan, operator dictation hook, utilities, verified task run, voice-to-verified-task mapping, work-mode policy, workspace document/issue/page contracts, and root QueryClient provider. No new AUD promoted: browser APIs are client-hook/event scoped, workspace document fetches are normal typed JSON calls, and `app/lib/utils.ts` locale/current-time helpers are not imported by SSR-visible app surfaces in the current tree. Verification retained from the previous focused run: product-surface contract 21/21, TypeScript no-emit, and `git diff --check`.
