# Workstream C audit: Tern / Company OS plugin, OMP-Tern surface protocol, tern-video-block
Verifier: read-only. Date 2026-10-06 ~02:15 EDT. HEAD=integrate/p0-consolidation (9eb98130), main=efcd6d93.

## 0. Where the work lives (landing map)
| Item | State |
|---|---|
| integrations/tern-companyos v1 (139-line host.luau, 123-line window.luau, README, plugin.toml) | COMMITTED: 565e6687 (in main and HEAD) |
| tern-companyos v2 (447-line host.luau cockpit w/ Beads, 259-line window.luau w/ status poller + 8 commands, README 128 lines, plugin.toml) | DIRTY ONLY (4 files, +587/-98 vs HEAD). Not in any commit. |
| docs/plans/2026-10-04-omp-tern-surface-protocol.md | v1 committed (565e6687); +10 lines follow-up DIRTY |
| claudedocs/2026-10-06-tern-company-os-operator-design.md (126 lines) | UNTRACKED; proposal only |
| company-os-chat settlement (chat-finish.mjs, chat.mjs, tests) | COMMITTED: d53be306, a660522d (main+HEAD); 9eb98130 grant renewal (HEAD only, not main) |
| run_capability_evidence.rs terminal receipt/model-binding (+75), terminal-chat-client.ts, cli-auth.ts `requireLocal` | DIRTY ONLY, Rust UNCOMPILED (digests: disk floor) |
| Group-creation atomic fix (agent_channel.rs initial_agent_ids) | COMMITTED in 565e6687 (main+HEAD) |
| Surface Runtime (surfaces.rs, surface.rs, migrations 20261004050000 / 20261005010000, Console panel) | COMMITTED (565e6687); COMPANY_SURFACE_RUNTIME.md +14 DIRTY; e2e fixture + script hook: fixture UNTRACKED, script line DIRTY |
| external/company-os-desktop workflow_story/surfaces.rs (441 lines) | untracked in nested repo (nested HEAD b6748525); ~17 other nested files dirty. Not inspected line by line. |
| tern-video-block (json-render/GSS) | NOT in the HSM repo at all. Lives only in /private/tmp/tern-video-block-work (still exists). See sec. 4. |

