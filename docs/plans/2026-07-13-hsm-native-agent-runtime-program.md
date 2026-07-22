# HSM-Native Agent Runtime Program Implementation Plan

> **For Hermes:** Use subagent-driven-development skill to implement this plan task-by-task.

**Goal:** Build HSM-II-native equivalents of the useful coding-agent runtime ideas identified in the `pi_agent_rust` assessment while preserving Company OS as the sole authority for governance, credentials, ledgers, budgets, verification, and promotion.

**Architecture:** Add capabilities as independently gated Company OS modules: proof-aware validation coordination, durable branchable dialogue storage, semantic compaction verification, resumable tool cycles, a typed worker event protocol, sandboxed external workers, extension trust controls, structured cancellation, and evidence-backed performance gates. Implement from HSM requirements and public computing concepts only; do not copy upstream source, schemas, tests, constants, wording, or distinctive internal organization.

**Tech Stack:** Rust 1.84 / edition 2021, Tokio, Axum, SQLx/PostgreSQL, Serde/JSON, SHA-256, existing ToolRegistry/governance/traces/eval packs, Next.js Company Console.

---

## Implementation status — 2026-07-17

This is the current implementation and promotion scoreboard. “Core complete” means the isolated module and its focused contract tests have landed; it does not mean every production call site, Console surface, broad suite, or promotion gate is complete. The stable runtime remains the default until Tasks 18–19 produce and pass the required held-out promotion evidence.

