# B. Zeron desktop audit (read-only; no cargo run; evidence = git + reading diffs; audited 2026-10-06 ~02:15)
Paths: D = external/company-os-desktop (branch company-os), V = external/company-os-desktop-v0299.
Nothing below was compiled or run by me. "Codex says cargo check passed" claims are unverified.

## 0. Where work lives (the headline)
- origin/company-os = 8cde18bc. D is 2 commits ahead, UNPUSHED: 63241174 (artifacts/voice/preferences), b6748525 (rustfmt).
- D has 17 modified + 1 untracked file (workflow_story/surfaces.rs), +2530/-942 lines, UNCOMMITTED. Newest edits are timestamped
  Oct 6 01:23-01:42 (acp/mod.rs, governed_catalog.rs, runtime_policy.rs, agent_chat.rs, company.rs, agent_groups.rs, composer.rs,
  shell.rs). That is after the last install (~/Applications/Company OS.app binary, Oct 5 23:32), and after the last digest
  (48, Oct 5 20:33). So a session is probably still editing this tree, and the installed app does NOT contain those edits.
- V (company-os-update-v0.2.99, d3267ee5) is contained in origin/company-os (via the merge); its 13 dirty files are SUPERSEDED
  duplicates (see 4b). Nothing there is unique.
- Bots work NOT in company-os or origin (local branches only, no remote contains them): feat/zeron-bots-roster-git-surfaces
  5cc54ecc/184e75bc/b6dd033c (worktree company-os-desktop-bots) and feat/zeron-chat-bot-link a76fd111 (worktree -botlink):
  30 files, +3920/-655 (bots.rs, view.rs, bot_link.rs, chat_bot_link test). Contains pin/rename/archive/team/group-edit,
  readable error banner, people+CLI sessions filtered out. Also unmerged: feat/v0299-management-plane-restore f3390aa3,
  backup/v0299-tests-pre-rebase 44025c9c, fix/linux-rtk-lookup e26a8612, and a 9th worktree
  external/company-os-desktop-visuals (feat/zeron-chat-visuals = b6748525, same as company-os).
- Server counterpart of Bots group creation by humans (allowlist, 403 human_principal_mutation_not_allowed) exists ONLY as
  uncommitted edits in .claude/worktrees/bots-server (HEAD f7de3cc3; 5 dirty files incl. agent_channel.rs, http_api.rs, http_ops.rs,
  inventory script). `grep human_principal_mutation_not_allowed` in main src/company_os = no hits. Its SQLx test was never run
  (digest 17: disk 448 MiB < 1.5 GiB threshold).
- external/company-os-desktop-ui-preview is a Oct-4 snapshot copy of b6748525 (no .git, no target/). Its only changes: agent_groups.rs
  (60 KB, Oct 5 18:26) and overview.rs (+group-room branch). Both are older/inferior to D's dirty versions (agent_groups.rs 92 KB,
  Oct 6 01:42). Nothing lost if it is deleted; it is unsaved-in-git only.
- worktree -unified (codex/zeron-unified-v0299, a84f6834): 26 STAGED files (+1596) incl. harness/company_auth/device_refresh.rs.
  Every feature checked from it (device_refresh.rs, data_table.rs, waterfall.rs, markdown table_width, context card, run-notification
  routing, has_authorized_company) is already committed in origin/company-os. Superseded.
- .codex-worktrees/company-os-desktop-comet-v029 (codex/comet-v0.2.29-integration a17e1a8e, 20 dirty): contains the WRONG-CHECKOUT artifacts.rs
  (81 lines, digest 22; D has a different 66-line committed one), plus unrelated brand-icon churn (7 svg modified, baselayer-mark.svg deleted,
  BRAND_PROVENANCE.md untracked). Stale; do not merge; icon deletion may be intentional but is unreviewed.
- codex-port (8cde18bc), botlink, bots, v0299-restore (780a68cf, in origin): all clean.