## 1. Ask: "make Tern 100% adapted to companyos"
(1) Implemented: partially. Plugin loads (`tern plugin list --json`: companyos status=ready, host+window true, 1 block, problems=[]). 8 palette commands exist and match README table (agentchat, workspace, readiness, readiness-cockpit, beads-ready, beads-blocked, connect-omp, check-omp).
(2) Where: v1 committed; every user-visible improvement since (cockpit with Beads, status segment, env resolution) is dirty only.
(3) Defects:
- LIVE DEFECT, README/doc claim contradicted: ~/Library/Logs/Tern/tern.log shows `plugin="companyos" hook="timer" ... exceeded 50 ms; disabled until reload` at 2026-10-06 01:09:40, 02:02:24 and 02:13:03. window.luau:123-142 `poll_status` (and its self re-arm at :127/:135/:140) runs in that timer hook; once Tern disables the hook the poller dies and the status segment freezes at its last phase (or "Company OS …") until reload. Earlier same log: `status` >4 ms (7 times 18:28-22:41), `load` >50 ms (20:46), `command agentchat` >50 ms (21:25), `command readiness` >50 ms (22:16). The README line "stays inside Tern's 4 ms chrome budget" is only true for the formatter; the timer/command hooks keep blowing the 50 ms budget under load (machine had rustc/swap pressure). No mitigation (no retry, no re-arm from a fresh hook).
- window.luau:152 re-adds a `tern.chrome.status` hook. docs/plans/...surface-protocol.md follow-up says "The 4 ms status hook was removed" and the cockpit README now documents it. Doc and code disagree; the re-added hook has no recorded live verification (last codex session ended 00:18 EDT; window.luau edited 00:41, after it).
- `br` resolution (host.luau:74-84, window.luau:103): hard-codes $HOME/.local/bin/br and never falls back to PATH `br` unless HOME is unset. Machine without that path gets "UNAVAILABLE" in the cockpit (message does tell user to set HSM_COMPANY_OS_BR).
- `companyos_repo()` (host.luau:38-48, window.luau:52-62) = plugin_dir/../.. : wrong if installed with `tern plugin install` (copy) instead of `link`; README says "linked" but does not warn.
- Cockpit "ready/blocked/open" counts come from `br stats` (54/82/31 today, matches `br ready --limit 0`=54, `br blocked`=31 on this tree). Top-5 list shown in `br ready` order (P1s before a P0 today: hsm-b3he is P0, listed 4th). No source label on counts although the claudedocs design says Beads tools disagree (31/39/27 blocked). Not wrong today, but unlabelled.
- Status poll runs `company-os status` every 60 s from the window half even if the status bar is off (disclosed in README). Currently `bash scripts/company-os status` => "company-os failed: the workspace is not ready" (API :3847 returns 200, Console :3050 down) so the cockpit would show NEEDS ATTENTION right now.
(4) Tests: integrations/tern-companyos has NO tests; luau/luau-analyze not installed; I did not run `tern plugin reload` (mutates the live daemon). Static evidence only: `tern plugin list` ready, no problems.
(5) Asked but not done / unverified:
- "fix it ... a successful conversational turn with receipt settlement": NEVER VERIFIED. Codex ended session 18 asking "authorize maintenance restart?" (unanswered). Running hsm_console (pid owner of :3847) predates the Rust fix; two earlier runs still `running`. The Rust change in run_capability_evidence.rs (finish_run now requires `host_model_binding` in run meta, 409 terminal_model_binding_missing/invalid/mismatch) is dirty and UNCOMPILED; its one new unit test was never run. Consequence: runs admitted before the fix (the two stuck ones) cannot settle (409). Admission does require a binding for companyos-terminal (agent_runs.rs host_external_system_requires_binding), so new runs should pass; untested.
- Session 31 (the "make sure it's well implemented with great UX" session) ended mid-turn at 00:18 with "I'm checking the remaining governed-chat verification limit" and a 3 h hung `tern` command (exit 137); no close-out. A stray `tern daemon --socket /private/tmp/tern-plugin-test-daemon.sock` (pid 27350, up >1 day) is still running from the test harness.
- User ask "cron/what would cron do": answered; a Codex heartbeat (daily 9:00 `companyos status`) was created inside Codex, not in this repo. Not verifiable here.
- User ask "fix group creation" (Bots screen): fixed server-side (atomic create with initial_agent_ids, 401-only renew) and committed in 565e6687; the desktop-side change is in the nested repo (dirty). Digest says no tests were run for it.

## 2. Ask: OMP/Tern surface protocol (docs/plans/2026-10-04-omp-tern-surface-protocol.md)
(1) Implemented: as investigation + Luau block only. No TSP code was written in this repo, and the doc itself says none is needed (OMP 18.6.x already emits TSP). The earlier "blocked on SDK" premise was found false (SDK public).
(2) Doc landed v1 in main; update dirty.
(3) Defects in the doc (claims vs evidence):
- Internal contradictions: "Installed Tern 0.4.5" vs later "0.5.0" (actual `tern --version` = 0.5.0 ea43dbe); "OMP 18.6.0 / 18.6.1 / source 18.6.2" (actual `omp --version` = omp/18.6.1); status hook "disabled by Tern" then "removed" then (code) re-added, see sec. 1.
- Evidence cites ephemeral artifacts: OMP source at /private/tmp/omp-tern-source (exists today, will not survive), PI_TUI_TSP_RECORD captures and isolated Tern config dirs (/private/tmp/tern-headless-config is already gone). Nothing reproducible is committed (no script/fixture for the "TSP negotiated in Tern / ANSI fallback in xterm PTY" claims).
- Doc header says "Status: OMP TSP emission and ANSI fallback verified" but the governed `companyos chat` run exited status 1 at cleanup and no turn/receipt was completed; the doc admits this in the body.
- Seam note (tui_codex_demo.rs / tui_agent_hub.rs "no caller") was only checked by a read-only agent (digest 33); claim is plausible, unverified by me.
(4) No runnable test for this workstream. `node --test scripts/company-os-chat-finish.test.mjs`: tests 5, pass 5, fail 0 (grant renewal / settlement). Not a Tern test.
(5) Doc says first Luau block "read-only readiness/progress cockpit with explicit refresh and error state": true in code (host.luau: checking/ready/error phases, Refresh button + F5/r, attempt-guarded stale callbacks).