| Task(s) | Current state | Remaining work / close condition |
|---|---|---|
| 0A, 0B1 | Complete | No known program-specific remainder. |
| 0B2 | Complete and live-PostgreSQL verified | The five former lifecycle failures are repaired without weakening rollback assertions. The serialized broad library run first passed **1560/1560** and, after three additional Git security regressions, passed **1563/1563** against live PostgreSQL. |
| 0C | Complete; independently security-approved | Effective Git authorization covers `pushurl`, every configured destination, `insteadOf` / `pushInsteadOf`, include rejection, option-like push/pull arguments, and fail-closed worktree configuration. Final current-tree independent review found no Critical/Important blocker. |
| 1–5 | Core complete | Foundation bead stays open until the Phase 0 blockers and its broad acceptance gates are cleared. |
| 6–9 | Core complete; coder session dual-read wired | Task 8 production wiring landed in `src/coder_assistant/session.rs` (2026-07-16): every load runs a session-bound dual-read (`load_verified_for_session` — verified store must also match the receipt's source hash or it degrades explicitly), every save re-snapshots the sidecar via `refresh_store` (temp-dir migrate → verify → atomic swap; failure restores the prior verified snapshot and records an explicit degraded state), delete removes the sidecar, and `DialogueSidecarState` plus `DialogueStoreVerified`/`DialogueStoreDegraded` session events make degraded mode operator-visible. Focused suite 13/13 (6 new session-wiring + 2 new migration tests). Task 9 branch/resume exposure landed 2026-07-16: `src/company_os/dialogue_api.rs` (company/principal-scoped thread/rewind/fork over the dialogue store; foreign-company read→409, missing→404, session-id traversal rejected, `authored_dialogue_*` receipts minted in-request; module suite 3/3) merged into the http_api router, plus a Console `/workspace/dialogue` surface (registered in `WORKSPACE_SURFACE_DIRECTORY`, not primary nav; `DialogueThreadViewer.tsx` drives thread/rewind/fork with receipt feedback; `dialogue-branch-surface-contract` 4/4, full console chain 0 failures, live render verified). Broad serialized suite **1680/1680** against live PostgreSQL after this work (a drift-guard test in `trace_skill_promotion` was corrected to detach the new `bead_task_correlations_task_tenant_fk` before dropping `uq_tasks_company_id_id`). AgentChat dialogue surface landed 2026-07-16: a governed `POST .../dialogue/sessions/:id/ingest` (principal-resolved, company-scoped via `companies.hsmii_home`; per-turn `CustomReceipt{agent_chat_turn,turn_id}` boundary/dedupe marker + `UserMessage`/`AssistantMessage` on the active leaf; idempotent by `turn_id`; `redact_text` scrub + `credential_ref=None`; `authored_dialogue_ingest` receipt) makes AgentChat sessions first-class branchable via the Task 9 APIs, and `services/agent-chat-harness/src/runner.ts` mirrors each completed turn best-effort after the stream (never throws, never alters the record; `HSM_AGENT_CHAT_DIALOGUE_INGEST=0` disables). Evidence: `company_os::dialogue_api` **8/8** live PostgreSQL (incl. `hsmii_home` company-scoped round-trip, idempotency, credential-scrub, foreign-company rejection); harness ingest-builder **4/4** + `tsc` clean; broad serialized suite **1689/1689** live PostgreSQL for the dialogue work's tree state. (A later broad run on the shared tree shows 1690 pass / 1 fail, the single failure being Codex's in-flight `vcs_broker` jj-workspace-pinning test — unrelated to dialogue; all `dialogue_api` tests pass within it.) Dual-read acceptance sweep complete 2026-07-16: `coder_assistant::session` **8/8** (adds corrupted-sidecar degradation through the production `load()` path) and `company_os::dialogue_migration` **8/8** (adds verified-store-reconstructs-legacy-conversation-exactly and corrupted-sidecar-degrades-to-legacy) close the exact-restoration and graceful-corruption acceptance gaps on top of the existing missing/diverged/no-key-leak/refresh coverage. All Task 6–9 acceptance criteria are met; no known dialogue remainder. |
| 10–12 | Tasks 10–11 live-wired; Task 12 private boundary + lease-recovery core verified | Task 12 checkpoint/resume core remains 6/6. On 2026-07-17 the native Company OS worker path gained an authenticated tenant/run/task-local encrypted journal scope, stable native call identity, awaited provider start/explicit-finish records, and awaited `AssistantToolCall → ToolClaim → ToolResult` persistence immediately before/after the canonical `ToolRegistry` execution seam. A configured worker rejects an unbound call before execution; pre-claim persistence fails closed; a post-side-effect result-persistence failure is non-replayable pending reconciliation. The private journal is separate from Console-readable run events. Lease-gated stale reclaim now preserves the original run and immutable native session while rotating only the owner generation; active duplicates remain reused; live receipts, heartbeat, and running terminal settlement require the current non-expired generation. A prior owner cannot extend its lease, append a receipt, or settle after reclaim; completed destructive results are loaded from the original encrypted session without re-execution. Evidence: focused live-PostgreSQL recovery tests 3/3, native-worker group 31/31, RLM terminal fence group 4/4, private tool-cycle integration 1/1, tool-cycle core 7/7, and stable identity 1/1. Provider-level restart planning and non-native/provider-adapter recovery remain unclaimed. |
| 13 | Protocol core complete; Task 13A coordination-channel core landed | Task 13A durable agent coordination channel landed 2026-07-16: migration `20260716030000__agent_coordination_channel.sql` + `src/company_os/agent_channel.rs`, a coordination **projection** (beads = task authority, dialogue = conversation authority). Channels: direct (order-independent), named, `task_thread` (keyed by Bead ID = canonical work-thread correlation key), broadcast. Messages are append-only with a gapless monotonic per-channel sequence (row-locked allocation, rollback-on-idempotency-conflict), idempotent send, 16 KiB body bound, attachment **references only** (inline bytes refused), and `task_id`/`run_id`/`attempt`/`bead_id` as scope columns (not authority FKs). Durable delivery cursor (forward-only), explicit idempotent ack, exact overdue-ack evidence (excludes the sender's own messages), advisory expiring presence; queue cap (2,000) and sender rate cap (30 distinct messages/minute) reject before receipt/sequence effects. Console `/workspace/coordination` performs durable discovery/read/send, advances the server-side cursor after bounded reads, records explicit acknowledgements, refreshes advisory presence, and exposes an operator-only bounded visibility ledger for restore. Retention/moderation is append-only visibility projection: `hide`, `restore`, and `expire` facts never mutate original messages; a message-row lock allocates deterministic per-message event sequence, and the HTTP route requires an authenticated active owner/admin token before atomically appending the fact with an `authored_channel_moderation` receipt. Verified AgentChat worker results now mirror a compact, UUID-scope-validated, idempotent outcome pointer to the durable named `agent-chat` channel through the server-only principal-session boundary; opaque harness IDs fail as an explicit no-op and no transcript/tool payload is copied. Evidence: `company_os::agent_channel` **16/16** live PostgreSQL (including cross-tenant rejection, rollback atomicity, reason/action bounds, append-only enforcement, body-claim spoof rejection, and the admin-gated body-free ledger); Console coordination and AgentChat coordination contract tests plus production build passed; `cargo check --lib`, fmt/diff, red-squigglies, bead lint, and DAG cycle checks passed (the library check retains seven pre-existing unrelated warnings). Remaining: real authenticated worker E2E delivery/receipt proof; browser interaction proof (Chromium is unavailable in this checkout); and deliberate supersession of the legacy in-memory hub + best-effort RooDB insert. Its two blockers (dialogue storage, bead↔run correlation) are both closed. |
| 14 | Task 14A blocked on dedicated-user VCS broker P0 (`hsm-e3q`); Task 14B Hashline bead added (`hsm-io9`) | Admin-issued exact-scope mutation capabilities bind company/repository generation/task/run/agent/workspace generation/backend/slug/expiry; unknown, foreign, and revoked capabilities fail closed, and plaintext is not persisted. Current evidence is 42/42 VCS, 19/19 shared ledger, a fresh **88/88** broker suite, and **1814/1814** broad serialized library tests against live PostgreSQL. Authoritative lookup, descriptor-pinned private import, staging, and publication remain green; imported hardlinks are copied to distinct broker inodes. Repeated imports reopen the pinned directory with an independent descriptor offset, reuse only byte-identical generation slots, reject content drift, and remove import staging. Provisioning is serialized across broker processes by a transaction-scoped workspace advisory lock. The same completed request replays only after the published directory's exact dev/ino and recomputed content digest match immutable ledger proof; drift records `reconciliation_required` and fails closed. A different request ID for the existing workspace is rejected before source or stage work, reserving legitimate changes for a future explicit successor operation. Safe pre-ledger/completed stages are removed, and startup removes completed/orphan stages while retaining only incomplete recovery evidence. Executables require operator-approved SHA-256, are copied to fixed broker-private slots, retained by FD/device/inode/digest, and reverified before/after commands. Real pinned Git and `jj` run under no-network/no-unapproved-child Seatbelt with private metadata/worktrees and no VCS controls in exported content. Jujutsu operates on a per-request bounded/fsynced Git snapshot and leaves the reusable imported mirror digest unchanged; Git proves the same immutability. Both real lanes ignore a poisoned nested clone at the exact same HEAD. A native Seatbelt probe denies vault writes, parent renames, network, unapproved descendants, and inherited-FD writes. Both publication paths require an unforgeable verified-snapshot token produced only by real VCS handles; their intents/receipts bind backend, commit/change identity, and a deterministic private-tree digest. Governed initial publication retains the parent descriptor across durable `prepared` and uses `RENAME_EXCL`; governed successor publication uses `RENAME_SWAP`, verifies both exact inodes, and retains the predecessor. The authoritative ledger rechecks revocation at every mutation, rejects direct runtime DML, resolves exact lost-successful commits without duplicate events, and persists unverified outcomes. The installed probe splits root-only fixture preparation from peer-only scoped-capability execution, so the peer never receives the database credential; root verification recomputes publication proof and matches the completed ledger. Independent source review is approved. The dedicated UID, private roots, root-owned daemon/launcher/plist, and running LaunchDaemon are now installed, and the installed daemon digest matches the local release. The first one-iteration Git/`jj` probe exposed a harness-only traversal error: its registered content export sat below a peer-only mode-0700 parent. That parent is now non-listable but group-traversable mode 0710 while capability fixtures remain peer-owned mode 0400. The corrected installed smoke and 10,000-iteration matrix passed; closure remains blocked only on the fresh independent final review and any acceptance gap it identifies. File leases remain downstream; `hsm-io9` remains a hard prerequisite of the external worker lane. |
| 15 | Complete: streaming core + VCR fixtures + docs/evidence manifest | Landed 2026-07-16: `tests/fixtures/llm_streaming/` holds hand-authored (clean-room, credential-free by construction) transcripts for OpenAI-compatible SSE, Anthropic Messages SSE, and Ollama NDJSON, replayed at multiple chunk sizes including multibyte-splitting ones; `manifest.json` is the evidence manifest (per-fixture SHA-256, provenance, proves-list) enforced by a hash-integrity/completeness test; a redaction-guard test forbids credential-shaped patterns in transcripts; `docs/PROVIDER_STREAMING_CONFORMANCE.md` documents the normalized event contract, per-provider mapping, retry-after handling, and the add-a-provider procedure. Conformance suite 17/17 (12 synthetic + 5 fixture/manifest/redaction). No known Task 15 remainder. |
| 16 | Core complete | Live PostgreSQL trust-lifecycle suite recorded 5/5. Integration work remains where the trust decision is consumed. |
| 17 | Core complete | Capability-host suite recorded 7/7. Wire ToolRegistry, outbound URL, sandbox, dialogue, and per-extension policy integrations. |
| 18–19 | Promotion-gated; incumbent baseline harness landed | Do not change the stable-runtime default until compatibility, cancellation-tree, orphan-prevention, and held-out promotion evidence pass. The measurement apparatus for that evidence now exists (2026-07-16): `src/harness/runtime_baseline.rs` + `runtime_baseline` binary record the stable-Tokio incumbent across six worker-dispatch scenarios (correctness asserted, latency recorded, flakiness quantified via repeat divergence) as a reproducible `hsm.runtime_baseline_evidence.v1` artifact; `docs/RUNTIME_BASELINE_AND_PROMOTION.md` defines the candidate comparison procedure. Focused suite 7/7; end-to-end artifact verified all-green with zero divergence. |
| 20–23 | Dependency-blocked | Phase F begins only after its upstream runtime, worker, dialogue, resume, and extension gates are satisfied. |

Recorded cumulative focused verification for the eight new modules is **65/65**: dialogue event/store/migration, semantic quality/gate, tool-cycle resume, worker events, extension trust/host, and validation broker. This reconciliation did not rerun that cumulative suite; it preserves the previously recorded evidence. The three completed sidecar beads remain closed.

The main dirty-file wiring sweep still includes `src/coder_assistant/session.rs`, `src/company_os/http_worker.rs`, `src/company_os/external_adapter.rs`, `src/lcm/mod.rs`, `src/llm/*`, and Company Console / AgentChat surfaces. The next safe isolated implementation arc is Task 14 in a new `coding_worker_adapter.rs`; the alternative is the call-site wiring sweep once overlapping dirty work is ready.

Program-level status: the P0 foundation bead is complete and closed after final independent Task 0C security approval. Five original program beads remain open, plus the explicit Git/`jj`, dedicated VCS broker, file-lease, and agent-channel beads. Current capability-era focused evidence is **42/42 VCS**, **19/19 shared ledger**, a fresh **88/88 broker**, and **1814/1814 broad serialized library** tests against live PostgreSQL. The old same-UID design remains **NOT APPROVED** under the arbitrary-unsandboxed-same-UID threat model. The current dedicated-user source has fresh independent approval after three fail-closed reviews and repairs. The privileged dedicated-UID deployment is now exercised and running, but the first installed one-iteration probe found and prompted a harness content-export traversal repair. The corrected installed-UID 10,000-iteration adversarial run concurrent with real Git/`jj` passed; the fresh closure review remains mandatory. Task 14A depends on P0 broker bead `hsm-e3q`; no file-lease or external-worker dependent may start until those gates pass.

P0 installed continuation (2026-07-18): the current rebuilt broker was reinstalled byte-for-byte (`f4d39b7f…`) and restored as a running `_hsm_vcs_broker` LaunchDaemon after the installer exposed a stale-socket bootstrap failure. The installer now validates the non-symlink `jj` source before any mutation and removes only an exact broker-owned stale socket after `bootout`. The corrected one-iteration harness completed both real Git and `jj` provisions plus the adversary, then found two acceptance-verifier defects rather than a broker failure: `plutil -lint` rejects valid JSON, and the restricted database role correctly cannot select the ledger table. JSON parsing is fixed, and a new completed-only exact-request proof function grants execute to `hsm_admin` while explicitly denying the daemon role; its live SQLx test and live migration passed, and the probe was rebuilt. The corrected installed smoke then passed end to end, followed by the required dedicated-UID matrix concurrent with real installed Git and `jj`: `VCS broker dedicated-UID adversarial matrix passed: 10000 iterations`. Fresh focused **88/88** and broad **1814/1814** regressions passed; the closure review remains unproven, so `hsm-e3q` stays open.

P0 closure-review repair continuation (2026-07-18): the fresh independent verdict failed closed and invalidated the installed 10,000 gate plus the now-stale focused/broad regressions. Confirmed blockers were the shared superuser-capable daemon/probe DB credential, broad child read access over the installed secret tree, same-UID bearer replay, source-import tearing, serial slow-client starvation, optional real-probe execution, missing internal phase counters/barriers, and missing installed pre-opened-FD proof. Landed repairs so far: child profiles explicitly deny the entire installed private service root; daemon admission is concurrent with a hard 32-connection cap and the starvation regression passes; forward migrations create a locked-down `hsm_vcs_broker_login` limited only to the broker role, daemon startup attests its exact catalog authority, and the installer rejects any other credential before mutation; the acceptance harness now requires a real probe plus a distinct root-only admin credential; repository registrations carry an immutable sanitized content-root digest and imports reject/clean any mismatching snapshot. The first repair consolidation was **87/90** with three digest-contract fixture failures; all three were corrected and reran **3/3**. Process-bound capability handoff, deterministic installed phase coverage, a fresh consolidation/broad run, reinstall, matrix, and independent approval remain.

P0 process-bound continuation (2026-07-19): independent review established that UID/GID-only admission cannot separate a trusted supervisor from an arbitrary malicious process under the same authorized UID. New P0 bead `hsm-vcs-broker-process-bound-handoff-rgc` therefore blocks `hsm-e3q` and requires a trusted supervisor plus one-shot `SCM_RIGHTS` descriptor handoff; capability material may never enter agent-owned argv, environment, files, or responses. Its first slice captures macOS `LOCAL_PEERTOKEN`, cross-checks effective UID/GID against `getpeereid`, and retains PID plus PID version to prevent PID-reuse impersonation; focused regression **1/1** passed. The latest installed deterministic smoke separately exposed a harness timing bug: normal 5-second client response timeout expired while acceptance barriers paused both requests. A bounded acceptance-only override (maximum 180 seconds) is built and its bounds regression passes **1/1**, but privileged reinstall/rerun is blocked by the platform escalation quota. No installed or 10,000-run pass is claimed after these changes.

Process-bound handoff implementation continuation (2026-07-19): current source now requires an SCM_RIGHTS handoff before parsing a request, accepts exactly one connected stream descriptor, closes received descriptors on every rejection path, sets close-on-exec, rejects direct legacy frames, seals each control connection after one request, and writes the typed response only to the donated channel. `VcsBrokerClient` is now the trusted control-side client and cannot reuse a connection. A new `hsm_vcs_broker_supervisor` reads one bounded request only from inherited stdin and donates its connected stdout without placing capability material in argv, environment, files, or output. The installer creates a distinct hidden/non-login `_hsm_vcs_supervisor` UID, installs the root-owned supervisor binary, and configures the broker to admit that UID rather than the agent UID; the adversarial harness runs real requests under the supervisor UID and checks that the agent UID receives no direct response. Verification remains honestly in progress: the original ancillary parser passed **2/2**; the first expanded run was **2/3** because a pathname listener fixture hit sandbox `EPERM`; the anonymous-socket correction then failed to compile because the test-only `FromRawFd` trait import was missing. That import is fixed and the corrected rerun is active. No installed, 10,000-iteration, broad-regression, or closure-review pass is claimed for this repair.

Process-bound source verification (2026-07-19): control/config/request protocol is now v2 and legacy v1 is rejected even inside an otherwise valid handoff. The complete broker suite passed **96/96** under host permissions with live PostgreSQL, Unix sockets, macOS Seatbelt, and real Git/`jj`; the earlier restricted **45/96** run was infrastructure-invalid because all 51 failures were outer-sandbox `EPERM`. The first broad serialized run was **1,821/1,822** and exposed one stale test that still wrote a direct frame; production correctly rejected it, causing the test writer's `BrokenPipe`. After converting the test to donate a connected response channel, it passed **1/1** and **10/10** repeated, and the full library suite passed **1,822/1,822** in 661.65s. Daemon, supervisor, and probe debug artifacts built together; their pre-final-test hashes were `125a9297…`, `58d190db…`, and `9544b215…`. A final exact-source rebuild, privileged installation, one-iteration installed smoke, 10,000-iteration installed attack matrix, fresh gates, and independent closure review remain. No installed pass is claimed yet.

Installed supervisor finding and acknowledgement repair (2026-07-19): the protocol-v2 service installed successfully with broker UID 450, supervisor UID 451, configured peer UID 451, root-owned matching daemon/supervisor hashes, a broker-owned mode-0660 socket, and a running never-exited LaunchDaemon. Two one-iteration installed runs then failed before useful VCS evidence: both supervisor result files were empty, one run reported a sanitized `provision_failed`, and expected `admitted` phase coverage did not complete. The second failed run preserved root-owned evidence at `/private/tmp/hsm-vcs-adversary.iQ4ph8`; both result files are zero bytes and both supervisor readiness files are present. Source review identified that the one-shot supervisor returned immediately after sending while daemon admission queried `LOCAL_PEERTOKEN` twice. Current source now captures the peer exactly once, carries that immutable token into authorization, and requires an explicit broker acknowledgement before `hsm_vcs_broker_supervisor` exits. Anonymous-socket handoff/ack/reuse tests pass **4/4**, and updated local hashes are daemon `0aeacacd…`, supervisor `38eafa41…`, probe `8f9ff369…`. The platform privilege quota then blocked live PostgreSQL, reinstall, installed smoke, 10,000 iterations, and broad rerun. Therefore the earlier 96/96 and 1,822/1,822 are stale for this production repair, the installed service remains on the pre-ack build, and no installed success is claimed.

Agent Flywheel clean-room extension (2026-07-18): the desired persistent task state, dependency DAG, durable coordination, contextual memory, Bead↔task/run evidence, and operator governance mostly already exist, but audit found they were not one universal admission loop. In particular, manual checkout could bypass the dependency frontier that auto-dispatch respected. Six explicit Beads now define the remaining program: `hsm-agent-flywheel-task-admission-diz` (P0 canonical admission), `hsm-agent-flywheel-mail-tools-6av` (principal-bound agent mail tools/membership), `hsm-agent-flywheel-smart-selector-eq7` (explainable selector), `hsm-agent-flywheel-beads-outbox-p5t` (cross-ledger reconciliation), `hsm-agent-flywheel-context-selection-qh5` (bounded memory/outcome features), and `hsm-agent-flywheel-operator-rollout-bat` (human oversight and safe-parallel rollout). The DAG is explicit and cycle-free; the rollout bead depends on the authoritative file-lease chain, and Phase F depends on the rollout bead. Canonical admission is now wired into manual checkout and the final auto-dispatch claim: human-gated, dependency-blocked, actively checked-out, wrong-state, and already-running tasks fail closed; manual refusal records `task_admission_refused` evidence. Current focused evidence is 7/7 admission policy, 1/1 checkout integration, 1/1 auto-dispatch gate, 6/6 goal-graph regression, and 1/1 checkout rollback; `cargo check --lib` passes with the seven known unrelated warnings. The serialized broad library suite is **1790/1790** green against live PostgreSQL after repairing the drift fixture for the newer tool-cycle task FK; the P0 flywheel admission Bead is complete.

Selector milestone: `GET /api/company/companies/:company_id/flywheel/recommendations` now provides a read-only `hsm.flywheel.recommendations.v1` ranking over only canonical-ready tasks. Its fully exposed deterministic components are priority, deadline urgency, direct downstream unblock count, age, failed-attempt penalty, active assigned-work load, and declared-skill fit. Supplying an agent filters out tasks missing that agent's declared skills. Every response is marked `advisory_only`; it cannot claim, checkout, dispatch, mutate a task, or override human/dependency admission. `POST /api/company/companies/:company_id/flywheel/selection-decisions` now recomputes and atomically persists an immutable advisory snapshot plus its governance receipt; a bounded tenant-local idempotency key replays only the identical task/agent/actor observation and rejects a mismatch. Focused selector evidence is **5/5** live PostgreSQL, including cross-tenant refusal without evidence, append-only enforcement, and injected receipt-failure rollback. Bounded Beads/bv evidence, budget-aware admission, memory outcome features, capacity/concurrency proof, atomic claim handoff, and the reconciled claim/close outbox remain open and are intentionally not implied by these endpoints. P0 follow-up `hsm-agent-flywheel-task-transition-admission-eon` is complete: checkout is the only public path into `in_progress`; direct authoritative state changes and human-gate release require an authenticated active owner/admin; `auto` returns to `open` and reuses the locked admission gate, rolling back any refused release while retaining its refusal evidence. The final native-worker audit found and repaired the one remaining fresh-start bypass; fresh `open` starts now call canonical admission after transactional auto supersession. Evidence: task-governance **18/18** and native-worker **37/37** live PostgreSQL, including human/dependency refusal, receipt rollback, dispatch concurrency, lease reclaim, and terminal-state guards. This unblocks the Beads outbox.

Selector completion milestone: configured autonomy, concurrency capacity, company daily budget, and agent monthly budget are now hard constraints represented as explicit zero-contribution evidence, never purchasable score bonuses. A single `evaluated_at` binds each deterministic ranking. External Beads/bv state enters only through a trusted-executor endpoint as a bounded, expiring, server-digested, receipt-backed, append-only snapshot linked to the existing Bead↔task correlation; missing/stale/current status is explicit. The claim handoff authenticates the decision's bound principal, locks the immutable decision, requires that its digest is still the latest current passing evidence, re-enters canonical task admission, rechecks live capacity/budget, and atomically prepares one idempotent Beads outbox claim intent with a decision link. It deliberately leaves the task unchanged and makes no cross-store atomicity claim; external execution and observation remain the outbox executor's job. Refusals are queryable governance receipts. Evidence: selector **8/8** and adjacent outbox **2/2** live PostgreSQL, cargo check, red-squigglies, fmt/diff, `bv` capacity/drift/claim-integrity gates, Beads lint, and zero DAG cycles. `hsm-agent-flywheel-smart-selector-eq7` is complete; bounded memory/outcome context is the next dependency-unblocked slice.

Bounded selector-context milestone: Company OS now exposes a fixed five-feature, metadata-only projection covering task/agent outcomes, receipt-backed Bead completion outcomes, shared/agent memory provenance and optional support-edge confidence, promoted learned-skill hashes/outcomes, and receipt-backed coordination handoff/ack counts. Every feature reports source, exact scope, freshness, observed/expiry time, confidence status, item count, truncation, and excluded fields. PII memory rows and all memory/message/run/prompt/feedback/attachment/URI/verifier bodies are excluded; free-form provenance is hashed, outcomes are allowlisted, malformed skill hashes are dropped, unknown agents fail closed, and cross-tenant task access is indistinguishable from missing. A fixed evaluation time plus stable ordering and bounded rows produces a scoped SHA-256 context digest. Persisted selection decisions bind the snapshot/digest for review, but context never changes deterministic score, admission, budgets, capacity, or Beads evidence; it is explicitly advisory and promotion-gated before any model signal use. Evidence: final context **2/2** live PostgreSQL, combined selector/context **10/10** before the final isolated hash-shape guard, cargo check, red-squigglies, fmt/diff, and Beads capacity/drift/claim-integrity/lint/DAG gates. `hsm-agent-flywheel-context-selection-qh5` is complete.

Beads outbox completion milestone: claim/close now follows an explicit non-atomic `prepared -> executing -> applied | refused | reconciliation_required` lifecycle. A trusted executor must append an immutable, idempotent attempt before invoking `br`; an already-started ambiguous attempt cannot execute again, while an exact terminal replay converges on the original applied result. Typed bounded results distinguish command failure, gate failure, stale/revoked claim, ambiguity, and confirmed lost success without accepting raw commands, paths, output, or secrets. Close preparation and settlement both bind the exact successful correlated `run_id`, and applied close requires a SHA-256 gate-evidence digest. Append-only attempt/result/event tables plus authenticated owner/admin list/detail and trusted reconcile endpoints make prepare/execute/record crashes and recovery queryable. The Console evaluates gates, prepares and begins before `br`, durably refuses gate failures, and reports ambiguous outcomes for reconciliation; it never claims cross-store atomicity. Evidence: outbox **5/5**, adjacent selector **8/8**, and Console governance **10/10**; cargo check with seven unrelated warnings; red-squigglies, Node TypeScript syntax check, fmt/diff, capacity/drift/claim-integrity gates, Beads lint, and zero DAG cycles. The serialized broad run passed **1812/1813**; its sole failure was a drift-test setup that could no longer drop the task tenant index after newer flywheel/outbox FKs depended on it. The fixture was updated for all current dependents and its isolated rerun passed **1/1**, giving precise cumulative coverage without misreporting the original broad command as green. Console semantic TypeScript checking remains unavailable because `node_modules/.bin/tsc` is absent. `hsm-agent-flywheel-beads-outbox-p5t` is complete.

Agent-mail milestone: direct and named channels now have durable explicit membership, creator/direct-peer backfill, and membership-bound discovery, send, ordered read, cursor, acknowledgement, overdue evidence, heartbeat, and presence visibility. Ambiguous legacy direct-channel keys fail migration instead of granting inferred members. Named membership changes require a principal token plus creator or active owner/admin authorization and atomically emit an authored governance receipt; duplicate additions are idempotent without duplicate receipts. The canonical ToolRegistry and its batch registry expose bounded inbox/read/send/ack/overdue tools whose schemas contain no actor/sender/principal claim; runtime execution refuses without a Company OS principal token. Native-worker prompt discovery names the five tools and their idempotency/ack discipline. Evidence: channel **18/18** live PostgreSQL, mail identity/schema **2/2**, registry registration **1/1**, prompt source discovery, fmt/diff, red-squigglies, Beads drift/lint, and cycle checks. `hsm-agent-flywheel-mail-tools-6av` is complete; coordination remains a projection and grants no task, scheduling, file, or VCS authority.

Legal/provenance boundary: `dicklesworthstone/mcp_agent_mail` was cloned at `35e774fa9ae636c6e1662ab7925d7e68938bb718` only long enough to inspect its license. Its OpenAI/Anthropic rider grants no rights to OpenAI/Anthropic agents and expressly prohibits analysis, indexing, testing, or incorporation. No upstream code, schemas, tests, organization, or implementation details may be used. Tasks 13A and 14A are therefore clean-room HSM designs derived only from Company OS requirements and general messaging/VCS concepts. The clone must not be executed or committed and may be removed only with explicit operator permission.

---

## Program invariants

1. Company OS remains the system of record. No worker, extension, provider, or session file can directly grant authority or mark work verified.
2. Every mutating boundary uses principal authentication, delegation policy, ToolRegistry effect classification, company scoping, and a governance receipt.
3. External workers receive an isolated workspace and bounded task envelope, never raw Company OS credentials.
4. Completed side-effecting tool calls are never replayed implicitly after a provider/network failure.
5. Validation evidence is reusable only when command, environment, Git head, feature flags, and expected artifact identity match exactly.
6. Compaction cannot pass when critical decisions, constraints, file references, tool evidence, or truncation receipts disappear.
7. Stable Rust/Tokio remains the default until a structured-runtime candidate wins the existing promotion gate.
8. All additions are feature-gated or independently removable; no big-bang runtime replacement.
9. Clean-room provenance is recorded in this plan and `tasks/todo.md`. Upstream implementation materials are not used during coding tasks.
10. Because the worktree is shared and dirty, tasks use review checkpoints rather than commits unless the user explicitly requests commits.
11. Interoperability facts may be independently re-derived when exact compatibility requires them: ABI byte layouts, wire-field ordering, hostcall names, payload shapes, version constants, and feature matrices. Record the interface source/probe and reproduce only the minimum functional contract; do not lift an upstream header, schema file, test suite, or distinctive organization wholesale.
12. Distinctive heuristics, risk formulas, scoring systems, routing rules, and decision logic remain independently HSM-designed. Do not transcribe and cosmetically adapt upstream protected logic; define HSM requirements, write behavioral tests, and implement a separate design.

## Phase 0 — Correctness prerequisites exposed by the clean-room audit

### Task 0A: Make structured-runtime status truthful

**Objective:** Stop advertising in-memory capability probes as production-owned worker execution.

**Files:**
- Modify: `src/company_os/structured_runtime.rs`
- Modify: `src/company_os/asupersync_region.rs`
- Test: existing structured-runtime tests plus a new `structured_runtime_reports_worker_wiring_truthfully`

**TDD:** First assert `worker_dispatch_wired=false`, `durable_regions=false`, and `owned_child_cleanup=false` for the current implementation. Implement the truthful capability fields without removing the existing experimental probe. Promote these fields only in Task 19 after the real worker path is wired.

### Task 0B1: Make event sequence allocation race-safe

**Objective:** Ensure concurrent task/run event writers cannot collide or silently lose proof-affecting events.

**Files:**
- Create: migration adding parent-owned sequence counters
- Modify: `src/company_os/execution_log.rs`
- Modify: `src/company_os/run_execution_events.rs`
- Test: SQLx concurrent-append tests

**TDD:** Reproduce concurrent `MAX(seq)+1` collisions; replace them with `UPDATE ... SET next_event_seq=next_event_seq+1 RETURNING next_event_seq` on the stable task/run parent; preserve tenant binding and make the canonical append APIs propagate allocation/insert failures.

### Task 0B2: Propagate proof-event failures through worker lifecycles

**Objective:** Remove the legacy fire-and-forget boundary from proof-affecting dispatch, tool, terminal, blocker, and human-gate events without conflating it with sequence-counter correctness.

**Files:**
- Modify the proof-event callers in `src/company_os/execution_controller.rs`, `http_worker.rs`, `http_api.rs`, `http_tasks.rs`, `rlm_repl.rs`, `external_adapter.rs`, and `scenario_lab.rs` only where required by call-graph inspection
- Test: database-failure propagation and terminal-ordering regressions

**TDD:** Force event persistence failures at each lifecycle boundary. Dispatch must fail before spawning when its start receipt cannot persist; stream/tool failures must reach the owning worker; successful terminal state must not commit before its terminal proof event; detached failure paths must persist an explicit failed outcome or structured error rather than silently discard `Result`. Move primary mutation plus receipt into one transaction where a post-commit error would otherwise expose success without proof.

### Task 0C: Close canonical tool-execution bypasses

**Objective:** Ensure remote workers and parallel batches cannot bypass the full ToolRegistry policy/timeout path.

**Files:**
- Modify: `src/tools/registry.rs`
- Test: timeout, batch-policy, checkpoint, and cancellation regressions

**TDD:** Prove the current parallel batch shortcut can call `tool.execute` without the complete canonical gate and that the registry timeout field is unenforced. Route every child through one canonical execution function; enforce deadline/cancellation and preserve per-call idempotency/checkpoints.

## Phase A — Proof-aware validation broker

### Task 1: Canonical validation-request identity

**Objective:** Produce a deterministic SHA-256 identity for a validation request without consulting the database or filesystem.

**Files:**
- Create: `src/company_os/validation_broker.rs`
- Modify: `src/company_os/mod.rs`
- Test: inline `src/company_os/validation_broker.rs` tests

**Step 1: Write failing tests**

Add tests that reference the wished-for API:

```rust
#[test]
fn request_fingerprint_is_independent_of_environment_and_flag_insertion_order() {
    let left = request_with_order([("B", "2"), ("A", "1")], ["beta", "alpha"]);
    let right = request_with_order([("A", "1"), ("B", "2")], ["alpha", "beta"]);
    assert_eq!(validation_request_fingerprint(&left).unwrap(), validation_request_fingerprint(&right).unwrap());
}

#[test]
fn request_fingerprint_changes_when_git_or_artifact_identity_changes() {
    let base = request();
    assert_ne!(validation_request_fingerprint(&base).unwrap(), validation_request_fingerprint(&with_git_head(&base, "next")).unwrap());
    assert_ne!(validation_request_fingerprint(&base).unwrap(), validation_request_fingerprint(&with_artifact_hash(&base, "different")).unwrap());
}
```

**Step 2: Verify RED**

Run:

```bash
CARGO_INCREMENTAL=0 bash scripts/cargo-reliable.sh test validation_request_fingerprint --lib
```

Expected: compile failure because the validation-broker API does not exist.

**Step 3: Implement the minimal domain API**

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationRequestIdentity {
    pub schema_version: String,
    pub validation_kind: String,
    pub argv: Vec<String>,
    pub command_class: String,
    pub cwd: String,
    pub git_head: String,
    pub workspace_fingerprint: String,
    pub dependency_fingerprint: String,
    pub toolchain_fingerprint: String,
    pub feature_flags: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub policy_fingerprint: String,
    pub validator_version: String,
    pub external_snapshot_fingerprints: BTreeMap<String, String>,
    pub artifact_schema: Option<String>,
    pub artifact_hash: Option<String>,
}

pub fn validation_request_fingerprint(request: &ValidationRequestIdentity) -> Result<String, serde_json::Error> {
    // Reject empty required fields, sort/deduplicate feature flags, serialize a
    // private canonical view, and hash the bytes with SHA-256.
}
```

**Step 4: Verify GREEN**

Run the focused filter, then `cargo fmt --all -- --check` and `git diff --check`.

### Task 2: Persist company-scoped validation claims

**Objective:** Separate mutable coordination, immutable attempt history, and reusable terminal proof.

**Files:**
- Create: `migrations/20260713220000__validation_leases_and_proofs.sql`
- Modify: `src/company_os/validation_broker.rs`
- Test: inline SQLx tests in `src/company_os/validation_broker.rs`

**Step 1: Write failing SQLx tests**

Cover:

- a task/run from another company cannot be attached;
- only one current claimant generation exists for `(company_id, proof_key)`;
- expired claims do not block a new claim;
- stale generations cannot publish proof;
- reusable proof requires a passed deterministic attempt plus non-empty artifact evidence;
- same-name drifted constraints/indexes are rejected by migration verification.

**Step 2: Verify RED**

Run the focused SQLx filter unrestricted against the local PostgreSQL URL. Expected: missing-table failures.

**Step 3: Add the schema**

Create three bounded surfaces:

```sql
company_validation_keys(
  company_id, proof_key, status, claimed_by, lease_expires_at,
  claim_generation, cancel_requested_at, heartbeat_at, updated_at
)
company_validation_attempts(
  id, company_id, proof_key, task_id, run_id, region_id, claim_generation,
  canonical_request, state, exit_code, failure_class, started_at, finished_at
)
company_validation_proofs(
  id, company_id, proof_key, attempt_id, outcome, input_fingerprint,
  command_fingerprint, environment_fingerprint, policy_fingerprint,
  validator_version, output_digest, artifacts, reusable, reusable_until,
  source_task_id, source_run_id, created_at
)
```

Use composite tenant FKs, exact-definition migration checks, a primary/unique coordination key on `(company_id, proof_key)`, and append-only proof protection. A mutable key never serves as proof by itself.

**Step 4: Verify GREEN**

Run focused SQLx tests serially.

### Task 3: Atomic claim, heartbeat, proof, failure, and reuse operations

**Objective:** Implement race-safe validation coordination with explicit outcomes.

**Files:**
- Modify: `src/company_os/validation_broker.rs`
- Test: inline SQLx concurrency/rollback tests

**Step 1: Write failing tests**

Tests must prove:

- concurrent equivalent requests yield exactly one current claimant generation;
- waiters receive `Busy`, then `Reused` only from an exact, passed, unexpired proof;
- wrong owners or stale generations cannot heartbeat, finish, cancel, or publish proof;
- receipt failure rolls back state transitions;
- stale claims become `expired` before replacement;
- database failures propagate instead of returning `Busy`/empty success.

**Step 2: Verify RED**

Run `test validation_broker::tests --lib -- --test-threads=1` unrestricted.

**Step 3: Implement operations**

```rust
pub enum ClaimOutcome {
    Acquired(ValidationAttempt),
    Reused(ValidationProof),
    Busy(ValidationKey),
}

pub async fn acquire_validation_claim_tx(...)
pub async fn heartbeat_validation_claim_tx(...)
pub async fn complete_validation_claim_tx(...)
pub async fn fail_validation_claim_tx(...)
```

Lift HSM's existing paused-tool `claim_generation` fencing pattern from `tool_catalog.rs`. Use one transaction per operation, exact row-count guards, `FOR UPDATE`, and governance/run events in the same transaction. Failed, cancelled, timed-out, mutating, network/DB/time-dependent, secret-dependent, or incompletely fingerprinted validations are non-reusable by default.

**Step 4: Verify GREEN and refactor**

Run focused tests, then the Company OS module tests.

### Task 4: Governed HTTP and ToolRegistry surfaces

**Objective:** Let authenticated agents acquire and complete validation work without bypassing policy.

**Files:**
- Modify: `src/company_os/validation_broker.rs`
- Modify: `src/company_os/http_api.rs`
- Create: `src/tools/company_validation_tools.rs`
- Modify: `src/tools/mod.rs`
- Modify: `src/tools/registry.rs`
- Test: Rust HTTP/auth/tool descriptor regressions

**Step 1: Write failing tests**

Require:

- principal token authentication and `company_os:validation` delegation when enforced;
- company-bound task identity;
- database mutation ToolRegistry classification;
- no environment values or secrets in public projections;
- 409 for a busy claim, 200 for reuse, 201 for acquisition;
- governance receipt origin is `system`.

**Step 2: Verify RED**, then implement these routes:

```text
POST /api/company/companies/{company_id}/validation/claims
POST /api/company/companies/{company_id}/validation/claims/{claim_id}/heartbeat
POST /api/company/companies/{company_id}/validation/claims/{claim_id}/complete
POST /api/company/companies/{company_id}/validation/claims/{claim_id}/fail
GET  /api/company/companies/{company_id}/validation/claims
```

Register matching `company_validation_*` tools and verify GREEN.

### Task 5: Integrate validation claims with automation and eval evidence

**Objective:** Use claims to serialize expensive validation and reuse exact proof artifacts.

**Files:**
- Modify: `src/company_os/eval_harness.rs`
- Modify: `src/company_os/http_api.rs`
- Modify: `scripts/cargo-reliable.sh` only if a portable broker hook is justified
- Modify: `docs/EVAL_AND_META_HARNESS.md`
- Test: focused claim/reuse/stale-proof integration regressions

**Steps:** Write RED integration tests; add claim acquisition before expensive validation; attach artifact hashes after success; reject proof reuse across Git/environment/feature drift; verify focused and full suites.

## Phase B — Durable branchable dialogue storage

### Task 6: Define the HSM dialogue event contract

**Objective:** Replace mutable whole-session assumptions with append-only typed events.

**Files:**
- Create: `crates/hsm-core/src/dialogue_event.rs`
- Modify: `crates/hsm-core/src/lib.rs`
- Test: inline serialization/tree-validation tests

**Contract:** Header, user message, assistant message, tool call, tool result, model change, compaction, branch summary, label, and custom receipt. Every event has `event_id`, optional `parent_id`, monotonically assigned sequence, timestamp, company/thread identity, and payload hash.

Never serialize provider API keys. Store credential references only; treat the current serializable `ProviderConfig.api_key` as a migration defect to close before enabling the new store.

**TDD:** First tests cover stable serialization, closed parent links, branching, duplicate IDs, and cross-thread parent rejection. Then implement minimal types and validators.

### Task 7: Segmented append log with checksum/index recovery

**Objective:** Persist large sessions with bounded startup and explicit corruption recovery.

**Files:**
- Create: `src/company_os/dialogue_store.rs`
- Modify: `src/company_os/mod.rs`
- Test: inline temp-directory property/regression tests

**Requirements:** bounded segment size; length-prefixed or NDJSON frames; CRC/checksum plus previous-event and payload SHA identity; sparse offset index; per-session lock; atomic manifest/checkpoint replacement; missing-index rebuild; incomplete-tail truncation; mid-segment corruption quarantine; no symlink traversal; bounded frame reads; exact active-head/window restoration.

**Verification:** RED each recovery case before implementation; run store tests and `cargo test dialogue_store --lib`.

### Task 8: Migrate existing Console/coder sessions with rollback

**Objective:** Dual-read/append new dialogue stores without losing existing JSON sessions.

**Files:**
- Modify: `src/coder_assistant/session.rs`
- Modify: `web/company-console/app/lib/agent-chat-server.ts`
- Create: `src/company_os/dialogue_migration.rs`
- Test: migration, fallback, and rollback tests

**Requirements:** source count/hash verification, migration receipt, original retained until verification, stale sidecar fallback, operator-visible degraded state.

### Task 9: Branch, fork, resume, and rewind APIs

**Objective:** Make alternate reasoning/work branches first-class without corrupting the canonical task ledger.

**Files:**
- Modify: `src/company_os/dialogue_store.rs`
- Modify: `src/company_os/http_api.rs`
- Modify: Console run/thread UI files
- Test: branch isolation and resume conformance

**Requirements:** branch only from an existing committed event; active-leaf selection; fork as a new store with provenance; rewind only changes active leaf; materialization excludes all state after the branch point; Company OS task/run records remain canonical; thread loads are company/principal scoped and use the most recent bounded turns in chronological order.

## Phase C — Semantic compaction and exact resume

### Task 10: Semantic marker inventory and quality scorer

**Objective:** Fail compaction when essential operational evidence is lost.

**Files:**
- Create: `src/lcm/semantic_quality.rs`
- Modify: `src/lcm/mod.rs`
- Modify: `src/eval/trace.rs`
- Test: inline marker/loss/coverage tests

**Markers:** task objective, file reference, decision, constraint, tool result, governance receipt, handoff fact, interruption, truncation receipt.

**Verdicts:** `pass`, `degraded`, `fail`; no expected markers must be explicit `not_applicable`, never an automatic perfect score.

### Task 11: Compaction admission gate and receipts

**Objective:** Admit a compacted summary only after semantic-quality verification.

**Files:**
- Modify: `src/lcm/mod.rs`
- Modify: `src/lcm/recall_tools.rs`
- Modify: `src/company_os/trace_store.rs`
- Test: missing-marker and storage-failure regressions

**Requirements:** preserve recent full turns; attach summary source IDs; emit loss report; fail closed on scorer/storage errors; retain rollback pointer to pre-compaction leaf.

### Task 12: Persisted tool-cycle checkpoints and transient resume

**Objective:** Resume after provider failure without replaying completed side effects.

**Files:**
- Modify: `src/personal/enhanced_agent.rs`
- Modify: `src/coder_assistant/agent_loop.rs`
- Modify: `src/company_os/http_worker.rs`
- Modify: `src/company_os/run_execution_events.rs`
- Test: deterministic provider-failure integration tests

**Requirements:** persist user turn, assistant tool call, stable session/turn idempotency key, tool claim, tool result (including call ID/name/status/duration), and next-provider-request boundary separately; retry only an incomplete provider request; reuse idempotency keys; never remove or re-execute a completed tool result; ambiguous destructive in-flight claims require reconciliation/human action; emit a resume receipt. A stream EOF without a provider finish marker is incomplete, not success.

**2026-07-17 wiring audit:** `tool_cycle_resume.rs` is currently not invoked by production code. `http_worker` can only observe `runtime_control` `tool_start`/`tool_complete` events after `agent.handle_message` returns; that broadcast is not durable and cannot establish a pre-side-effect `ToolClaim`. `run_execution_events` is an ordered durable envelope but is Console-readable, so it must not contain resumable raw tool arguments; `EnhancedPersonalAgent`/`ToolRegistry` has neither a Company OS journal sink nor a stable `CycleKey`, and generated tool calls currently leave `idempotency_key=None`. Do not wire this through the broadcast monitor or the public run-event stream. The safe integration begins with a private, tenant/run-bound append/load journal (sealed arguments or only opaque durable references) plus an awaited, fail-closed registry pre-execution hook injected only on the Company OS worker path; it must persist assistant-call, claim, and result boundaries separately, with a redacted public receipt projection, provider start/finish at the actual provider boundary, and crash/reconciliation regressions before enabling resume.

**2026-07-17 private-journal foundation:** `20260717120000__private_tool_cycle_checkpoints.sql` and `tool_cycle_journal.rs` now provide a separate append-only journal with tenant/run/task composite foreign keys, per-cycle allocation, exact-record idempotency, AES-GCM encrypted full records, associated data bound to company/run/session/turn/sequence, and intentionally argument/output-free public metadata. The focused live-PostgreSQL journal test and six existing resume-core tests pass **7/7**. This is not yet live execution wiring: no tool/provider path may claim resume support until it awaits the private journal before every relevant boundary.

**2026-07-17 native boundary wiring:** `http_worker` now injects a `ToolCycleJournalRunScope` from the already-admitted Company OS company/task/run identity into the freshly initialized native worker registry; it does not derive authority from environment or model/tool payloads. The native loop derives stable `toolcycle:` identities from message/turn/tool/canonical parameters, binds each call before dispatch, records `ProviderRequestStart` before the actual `llm.chat` call, and records `ProviderFinish` only when the client reports an explicit provider terminal marker (Ollama final frame or cloud `finish_reason`). `ToolRegistry` rejects any unbound call while that scope is active; after authorization and immediately before `tool.execute`, it awaits encrypted assistant-call and claim records, then awaits the encrypted result record after execution. Result-persistence loss after a side effect becomes a non-replayable reconciliation error. Focused live-PostgreSQL integration **1/1** covers unbound rejection, encrypted call/claim/result ordering, no argument leak in public metadata, unmatched provider start → a planner-level incomplete marker, explicit finish → complete provider plan, and injected post-side-effect journal loss → non-replayable reconciliation. The core journal/resume suite is **7/7** and stable identity is **1/1**. Lease-gated crash recovery landed in the same worker: admission happens before identity-bearing prompt/trace construction; an explicit stale-only request atomically preserves `run_id`/`native_session_id`, rotates `dispatch_generation`, resets only the snapshot generation, and appends a redacted `execution_recovered` receipt. Fresh duplicates never reclaim. Heartbeat, live receipts, native/RLM terminal settlement, and running terminal expiry are fenced on the current generation; completed terminal retries remain exact-idempotent. The recovered registry scope uses the persisted session, so a completed destructive result is returned without a second tool invocation. Live PostgreSQL evidence: recovery core **3/3**, native-worker group **31/31**, RLM terminal group **4/4**, private tool-cycle integration **1/1**. Provider-level restart remains explicitly open as **Task 12C / `hsm-exact-provider-turn-recovery-e4q`**: current checkpoints do not contain encrypted accepted provider responses or enough continuation state to replay a finished provider turn without a second request, and they do not gate the provider call on a destructive in-flight claim. More fundamentally, an unmatched durable start cannot prove whether an external provider completed before a crash, so automatic restart requires a provider idempotency/retrieval contract; otherwise the outcome must be reconciliation-required rather than blindly retried. Non-native/provider-adapter recovery remains open too.

**2026-07-17 Task 12C core:** the private journal now has typed encrypted `ProviderDispatchIntent` and `ProviderAcceptedResponse` records. A broker capability is either `reconcile_only` or `idempotency_and_retrieval`; only the latter yields a broker `retrieve_or_retry` decision when an accepted response is absent. An accepted encrypted response yields `replay_accepted_response` with no second provider call, even when the broker itself is reconcile-only. Legacy raw start/finish records remain reconciliation-required because they lack both capability and replayable response. Public metadata exposes only record kind, turn, capability, and encrypted-presence flags. A non-no-op recovery now appends a durable private `ProviderResumeReceipt` before any recovery action; its public projection is a bounded decision string only and excludes operation IDs, idempotency keys, prompts, and accepted responses. Evidence after this addition: broker **2/2**, resume planner **9/9**, private journal **2/2** live PostgreSQL, registry integration **1/1** live PostgreSQL, plus `cargo check --lib`, fmt, diff, red-squigglies, bead lint, and dependency-cycle checks. No current Ollama/OpenRouter adapter is promoted to the new capability yet.

**Task 12C correction:** the earlier “explicit finish → complete provider plan” wording describes the pre-Task-12C marker-only planner and is superseded by the typed-record rule above. A raw legacy finish alone is no longer replayable completion because it contains no encrypted accepted response; it requires reconciliation.

**Task 12C native guard:** before every native worker provider call, `EnhancedPersonalAgent` now loads the private cycle decision through `ToolRegistry`. A new cycle proceeds; legacy/raw ambiguity stops before `llm.chat`; broker replay/retrieve decisions also stop until a certified adapter consumes them. Focused registry integration remains live-PostgreSQL **1/1** after this wiring. This is intentionally conservative: existing Ollama/OpenRouter routes are not trusted recovery transports.

**2026-07-17 Task 12C native accepted-response bridge:** the native loop now records a typed encrypted reconcile-only dispatch intent before `llm.chat`, stores the explicit terminal response before consuming it, and writes its finish marker afterward. A crash after the accepted-response record replays that exact private text into the existing continuation path without an outbound provider call; a crash before it remains reconciliation-required. Reconcile-only Company OS turns have one attempt even in-process, so an EOF, timeout, or empty response cannot trigger the legacy turn-zero retry. The live registry integration proves the typed native record/replay and redaction path; enhanced-agent contracts are **5/5**. This does **not** promote Ollama/OpenRouter: `retrieve_or_retry` still requires a separate documented and attested idempotency-plus-retrieval adapter, and recovered full-worker crash-matrix evidence remains pending.

**2026-07-17 Task 12C crash-boundary matrix:** a live-PostgreSQL fake-provider matrix now proves the private-journal decisions at six boundaries: before dispatch → no operation; intent-only and provider-complete-before-response → reconciliation with zero transport calls; accepted response before terminal and terminal before tool claim → exact replay with zero transport calls; accepted response plus completed destructive tool → replay while the same cycle plans `ReuseCompletedResult`. The matrix is **3/3** with the existing broker cases. It validates the broker/journal contract, not a full recovered `http_worker` process; that end-to-end fixture and any retrieval-capable production adapter remain open.

**2026-07-17 Task 12C reclaimed-native integration:** the real stale-lease reclaim fixture now reopens the authoritative run and its original private session, proves the completed destructive tool remains unexecuted, then persists and replays a typed encrypted reconcile-only provider response through that same reclaimed registry. The scoped public checkpoint projection contains the resume receipt but neither response nor provider key. Evidence: live PostgreSQL **1/1** (`native_reclaim_reopens_same_private_session_and_reuses_completed_tool_result`). This is a recovered run/session integration, not a full `http_worker` process crash/restart harness or a retrieval-capable provider promotion.

**2026-07-18 Task 12C fresh-agent process-boundary continuation:** the native worker now constructs its private journal scope through one helper bound solely to the lease-admitted company/task/run/session identity. A live-PostgreSQL regression creates a first worker's typed reconcile-only provider intent plus encrypted accepted `finalize_response`, expires its lease, reclaims the same run/session, then initializes a fresh `EnhancedPersonalAgent` and enters the actual `/agent` loop. It replays the durable response and finalizes without an LLM/provider call; public checkpoint metadata contains the bounded resume receipt but neither response nor provider key. Evidence: native-worker group **36/36**, provider recovery **4/4**, resume planner **9/9**, `cargo fmt --check`, scoped diff check, and red-squigglies. Current Ollama/OpenRouter adapters remain `reconcile_only`; a documented, independently attested idempotency-plus-retrieval adapter is still required before any automatic retrieve/retry can be promoted.

**2026-07-18 Task 12C provider-contract audit:** a recoverable dispatch intent now retains the exact opaque retry payload alongside its operation ID and idempotency key inside the existing encrypted private journal. Resume accepts legacy records through Serde defaulting but keeps an idempotency-capable record with no exact payload at `requires_reconciliation`; it cannot reach automatic recovery. The candidate-transport contract receives the payload only after the planner's capability and journal checks, and public metadata remains redacted. Fresh evidence: resume planner **10/10**, live-PostgreSQL provider-recovery **3/3**, and live-PostgreSQL journal redaction **1/1**; fmt, diff check, and red-squigglies passed. Public AWS Bedrock asynchronous-inference documentation now supplies a candidate future interface (`clientRequestToken` non-duplication plus invocation status lookup), recorded in `docs/company-os/PROVIDER_RECOVERY_CONTRACTS.md`; no AWS adapter, credential configuration, or provider promotion is claimed because exact authenticated output-object readback and adapter-specific evidence remain absent.

## Phase D — Typed worker protocol and external coding lane

### Task 13: Unified worker event protocol

**Objective:** Normalize lifecycle, text/thinking deltas, tool input deltas, tool results, compaction, abort, and terminal outcomes.

**Files:**
- Create: `crates/hsm-api-contract/src/worker_events.rs`
- Modify: Rust worker/Console stream adapters
- Test: serialization, ordering, bounded-input, and terminal conformance

**Requirements:** protocol-major negotiation; `hello/capabilities`, `run.start/accepted`, sequenced event, `tool.request/result`, cancel/cancelled, heartbeat, ack, and terminal frames; company/task/run/attempt identity on every frame; monotonic sequence with gap/conflicting-duplicate rejection; stable correlation IDs; complete final tool arguments; frame/stream/queue caps and producer backpressure; start/idle/absolute deadlines; EOF before terminal is failure; exactly one terminal event; redacted public projection.

### Task 13A: Durable Company OS agent coordination channel

**Objective:** Provide IRC/mail-style direct, group, thread, presence, delivery, and acknowledgement semantics without creating a second task or authority system.

**2026-07-18 authenticated E2E evidence:** A fresh current-migration local PostgreSQL database and local Ollama worker proved the full owner-cookie path. The verified AgentChat worker run `cb266713-5b07-4e73-ad5c-01abe47af9c6` emitted exactly one compact named `agent-chat` channel handoff for task `20e349c9-de59-4294-998d-5198618ab448`; its durable sender is the authenticated `operator`, its idempotency key is `agent-chat-worker-handoff:cb266713-5b07-4e73-ad5c-01abe47af9c6`, and the same ledger contains `authored_channel_send`. No transcript or tool payload was projected. The first local-model attempt failed closed because no tool evidence was produced; it is not counted as success. That run also exposed a server-auth omission for task-scoped URLs (the wrapper recognized only `/companies/:id/...`), so `/api/company/tasks/:id/...` now forwards the bound HttpOnly principal only on the exact Company OS origin; a second E2E proved authenticated task-create/context/checkout/spawn/note receipts and the same authenticated durable handoff. Browser interaction proof remains unavailable without Chromium, and legacy authority retirement remains the dependent bead `hsm-legacy-agent-communication-retirement-and`.

**2026-07-18 completion evidence:** The legacy retirement bead is closed: the in-memory hub/RooDB is isolated to its explicit visual-simulator compatibility boundary and has a condition-based retirement note. A real local Chrome browser run now proves `/workspace/coordination` renders keyboard-native channel selection plus bounded presence, acknowledgement, durable-send, and hide-visibility controls; the controlled local Company API asserts every request shape, while the authenticated owner-cookie/live-PostgreSQL E2E remains the authorization proof. The browser run has no external requests, no console errors, and no mobile horizontal overflow. Evidence: browser **1/1**, Console contract **1/1**, TypeScript check, and production build; existing live PostgreSQL channel **16/16** and authenticated AgentChat E2E remain current. Task 13A is complete.

**Files:**
- Create: migration plus `src/company_os/agent_channel.rs`
- Modify: `crates/hsm-api-contract/src/worker_events.rs`, Company OS HTTP/tool surfaces, AgentChat, and Console
- Test: SQLx concurrency/tenant tests plus bounded delivery, replay, acknowledgement, and authorization tests

**Requirements:** Company OS principal identity only; company/task/run/attempt scope on every envelope; Bead ID as the canonical work-thread correlation key; direct, named-channel, task-thread, and bounded broadcast targets; append-only message events; idempotent send; monotonic per-thread sequence; delivery cursor; explicit acknowledgement and overdue-ack evidence; durable reconnect/replay; bounded body and attachment references; no raw attachment blobs or credentials in messages; retention/redaction policy; rate and queue caps; presence/heartbeat is advisory and expiring; every send, delivery, acknowledgement, moderation, and retention action emits a governance receipt. Beads remains task/dependency authority, dialogue storage remains conversation authority, and the agent channel is a coordination projection only. The legacy in-memory communication hub and best-effort RooDB insert are non-authoritative compatibility surfaces until replaced.

**Clean-room constraint:** Do not use or analyze `mcp_agent_mail` implementation materials. The repository's rider excludes OpenAI/Anthropic agents. Implement from this HSM contract and general messaging concepts only.

### Task 14A: Native Git/`jj` workspace and file-lease isolation

**Objective:** Give each coding agent an owned edit surface with equivalent Git and Jujutsu behavior, while preventing concurrent agents from silently overwriting each other.

**Files:**
- Create: `src/company_os/vcs_backend.rs`, `src/company_os/workspace_leases.rs`, and a company-scoped lease migration
- Modify: ToolRegistry Git tools, worktree planning, task checkout, external worker adapter, run receipts, and Console conflict surfaces
- Test: Git/`jj` differential fixtures, SQLx lease concurrency, symlink/pathspec, stale-owner, and conflicting-edit regressions

**Requirements:** typed `VcsBackend` with Git and `jj` implementations; repository/workspace identity independent of machine-local absolute paths; no option/refspec injection; effective remote destination authorization; isolated worktree/workspace root per run; company/task/run/agent/generation-bound file leases; exact repository-relative normalized paths; Git-compatible pathspec and case behavior where Git is authoritative; symlink and sparse-checkout containment; exclusive/shared/advisory modes; atomic acquire/renew/release/expiry; successor-safe fencing; lease conflict receipts; changed-file proof bound to VCS head/change ID and run; no hook, local marker, or VCS metadata grants authority by itself. Hooks may warn or block locally, but Company OS leases and receipts remain authoritative.

**Mandatory dedicated-user containment gate (`hsm-e3q`):** a trusted broker runs as a dedicated non-login macOS user and exclusively owns mode-0700 managed repositories, VCS metadata, staging roots, content-publication parent, and pinned executables. Its Unix-socket protocol accepts scoped IDs and capabilities only—never caller paths—and verifies peer credentials, exact capability scope/status, ownership, and permissions. Registered repositories are imported into broker-managed mirrors; Git uses broker-private external Git/common/index state and `jj` uses a broker-private working copy/store. `.git` and `.jj` are never exposed in agent-writable content. Complete content roots are published atomically beneath the broker-owned parent. Broker children run under exact-path/no-network/no-unapproved-child Seatbelt as defense in depth. Missing broker, identity drift, permission drift, or protocol failure has no direct-execution fallback. Existing facade/quarantine logic is adaptation/recovery only, never the security boundary. Closure requires deterministic and high-iteration real-command races over rename, `RENAME_SWAP`, unlink, symlink, hardlink, chmod, ABA restoration, every Git/`jj` authority path, executable replacement, poisoned nested repositories, pre-opened attacker descriptors, descendant sandbox escape, wrong peers/capabilities, and prepare/execute/publish/ledger crash boundaries. Proof binds the broker-private staging digest and VCS identity, not the editable export tree.

### Task 14B: Collision-safe Hashline Editing

**Objective:** Let coding models identify edit locations with compact line anchors and emit only changed content while rejecting every stale, ambiguous, collided, or unauthorized mutation atomically.

**Bead:** `hsm-io9`, blocked by the authoritative file-lease bead `hsm-agent-file-leases-vnz`; the external coding-worker bead depends on `hsm-io9`.

**Files:**
- Create: a native Hashline snapshot/edit module and focused fixtures/benchmark harness
- Modify: ToolRegistry file-read/edit tools, external coding-worker adapter, changed-file proof/receipts, and Console conflict refresh surfaces
- Test: deterministic unit/property tests, governed workspace/lease integration, concurrent edit races, and comparative editing benchmarks

**Requirements:** a read returns a bounded versioned snapshot containing the normalized repository-relative path, declared encoding/newline policy, workspace/repository generation, successor-safe lease fence, full domain-separated file digest, and deterministic line-number plus adaptive unique hash prefixes. Short anchors are efficient locators, never authority: the full digest, live mutation capability, exact file identity, workspace generation, and lease fence must all revalidate immediately before mutation. Support replace-range, insert-before/after, and delete without echoing unchanged source. Reject stale snapshots, missing anchors, duplicate/ambiguous anchors, forced prefix collisions, lease loss, path/symlink drift, ABA replacement, unsupported encoding, oversized output, and partial range validation with no write. Successful edits preserve the declared text policy, publish atomically, and emit changed-file proof plus a bounded governance receipt. Cover Unicode, invalid UTF-8 policy, CRLF/LF, empty lines/files, EOF ranges, duplicate lines, collision-prefix expansion, concurrent writers, crash boundaries, and deterministic refresh receipts. ToolRegistry is the only mutation path; no silent direct `str_replace` fallback may bypass a Hashline conflict. Benchmark output tokens, first-attempt application rate, latency, and failure classes against the current editing methods on reproducible local fixtures; third-party percentage claims are hypotheses until reproduced.

### Task 14: Sandboxed external coding-worker adapter

**Objective:** Run an arbitrary RPC/ACP coding worker under Company OS governance.

**Files:**
- Create: `src/company_os/coding_worker_adapter.rs`
- Modify: `src/company_os/external_adapter.rs`
- Modify: ToolRegistry and Console configuration surfaces
- Test: fake NDJSON worker E2E tests

**Requirements:** Task 13A channel and Task 14A VCS/file-lease contracts are prerequisites; executable allowlist; isolated workspace; environment allowlist; no Company OS/provider credentials; one-time run token bound to company/run/agent/install/capabilities/expiry; transactional claim generation; bounded stdin/stdout/stderr; timeout/process-tree cleanup; cancellation; event translation; terminal reconciliation; deterministic attempt IDs; global/company/adapter/version/run kill switches. Every remote tool request re-enters the full ToolRegistry path with idempotency key `(run, attempt, tool_call_id)`; persisted results are returned on reconnect and never re-executed.

Harden all endpoints with the shared DNS-pinned SSRF guard, HTTPS for credential-bearing traffic, redirects off, vault references rather than raw headers, chunked-response caps, and redacted receipts. Schedule stale-run reconciliation rather than exposing it only as an operator POST.

### Task 15: Provider and streaming conformance matrix

**Objective:** Make provider differences observable without contaminating the agent loop.

**Files:**
- Modify: `src/llm/streaming.rs`
- Modify: `src/llm/client.rs`
- Create: `tests/provider_streaming_conformance.rs`
- Modify: provider docs/evidence manifests

**Requirements:** UTF-8 chunk tails; cumulative partial tool JSON; usage accounting; thinking separation; abort; retry-after handling; VCR/redaction checks; no provider-specific branching in business logic.

## Phase E — Extension trust and structured runtime

### Task 16: Extension manifest and trust lifecycle

**Objective:** Add company-scoped `pending → acknowledged → trusted → killed` lifecycle without granting ambient authority.

**Files:**
- Create: migration and `src/company_os/extension_trust.rs`
- Modify: governance API/Console controls
- Test: tenant, role, kill-switch, and audit regressions

**Requirements:** immutable extension ID/version/hash; publisher/signature/provenance; requested and granted capabilities stored separately; `staged → reviewed → trusted` plus `quarantined|disabled|revoked`; operator acknowledgement; global/company/extension/version/run kill switches; generation epoch checked before every invocation; active-run cancellation/drain; no trust inferred from installation. Use a detached signature or hash canonical manifest bytes with signature/checksum fields excluded; reject unsigned production artifacts, tampering, unknown signers, and schema drift.

### Task 17: Capability host boundary

**Objective:** Route extension tool/exec/http/session/UI/event requests through typed capabilities.

**Files:**
- Create: `src/company_os/extension_host.rs`
- Integrate existing ToolRegistry, outbound URL guard, sandbox provider, dialogue store, and governance receipts
- Test: deny-by-default and escape negative tests

**Requirements:** no direct filesystem/network/process access; command mediation; quotas; response caps; per-extension policy; prompt batching only for UX, never authorization; fail-closed unknown capability. Wasm execution must have fuel, epoch interruption, store memory/table/instance limits, bounded request/response pointers, async deadline, and no ambient env/fs/network.

### Task 18: Optional JS/TS compatibility runtime

**Objective:** Add an embedded or isolated JS runtime only if a concrete extension corpus justifies it.

**Files:** new optional crate/feature chosen after threat-model review
- Test: memory/time limits, module allowlist, hostcall-only effects, shutdown, and differential behavior

**Promotion gate:** no default enablement until security, compatibility, memory, and latency evals pass. Prefer out-of-process isolation if it meets the latency budget.

### Task 19: Structured runtime candidate upgrade

**Objective:** Compare the current owned-region runtime with a current `asupersync` adapter without raising the default toolchain floor.

**Files:**
- Create isolated workspace crate if nightly remains required
- Modify: `src/company_os/asupersync_region.rs`, `structured_runtime.rs`
- Test: cancellation tree, orphan prevention, deadlines, backpressure, deterministic replay, compatibility fallback

**Promotion gate:** stable default remains until repeated held-out results improve cancellation correctness, memory, tail latency, or cost.

## Phase F — Swarm evidence, Console UX, and rollout

### Task 20: Proof-carrying multi-worker ledger

**Objective:** Extend authored work-package DAGs with progress, admission, replay, and incident evidence without default swarm fan-out.

**Files:**
- Modify: `work_package_api.rs`, `goal_graph.rs`, `run_execution_events.rs`
- Add schemas/tests for worker budget leases, progress SLOs, replay, and terminal synthesis

**Requirements:** bounded workers; dependency-aware admission; DRI/verifier separation; per-worker budget; evidence-required synthesis; explicit degraded/partial terminal states; Task 13A channel for durable assignment/coordination/acknowledgement; Task 14A workspace and file leases for edit ownership; no swarm scheduling decision may be inferred solely from presence or chat activity.

### Task 21: Operator Console controls

**Objective:** Expose sessions, branches, compaction quality, validation claims, external worker state, extension trust, and runtime kill switches as decision-oriented surfaces.

**Files:**
- Add Company Console pages/components and navigation mappings
- Test: accessibility, company scoping, no secret rendering, action confirmation, recovery messaging

#### Task 21A: Console diff renderer (`hsm-075`)

Replace the current sample-only, hand-rolled `WorkspaceDiffReviewPanel` parser with the published Apache-2.0 `@pierre/diffs` React package. This presentation bead is immediately runnable and explicitly does **not** depend on or block `hsm-e3q`. Lazy-load the renderer/worker on the review route; support bounded locally supplied unified patches, unified/split layouts, syntax highlighting, file navigation, statistics, line selection, invalid/empty states, and large-patch virtualization. Preserve attribution/SBOM evidence, accessibility, Company Console styling, and measured bundle/performance budgets. Do not vendor the DiffHub application, branding, personas, or patch proxy, and do not add any network, filesystem, approval, or governance authority.

**2026-07-17 implementation evidence:** The Console now uses Apache-2.0 `@pierre/diffs` 1.2.12 only on `/workspace/review`, accepts a bounded local 512 KiB UTF-8 patch, starts empty, and keeps the deterministic fixture test-only. Every visible `diff --git` section must independently have headers and a hunk; invalid or empty input remains a local explanatory state. The panel partitions valid local patch sections for keyboard-accessible file navigation, delegates unified/split rendering, syntax highlighting, controlled local line selection, and virtualized hunk metrics to `PatchDiff`, and resets selection when input or the active file changes. It exposes no fetch, URL, VCS, filesystem, approval, evidence, or mutation action; the former action controls remain disabled pending Task 21B's governed boundary. Provenance is recorded in `docs/THIRD_PARTY_NOTICES.md`. Focused model/contract/bundle checks and a production Console build pass. The emitted review-page glue is 4,261 gzip bytes and its review-route-only renderer chunk is 114,336 gzip bytes, below the automated 160 KiB renderer budget. A real-browser screen-reader/keyboard/contrast pass remains before the bead can close.

#### Task 21B: Governed diff review (`hsm-fle`)

After `hsm-075`, `hsm-io9`, and the durable coordination channel are complete, bind displayed patches to Company OS broker-produced repository/workspace generation, backend, commit/change identity, content digest, and changed-file proof. Convert selected ranges to collision-safe Hashline anchors backed by the full file snapshot digest; persist bounded tenant/task/run/attempt/agent/bead-scoped annotations with idempotent coordination delivery and authored governance receipts. Stale proof, lease/generation drift, revoked capability, tenant mismatch, missing artifact, and ambiguous anchors fail closed with refresh/reconciliation evidence. Comments, presence, URL line links, and UI state never grant mutation, task, verification, or promotion authority. Phase F depends on this governed surface, while the P0 VCS broker remains independent.

### Task 22: Performance and claim-integrity gates

**Objective:** Promote capabilities only from fresh, reproducible evidence.

**Files:**
- Create: benchmark/evidence contracts under `docs/company-os/evidence/`
- Modify: eval/meta-harness scripts and market-readiness gate
- Test: stale/no-data/correlation-mismatch claims fail closed

**Metrics:** verified artifact score, completion rate, time-to-first-event, wall time, peak RSS, tokens/cost, cancellation cleanup, duplicate side effects, resume latency, compaction preservation, trace/receipt completeness.

### Task 23: Final integration and rollback audit

**Objective:** Prove every program invariant and document independent rollback for every phase.

**Verification:** focused RED/GREEN evidence per task; `cargo fmt`; Rust check/full SQLx suite serialized; Console tests/TypeScript/build; static verifiers; drift guard; tracked and untracked whitespace checks; live fake-worker cancellation/recovery smoke. Update `tasks/todo.md`, operator guide, and durable lessons before marking the program complete.
