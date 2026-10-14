# Audit fix progress (stopped at usage limit, 2026-10-06 ~03:30)

Done: tern-video-block moved to ~/tern-video-block (881d942 black-frame fix, 2467878 .ts no longer routed to video; Tern plugin path repointed, needs reload).
Tern cockpit defects: 3ce67716 on fix/tern-cockpit-defects (unverified at runtime; PR #13 should rebase onto it).
SDK resolve_context: NOT committed (check_contract 46 ops OK, python test OK, node test step failed before commit).

Lane worktrees (/Volumes/HSMAuditBuildCache, all from main 2369440e, all stopped; rules in session scratchpad LANE_RULES.md):
- wt-audit-security (fix/audit-tenant-security): clean, no code. Design: R1 gate helper in http_ops.rs (platform principal or company_agent/human_membership token) on get_company/get_memory/list_memory + company_memory.rs export.md/edges/lineage/neighborhood/jsonld (also unbound); list_companies 401 for bare bearer breaks legacy callers (console eval-setup/classic/onboarding, claude-harness company_runner, attune start.sh, unbound MCP list). R2: erasure outbox (no FK) filled from company_blob_artifacts in delete tx, drained post-commit + retention tick; replace company_workbench_helper_versions_forbid_mutation with pg_trigger_depth()>1 OR NOT EXISTS(company) pattern (20260730090000); check RESTRICT FKs. R10: run from verified run-grant headers, else token's live agent_runs; reject contradicting flow.run_id.
- wt-audit-gss (feat/video-studio-gss): clean. Target = web/company-console OpenvidStudioPanel.tsx + app/lib/openvid-studio-model.ts; gss-lang@0.0.5 Apache-2.0 mount(canvas, source); reference ~/tern-video-block/remotion/entry.mjs GssScene.
- wt-audit-durable (feat/pi-durable-object): clean; OptChat spec partial in session scratchpad optchat_spec.md; OMP 56 DO design at JSONL line index 24.
- wt-audit-migrations, wt-audit-memory, wt-audit-ts, wt-audit-ledger, wt-desktop-audit (fork): check `git log 2369440e..` / `git status` in each.
- Not started: src-review port, orphaned main-checkout delivery work (after audit-delivery session's fix/audit-p0-slices lands).
Coordination: audit-delivery session owns R4/R12 + never-claimed external run; "Zeron parity" session installs the desktop app. Build hold requested by audit-delivery session (swap 8-11 GiB) — confirm lifted before cargo.

## Final lane statuses (all stopped, nothing committed on lane branches)
- migrations: a65ae6c8 snapshot of Codex authority work on codex/authority-boundaries-rest (migrations 20261001040000..090000 collide with main). Staged-only rename 20261001100000__trigger_delivery_state.sql -> 20261006010000 in wt-audit-migrations; facts: sqlx 0.8.6 no compile-time dup check; fresh DB fails on PK dup; dev DB fails VersionMismatch(20261001100000); provenance guard checks publication not order; trigger_delivery_state applied nowhere, nothing depends on it. Needs 5499 replay proof. shared-tree-doctor.mjs already detects dups but only CI runs it -> wire into local gate. Connector grant columns OK on dev DB (no fix needed).
- memory: uncommitted src/company_os/summary_tree.rs (merge-pairwise-v2 + fit_cover; 5/5 standalone rustc tests); callers chat_history.rs + agent_channel.rs still use removed first_sentence_excerpt/summary_char_limit. Idempotency race likely not real (FOR UPDATE). FORCE RLS consistent with recent migrations. zoom_summary_tx uses FOR UPDATE -> needs non-locking check for read-only zoom.
- desktop: governance call site present in a7daec61 (and b15d85e5, 12fc1276), lost in merges a84f6834 and 6b855a30; port `git show a7daec61 -- crates/harness/src/acp/mod.rs` call site near acp/mod.rs:6914 (native_action_contract hard-coded PermissionMediated).
- ts-clients: plan for D1/D2 = cache access token+expiry in refresh envelope, lockfile with stale recovery, reread on 401, delete only if refresh_token unchanged. Remove untracked node_modules symlinks in wt-audit-ts before reuse.
- ledger: nothing done; scratch DB _sqlx_test_ledger_base on 5499 may be half-built (drop before reuse); replay script in session scratchpad ledger/replay.sh.
- desktop cargo cache clone (cp -c -R company-os-desktop-ui-match-20261005 -> /Volumes/HSMAuditBuildCache/desktop-audit-target) was KILLED at its time limit: the target dir is partial — delete it and re-clone (or build fresh) before the desktop lane builds.
- wt-audit-srcreview (fix/audit-src-review-port @2369440e) created and clean; lane not started. Leftover broken checkout /Volumes/HSMAuditBuildCache/wt-audit-gss.broken (no unique files) can be deleted.

## Updates 05:15
- Tern cockpit defects: CANONICAL fix is feat/codebase-map 7a7c29b9 (PR #13; host half verified in an isolated Tern 0.5.0 daemon). fix/tern-cockpit-defects 3ce67716 is SUPERSEDED — do not merge it. Whoever commits the main checkout's dirty cockpit copy must take 7a7c29b9's version.
- company-os-sdk pin f1b663b was pushed by the user (origin/fix/client-defaults = f1b663b). The SDK's 11 dirty files (resolve_context) are still uncommitted.
- Lanes resumed 05:10 under a cargo hold until ~06:25 (peer root test run); builds then granted one lane at a time.

## Handoff 05:30-06:00
Session "Merge state cleanup" reported that, at the user's request, session "Fix this" took over all audit lanes (review, test, commit, merge). All 8 lanes stopped (no further commits/cargo) and per-lane handoff notes were sent to "Fix this". State at handoff:
- migrations: 1929fb02 (dup-version guard + hooks), 6f84d2af (review-delivery ON CONFLICT; sqlx test unrun); uncommitted rename, console task-owner fix (node 8/8), authority ports (reachable owner mig 20261006011000, gateway fence, policy_rules.rs) unbuilt.
- security: R1 written (TS callers verified; Rust unbuilt); R2-R8 not started.
- ts-clients: D1+D2 written, MCP npm test 235/235; D3-D12 not started.
- memory: v2 summary tree, zoom route + company_chat_history_zoom tool + MCP tool, 3 migrations; MCP 227/227; Rust unbuilt.
- desktop: c9dc3918 governance rewire, 4a1cab0e, ed23b018, 320d4522, b179323d (all unbuilt); uncommitted merge of 5cc54ecc with agent_groups.rs conflicts.
- gss: panel + model + tests (node 26/26, headless smoke); tsc unfinished.
- ledger: one unverified migration 20261006040000; inventory data in session scratchpad ledger/.
- pi-durable: early scaffold only; vitest pool runner timed out.
- Dup-migration rename replay proof INCOMPLETE (killed at 40 min, ~402 tables).

## Resumed 05:55 — split with "Merge state cleanup"/"Fix this"
- Theirs (verify/commit/merge): gss (f63f6a75 committed, 26/26, tsc clean), ts, migrations (+ the 2nd duplicate 20260927010000 vcs_broker vs memory_embedding fences from d117fbe1), desktop.
- Mine: security, memory, ledger, pi-durable, src-review (new: audit b0509102/d117fbe1 merges for dropped fixes + compile main).
- Only "Fix this" merges into main. Root-crate builds serialized via mkdir /Volumes/HSMAuditBuildCache/root-build.lock, not before 06:25.
- main = d117fbe1, UNCOMPILED (src-review-remaining merged without cargo check).
- CORRECTION 06:00: the merge actor is session "Merge state cleanup" (it had mis-signed as "Fix this"). Route lane SHAs to "Merge state cleanup". Its progress: feat/video-studio-gss f63f6a75 (26/26, tsc clean), fix/audit-ts-clients 159a2d59 (MCP 235/235). The real "Fix this" session owns uncommitted desktop model-picker work in external/company-os-desktop (installed in ~/Applications/Company OS.app).

## 10:05 resume
- "Merge state cleanup" merged into main before exiting: fix/audit-migrations (ba23d4bf; both duplicate versions renumbered, a4470a08 + guard 1929fb02), feat/video-studio-gss (b064f1a2), fix/audit-ts-clients (24b8e19a). main = 24b8e19a, 220 ahead of origin, unpushed, NOT yet compiled — coordinator check running.
- Src-review merge triage (b0509102/d117fbe1): NO dropped fix needs re-porting. Honcho fixes survived via rename to src/plugins/memory/honcho/*; every other dropped hunk targets deleted code (main.rs, hypergraphd, personal_agent, database.rs, gepa) whose logic was not re-homed. Follow-ups found:
  - src/bin/conductord.rs still POSTs to hypergraphd /apply_action and /tick, but hypergraphd was deleted → orphaned bin (feature ollama-provider).
  - src/bg_event.rs, src/snapshots.rs, src/main_snapshots.rs are no longer declared as modules (dead files; bg_event imports the removed RooDb).
  - src/bin/tui_codex_demo.rs:23-34 doesn't restore raw mode on setup error (demo only).
  - src/harness/experiment_gate.rs to_where_clause interpolates filter_field/filter_value into SQL unescaped — LATENT: no callers outside the module today.
- Lanes resumed under coordinator: security, memory, ledger, pi-durable, desktop (desktop returned from the exited session).

## 10:55
- main 24b8e19a did not compile (3 merge-integration errors). Fixed in 4a052966 (on fix/audit-src-review-port) and fast-forwarded main to it; `check --lib --bin hsm_console` passes (0 errors, 9 warnings). Tests not run on main yet.
- Lanes: memory (e4438665, 12f5362b, 5f50b47c, dc166336; building now), security (3fe33292 R1, 34126c88 R2, ec034740 R10, 48bb4e93 R11, merge 2c44aec0; +items 5-8, executable_plans trigger, human-token group allowlist pending), desktop (95703e36: governance rewire, Bots merge + governed 1:1, server-contract fixes, wallpaper; incognito/model hub being added within PARITY constraints; trial merge with 7a867884 clean), ledger, pi-durable.
- Root disk 2.7 GiB free (others' repo target 2.4G on root); build floor lowered to 2.5 GiB, jobs=2, one at a time.
- Desktop 772caf28: incognito chat (governed turn, no persistence, memory-writing tools refused client-side) + model hub (browse-only). PARITY rows updated. QUEUED server item for memory lane: agent-runs admission flag `meta.request_incognito` that strips memory-writing tools from the signed run grant (server-side guarantee).