## 3. Ask: Desktop "Company Surface Runtime" (digest 32, from pasted Tern-inspired proposal)
(1) Implemented in code through gate 5 (contract, durable host, read-only clients, collaboration, ecosystem) behind flags `HSM_COMPANY_SURFACES` / `NEXT_PUBLIC_COMPANY_SURFACES` (off).
(2) Rust/migrations/Console committed in 565e6687. The new PostgreSQL proof (fixture, untracked) + 3-line hook in scripts/company-os-gateway-postgres-schema-e2e.sh (dirty) are NOT committed: committing the script without the fixture breaks the harness (psql -f missing file under `set -e`).
(3) Tests I ran:
- `bash scripts/company-os-gateway-postgres-schema-e2e.sh` (isolated temp PG cluster in /private/tmp, random port): completed, final JSON `{"fixture":"company_surface_runtime_live_e2e","tenantIsolation":"passed","appendOnlyEvents":"passed","snapshotRevision":2,"compactionIdempotencyRows":2,"otherTenantEvents":1}`; migration chain applied. Claim in COMPANY_SURFACE_RUNTIME.md (isolated PG proof) is SUPPORTED. Wall ~97 s. (I did not run the negative control.)
- `node --test web/company-console/scripts/run-story-surface-contract.test.mjs`: tests 9, pass 9, fail 0. NOTE this file's dirty diff (+38) is about operator-vocabulary fetch, not surfaces; unrelated to the digest's "5/5 Surface contract tests".
(4) Doc honesty: COMPANY_SURFACE_RUNTIME.md keeps restart persistence, endpoint replay, stale-revision conflict, exactly-once AgentChat resume, multi-principal convergence/revocation as OPEN and flags off. Consistent with evidence: only the DB layer is proven; none of the HTTP/stream/desktop paths ran against a live runtime. Desktop surfaces.rs untracked; its "desktop tests 2/2" not re-run (no cargo allowed).

## 4. Ask: tern-video-block + json-render + GSS (digests 45-47)
(1) Implemented and works per transcript; I could not re-render (no cargo/long render; the GSS render takes ~4 min under software WebGL).
(2) Where: ONLY /private/tmp/tern-video-block-work (clone of verticalrectangle/tern-video-block, branch codex/json-render-integration, local commits e3ea446 "Add json-render timeline support", 99bcfa1 "Add GSS scene support"; NOT pushed; origin/main untouched). The black-frame fix (swangle gl, concurrency 1, `2 s`->`2s` in float.gss, README) is UNCOMMITTED even there (5 files, +76/-65). `git grep` over the HSM repo finds nothing about jrender/tern_video_block: nothing landed in the repo.
- Fragility: Tern's `video-block` plugin is linked via `~/Library/Application Support/Tern/plugins/video-block.path` -> /private/tmp/tern-video-block-work. When macOS purges /private/tmp (or on cleanup) the plugin and the uncommitted fix vanish; node_modules (157 pkgs) also lives there. Also /private/tmp/tern-float-final-frame.png referenced by the final answer no longer matches my glob (ls found no /private/tmp/*.mp4; PNG not verified).
(3) Defects:
- window.luau routes `ts` as video (upstream VIDEO table includes ts = MPEG-TS): every TypeScript file opened via Tern route will launch the python player. Upstream behavior, but relevant to anyone using Tern on this repo (many .ts files).
- No automated test covers .jrender/.gss paths (tests/test_player.py has zero jrender/gss matches); pytest is not installed here ("No module named pytest"), so the suite was not run by me either, and Codex's final message says it was not run.
- render.mjs:206-228: GSS forced to concurrency 1 and 300 frames at 1280x720 via software WebGL => ~4 min render with no progress UI; `--single-process` Chrome hack (render.mjs:81-100) is darwin+TERN_PANE only.
- Review concern in digest 47 ("VideoClip would fail catalog validation") is REFUTED: `standardComponentDefinitions` keys include VideoClip (checked with node in remotion/). `node --check render.mjs entry.mjs`: ok.
- Digest 47 point stands: requires manual `npm ci --prefix remotion` and browser ensure; plugin only errors at open time (tern_video_block.py:577-578 prints the command).
(5) "what this enables / show both examples": answered in chat only; examples at examples/intro.jrender and examples/float.gss (rendered MP4 not retained).