## 1. Per-ask table
| Ask (digest) | Implemented? | Lives in |
|---|---|---|
| 06/07 "where is my background/wallpaper setting" | NEVER ANSWERED. 06 only asked back; 07 pivoted to harness picker. Wallpaper code exists (settings/appearance.rs:895-931 random_wallpaper/choose_wallpaper_folder, background/preferences.rs, pushed). Cause of the user's "not there" not diagnosed. | n/a |
| 07 honest governed-harness picker (OMP/Pi/Pi Durable/Hermes) | Yes, as "gate", with the user's goal only partly met: Hermes, Grok, Codex(unless brokered), Pi Durable are REFUSED/hidden (registry.rs governed_harness_id, resolve_for_run, pickers.rs). User text said they wanted real choice incl. Pi Durable + Hermes; Codex deliberately excluded them. a7daec61 | PUSHED (origin/company-os). Test registry.rs production_run_resolution... asserts Hermes/Grok/OpenRouter Err. Gate only active when auto_enable_installed. |
| 08 / 01 Agent Groups in 0.2.99 + "update the app" + fix screenshot | Groups: yes, d3267ee5 (730-line agent_groups.rs, create/select<=8/send/per-agent run+receipt). 08's own final was "nothing committed; cargo check unverified". Later committed by session 01. "Update app": 12 installed v0.2.100 from feat/company-management-plane 6d2edb6a (build ok, tests not run). | PUSHED (d3267ee5 and 6d2edb6a are ancestors of origin/company-os) |
| 01 "multi-agent bots, desktop always connected, no restart ritual" | Partial. 01 ended mid-work ("saved credential returns 401, using owner recovery path"); no evidence the connection problem is fixed structurally. 401-renew-once added to agent-chat POST (company_surfaces.rs dirty) | uncommitted (D) |
| 16/17 Bots group create returns 401; fix | Claim "group creation now works in Development app" rests on UNCOMMITTED server edits in .claude/worktrees/bots-server + a rebuilt runtime; SQLx regression test UNRUN. Group-reply completion unconfirmed (runs "pending after 15s"). | server: uncommitted worktree; desktop 'initial_agent_ids' create (dirty D) matches main server (10 hits in agent_channel.rs) |
| 20/21/22/23 whirl comparison -> features | Artifacts (save assistant reply as private md, 0600 file in app data dir): yes. Voice dictation (macOS Speech, on-device only, requiresOnDeviceRecognition enforced): yes. Personal memory = Settings -> reviewed human working preferences via Company OS (server routes + human_preferences.rs exist): yes. Incognito/zero-retention: NOT built (docs/PARITY.md marks "Gated"). Model hub: not built (stays on existing picker). 21 = audit only. 22 = wrong checkout (comet-v029). 23 stopped on "checkout identity" confusion but the files are in D and committed by 20. | UNPUSHED 63241174 + b6748525 (company-os). docs/PARITY.md honestly says "no runtime smoke check". Tests were never run (20 final). |
| 25 binary-merge chat history + "guided first run not responding" | Server-side (migration 20261004020000, agent_channel.rs); digest ends mid-diagnosis. Out of D/V scope; first-run fix appears as V-dirty/ D-committed has_authorized_company (already in company-os). | main repo |
| 36 fix unsafe-block/dead-code warnings | Done in dirty D (net_path.rs, registry.rs, discovery.rs, update/lib.rs, acp/*). UNCOMMITTED. Claimed cargo check for 4 pkgs + tests compile: not re-verifiable. See defect 2a. | uncommitted (D) |
| 37 terminal-chat.test.ts | main repo; fix present and committed. Not desktop. | main |
| 09/10/11 grant renewal / host endpoints | 09 diagnosis only; 10/11 final messages are intent statements. Run-grant renewal landed in main repo commit 9eb98130 (Oct 6 01:38). Not desktop. | main (unpushed state unknown) |
| 48 (not in list; relevant) Bots + AgentChat UI redesign, "fucking do it properly", reopen app | Not finished: final message says rebuild is eating disk, "watching before installation". Edits only in dirty D; installed binary predates later edits. | uncommitted (D) |
| 32 Surfaces in workflow story + workspace request actions | Implemented (engine read_run_surfaces / activate_surface_workspace_request with tree re-read, revision check, local env grant; UI surfaces.rs 441 lines) but DEAD BY DEFAULT: requires env HSM_COMPANY_SURFACES=1 and HSM_COMPANY_SURFACE_WORKSPACE_{OPEN,SPLIT}=1. | uncommitted (D); server side in main repo dirty (migrations 20261004050000/20261005010000, hsm-api-contract) |

## 2. Defects visible in D's dirty diff (file:line approx.)
a. crates/harness/src/acp/mod.rs (diff): Codex "fixed" dead-code warnings by adding #[cfg(test)] to config_option_sets (~4073),
   governed_permission_mode_set (~4204), verified_governed_native_contract (~4278), exact_model_config_warrant (~4313),
   company_os_authorization_required (~4659), company_os_review_url_for_base, cursor_* helpers; and DELETED company_os_review_url(),
   env_non_empty, advertised_model_values, is_turn_end_cost_update, cost_hint_enabled/quiet_settle. grep confirms none of the governance
   functions is called from non-test code (also true at HEAD). The warnings were a symptom of a v0.2.99 merge loss: the governed
   native-contract check and exact-model-warrant ("Company OS may receipt only the model it can prove the provider accepted") exist
   only as tested-but-unwired code; native_action_contract is hard-coded PermissionMediated (was `let mut`, never mutated).
   Gating them to tests hides the gap instead of wiring it. Also removes the review-URL UX for authorization-required errors.
b. acp/mod.rs test hunk ~9181: dropped `assert_eq!(models.len(), 2)` for governed catalog (loosened), justified by new
   company_os_catalog (governed_catalog.rs) but no replacement count/identity assertion except the new test.
c. runtime_policy.rs:441 and :468: HarnessId::CompanyOs now accepts OMP-canonicalised ids incl. openai-codex/* subscription models;
   new policy surface for the Company OS harness, only a unit test (company_os_accepts_omp_subscription_models) covers it.
d. ui/src/company/agent_groups.rs: BotChatSeed::fold_into (line ~65) makes a Bots "1:1" a LOCAL model chat whose first message is
   prefixed "You are <bot> (@handle), a Company OS bot...". The reply is the person's governed model run role-playing the bot, not a run
   under the company agent's principal/receipt. That contradicts the principle Codex itself endorsed in session 01 ("each agent runs under its own identity;
   synthesized voice = fake audit trail"). Group rooms: group_room_error (~85) turns any HTTP 401 into
   "Group rooms need a company-agent token. Tap a bot to chat 1:1 instead." i.e. user's repeated ask (create groups) is steered away
   from groups when the server fix (uncommitted in bots-server) is absent.
e. Regression vs the unpushed bots branch: D's agent_groups.rs (2362 lines) has 1 "pin" hit, 0 "rename", 1 "archive" mention, no group-edit/
   squad edit; bots-branch has 39/9/26 and server routes for them. D's rewrite and feat/zeron-bots-roster-git-surfaces both rewrite the
   same file -> guaranteed conflict; whichever is committed second loses features. Decide before any commit.
f. company_surfaces.rs: `matches!(401|403)` -> `== 401` for renewal (403 no longer renewed). Intentional and commented, but changes
   behaviour for all callers of that helper; no test added. activate_surface_workspace_request grant read via env at call time only.
g. company.rs/overview.rs: bots_open || agent_chat_open short-circuit the whole Home render with early returns (overview.rs ~1010-1040);
   shell.rs bots_surface_open drops titlebar/sidebar and nests `break 'ready root.child(...)`. Not obviously wrong, but untested in a window;
   only 2 new gpui tests (tapping_a_bot..., closing_bots...) and they were never run.
h. update/src/lib.rs: manifests now fetched via fetch_release_metadata (size/timeout caps). Reviewed diff shows `response.body` used after
   status check; fetch_release_metadata itself is outside the diff (pre-existing) - I did not verify it exists with `.status`/`.body` fields.
i. workflow_story.rs load_surfaces: spawns a never-ending 10 s poll loop per load() (task replaced on each load, so bounded) - ok; but
   surfaces list only applied if call result is Ok array; errors are silently ignored (no user-visible error).
j. voice/macos.rs: well-formed on-device-only design; risks are runtime-only: requires bundle Info.plist keys (added to
   install/macos/Info.plist.additions) - `cargo run` dev binaries without the bundle will abort on TCC request; AVAudio tap block
   captures a raw request pointer as usize (kept alive by StrongPtr only until capture() returns - fine, tap removed before).
   Never executed; Codex 23 final says "no tests were run".

## 3. Coherence of D's 18 dirty files
- No TODO/FIXME/unimplemented!/todo!/stub text in the dirty diff (only the legit constant CURSOR_UPDATE_TODOS).
- No undefined-symbol errors found by reading: ChatWithBot is handled in shell.rs:11134; BotChatSeed is pub(crate)-re-exported
  (company.rs); open_new_session exists (shell/tabs.rs:225); composer fields used (failure) are pub(crate); all
  CompanyAgentGroupsEvent variants matched in company.rs. This is reading only; compile is UNVERIFIED (CompanyOs arm in
  acp/mod.rs and company_os_catalog also unchecked).
- Verdict: three distinct bundles mixed in one tree and uncommitted: (1) warning cleanup (Oct 4 22:47-23:06, fully formed), (2) Surfaces
  workspace feature (Oct 5 00:07, finished but flag-gated), (3) Bots/AgentChat redesign + CompanyOs catalog (Oct 5 21:29 - Oct 6 01:42, in
  flux, built into the app only up to ~22:56). (1) and (2) are coherent; (3) is not finished and conflicts with the unpushed bots branch.
  Committing the whole tree at once would bundle unreviewed governance edits (2a, 2c) with UI work.

## 4. V (v0.2.99 worktree) dirty files
a. 13 files, +1036/-55: lessons.rs retry/access_denied, first_run.rs has_authorized_company, recovery.rs copy, context_usage.rs grid card,
   notify.rs run-target routing, lib.rs click routing, markdown/render.rs responsive record tables, engine/rpc.rs pending-chat-command RPCs,
   shell.rs run-notification watcher + route renders.
b. All of it already exists in committed form in origin/company-os (git grep: table_width: Some, CELLS: usize = 100,
   parse_company_run_target, has_authorized_company, COMPANY_RECURRING_OVERRIDES_ACCESS_DENIED, LIST_PENDING_CHAT_COMMANDS =>,
   fn open_company_run). V's dirty tree is a manual back-port of company-os features onto the pristine v0.2.99 base. Safe to drop;
   keeping it is a conflict trap. Two behaviour notes if ever kept: recovery.rs PermissionRefused removed the ChooseCompany action
   (contradicts session 12's finding that choosing another company fixed access); notify::post_company_run has one caller (shell.rs:4969),
   ok.

## 5. Asked and not done / unverified
- Background/wallpaper question: unanswered.
- Pi Durable + Hermes as selectable harnesses: refused by design (07), not what user literally asked.
- Incognito/zero-retention chat, paid model hub (whirl list): not built.
- Running app = binary Oct 5 23:32; later Bots/AgentChat edits not installed; no screenshot/smoke evidence the user's UI request
  (digest 48, many "this is not what I asked" turns) was ever satisfied.
- No desktop tests were run in sessions 07, 08, 12, 20, 22, 23, 48; 36 only compiled tests. No regression test was shown to fail
  without its fix (project rule) for any desktop change here.

## 6. Recommended ordering (for the operator)
1. Push 63241174 + b6748525 (only unpushed commits; whirl features) after a cargo check/test in a disk-healthy moment.
2. Decide Bots UI: either rebase the dirty D rewrite onto feat/zeron-bots-roster-git-surfaces (keeps pin/rename/archive/team) or discard it.
3. Commit warning-cleanup and Surfaces bundles separately; do not cfg(test)-hide governance dead code - wire or delete deliberately.
4. Commit/merge .claude/worktrees/bots-server (the 403 allowlist) before relying on desktop group creation.
5. Delete/ignore V-dirty, -unified staged, comet-v029, ui-preview only after the above (all superseded).