## 5. Docs describing things that do not exist / drift
- claudedocs/2026-10-06-tern-company-os-operator-design.md (untracked, written 00:35): says "nothing here is implemented", "status-bar chip was deleted", "plugin ignores HSM_COMPANY_OS_REPO". Code at 00:38-00:41 (host.luau, window.luau) already honors HSM_COMPANY_OS_REPO, HSM_COMPANY_OS_CLI, HSM_COMPANY_OS_BR and has a cached pure status formatter. The doc is stale on G5 and the status segment; its Inbox/Work/Runs blocks, lenses, `companyos inbox --json`, and `companyos ps/approval` verbs are proposals only (nothing exists; I did not verify the CLI verbs).
- README (tern-companyos): "about 0.2 s" for `company-os status` is unmeasured (stack down today). "Reload ... no plugin problems" is a load-time check only; it does not cover runtime budget disablement (sec. 1).
- Protocol doc: see sec. 2.

## 6. Summary (15 lines)
1. Only v1 of the Tern plugin is committed (565e6687); the cockpit/status/Beads v2 (host.luau 447 lines etc.) is dirty-only and one `git checkout` from loss.
2. No Tern/Luau tests exist and none could be run (no luau-analyze); evidence is `tern plugin list` (ready, 0 problems) and codex screenshots.
3. LIVE: Tern log shows companyos `timer` hook exceeded 50 ms and was disabled until reload at 01:09, 02:02, 02:13 today; the status poller (window.luau:123-142) dies and the segment freezes. Earlier `status`(4 ms), `load`, and `command` hooks also blew budgets.
4. Protocol doc says the 4 ms status hook was removed; code re-adds it (window.luau:152); doc/README/code disagree and the re-added hook is unverified live.
5. Governed chat receipt settlement was never verified end to end: fix in run_capability_evidence.rs is dirty, uncompiled, unrun; live hsm_console predates it; codex's restart question went unanswered.
6. Pre-fix runs lack host_model_binding so finish now 409s for them (the two "running" runs stay stuck).
7. Settlement/grant-renewal Node tests pass (5/5); chat-finish work is committed (a660522d, d53be306; 9eb98130 on HEAD only).
8. Surface Runtime: committed in code; isolated PG proof reproduced by me (tenant isolation, append-only, compaction passed); fixture is untracked so the dirty script hook would break the harness if committed alone; run-story-surface test 9/9.
9. Surface HTTP/stream/restart/AgentChat-resume acceptance still open per its own doc; desktop surfaces.rs untracked in nested repo.
10. tern-video-block/json-render/GSS exists ONLY in /private/tmp/tern-video-block-work (unpushed local commits + uncommitted black-frame fix); Tern plugin link points at that temp path; nothing landed in the HSM repo.
11. Digest-47 "VideoClip fails validation" suspicion refuted (VideoClip is in standardComponentDefinitions); no tests cover jrender/gss; pytest not installed.
12. Group-creation "fix" is committed (565e6687) but was only format/compile-checked per transcript, no tests run.
13. claudedocs operator-design is an untracked proposal, already stale vs code on G5 and the status segment.
14. Cockpit counts verified correct today against br (ready 54, blocked 31, open 82); br path is hard-coded to ~/.local/bin/br with no PATH fallback.
15. Housekeeping: stray `tern daemon` test process (pid 27350) running >1 day; last codex session ended mid-turn after a 3 h hung tern command.
