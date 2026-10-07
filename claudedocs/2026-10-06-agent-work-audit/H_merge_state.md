# H. Merge-state audit (read-only), 2026-10-06 ~02:15

Caveat: the tree is moving while audited. During the audit `main` advanced efcd6d93 -> 5d939ba8 (merge of feat/proactive-partials, 02:02) -> 2369440e (terminal grant renewal, 02:09), and integrate/p0-consolidation gained 7c0ec183 (02:13). main is now 38 ahead / 0 behind origin/main (UNPUSHED). Nothing was run except read-only git, python line-set comparisons and one stray-file cleanup (see end).

## 1. The 12 merges of 10-06 00:23-00:27

Method: for every file the branch changed (merge-base..p2), compared the merge-result blob to the branch tip blob; where they differ, checked that every branch-added line (trimmed set) still exists in the merge result.

| Merge | Branch | Post-merge commits left on branch | Files by branch | Identical to branch | Differing files (conflict/auto-merge) | Branch lines lost |
|---|---|---|---|---|---|---|
| 47ab7836 | fix/port-authority-boundaries | 0 | 22 | 17 | 5 (human_access/mod.rs, agents.rs, coding_worker_runtime.rs, cli_auth.rs, mutation-auth json) | 0 |
| 4577ec3f | fix/port-launcher-lifecycle | 0 | 5 | 5 | 0 | 0 |
| 53ea48ea | fix/evm-dd-proxy-detection | 0 | 6 | 6 | 0 | 0 |
| ddeffbc8 | feat/remote-exec-backend | 0 | 17 | 15 | 2 (Cargo.toml/lock) | 0 |
| 94c3997b | chore/console-typecheck-gate | 0 | 5 | 1 | 4 (ci yml, red-squigglies sh+test, package.json) | 0 |
| 9e1b1b3e | fix/connector-grants-company-gate | 0 | 2 | 1 | 1 (product-surface-contract test) | 0 |
| 3b9af26d | feat/harness-token-efficiency | 0 | 1 | 1 | 0 | 0 |
| 99b6c211 | feat/company-script-run | 0 | 6 | 2 | 4 (connectors.rs, trigger_delivery.rs, mod.rs, doc) | 0 |
| f6fb6e7c | feat/bots-teams-group-edits | 0 | 8 | 5 | 3 (agent_channel.rs, http_ops.rs, paperclip_parity.rs) | 0 |
| fe269eba | feat/atlas-native-gaps | 0 | 9 | 3 | 6 (3 hand-resolved conflicts: atlas test/html/js) | 14 lines, intentional (below) |
| 72d37b30 | fix/rtk-projection-coverage | 0 | 7 | 5 | 2 (Dockerfile, compose) | 0 |
| efcd6d93 | feat/companyos-setup | 0 | 6 | 3 | 3 (cli.ts, cli-completions.ts conflicts, README) | 1, benign (below) |

Every branch tip equals the merge's second parent; no branch has post-merge work stranded. Verdict: no silent drops in 10 of 12; two conflict resolutions need a note:
- fe269eba (atlas): branch tip said HSM-II 18 builtin / 14 partial; merge result is 17 / 15 with more conservative notes and a new GAP_SEVERITY export that the branch tip does not have (result is neither side verbatim: hand-resolved). The "lost" lines are exactly the 18/14 counters, test assertions and 3 JS notes. Looks deliberate (audit tightened), but I did NOT run `node --test scripts/company-os-harness-atlas.test.mjs`; run it to confirm result consistency.
- efcd6d93 (companyos-setup): `scopes()` / `--scopes` removed from cli.ts and BOOLEAN_OPTIONS reordered + `force` added. Removal is correct (main's device-session grants make scopes human-granted, per fix/cli-human-grants); only line "lost" is the reordered BOOLEAN_OPTIONS set. Benign.
- 5d939ba8 (proactive-partials, after the 12): 5 conflicted files (gateway.rs, http_ops.rs, mod.rs, trigger_delivery.rs, plan doc); branch tip 2c7210b3 is an ancestor of main. Not line-audited. NOTE: your facts list said it had +3 unmerged commits; it is merged now.

## 2. Port of codex/authority-boundaries-rest and codex/sql-human-authority

Both ports are in main (6b44fafe via 47ab7836, 4a84cb7d). Branch had 7 commits over main; `git cherry` shows 6 as already patch-equivalent in main (they came in via fix/cli-human-grants: 9a112159, 9eccb27a, e2410e1a, 243b2889, d2424fcd).

| Codex commit | Subject | Status | Evidence |
|---|---|---|---|
| 688b15cf | bind human authority mutations to SQL credentials | PORTED (adapted) | 4a84cb7d; migration renumbered to 20261003020000 (present in main); tests/human_authority_runtime_boundary.rs 263/263 added lines present; human_access/mod.rs lines present modulo rustfmt (key symbols company_human_invitation_accept, record_admin_refusal, invite_invalid_or_expired confirmed). run_steer.rs test hunk equals b3b7a277, already in main (main:run_steer.rs:1854). Per commit msg: root crate not compiled, sqlx test not run. |
| 1bcaf06e | human-owned CLI session grants (host side) | already in main | patch-equivalent 9a112159 |
| 899feca3 | human-rooted delegation CHECK null-safe | already in main | 9eccb27a |
| dcefd700 | authorize CLI from device session | already in main | e2410e1a |
| 3fdb9871 | revoke replaced CLI session | already in main | 243b2889 |
| d567f94c | compare CLI scopes as a set | already in main | d2424fcd |
| 640d80a6 | scope CLI proxy and executor authority | PARTIAL by design | 6b44fafe ported executor run-token, vendor-shim env stripping, 0700 scratch, adapter_type='companyos-cli' (all added lines present in main for 16 of 22 files; remaining differences are rustfmt). Intentionally DROPPED per commit msg: mcp_registry.rs env namespacing (+ solana-readonly-mcp.mjs, SOLANA_FINANCE_MCP.md; main uses company_credentials vault) and cli-proxy-server.ts allowlist/preflight + cli-auth-routes.test.mjs (main's requestScope LB-1 covers it). Not verified here: that LB-1 really covers every forward the dropped allowlist covered; 39/42 and 50/61 added lines of those two files are absent in main, by design. |

Caution: ported content was never compiled at root (messages say "Root crate not compiled"). I also did not compile.

## 3. Unmerged branches active since 2026-09-30

Method: `git cherry main <b>` (patch-id), added-line coverage in main by file, symbol greps. "unique" = patch-id not in main.

| Branch | Ahead (unique) | Status | Evidence |
|---|---|---|---|
| fix/run-steer-test-tryrecv | 1 (0) | superseded | b3b7a277 patch-id in main; main run_steer.rs:1854 has the matches! form |
| fix/persona-sidecar-contract-test | 1 (0) | superseded | patch-equivalent in main |
| fix/ledger-roles-linked-sequence | 1 (0) | superseded | patch-equivalent in main (c8ca7073 is its base commit in history) |
| codex/publish-admission-migration-20261002 (+origin) | 1 (0) | superseded | patch-equivalent in main |
| fix/ag3-adapter-type-guard | 1 (1) | superseded | 99% of 1843 added lines present in main; AG-3 merge chain (0bd29cc3, 837bbe5e, 592b6617) |
| fix/ag3-token-routine-guards | 1 (1) | superseded | migrations renumbered to 20260930010000/020000 and tests/ag3_token_keyed_authority.rs exist in main |
| fix/ag3-remaining-gaps | 1 (1) | superseded (probable) | same renumbered migration present; 52% line overlap, rest reimplemented (not line-verified) |
| fix/source-watch-handler-owned-routes | 1 (1) | superseded | main http_ops.rs:1849-1851 + inventory.mjs:1054 register the same routes |
| fix/human-access-principal-guard | 2 (2) | superseded | main classifications json has principal-exchange + proxy-refusals specialized_auth entries (reworded); source-watch commit as above |
| codex/authority-boundaries-rest | 7 (2) | superseded by port (see 2) | 6b44fafe |
| codex/sql-human-authority | 1 (1) | superseded by port | 4a84cb7d |
| feat/proactive-partials | 3 (0) | MERGED | 5d939ba8 |
| fix/terminal-grant-renewal | 0 now | MERGED | tip 2369440e is on main (see 4) |
| feat/codebase-map, integrate/p0-consolidation | 1 / 2 | WIP (checked-out, dirty) | 9eb98130 patch-equivalent in main; integrate also has 7c0ec183 (docs comment, 02:13) |
| fix/src-review-findings | 1 (1) | STRANDED | one 61-file "wip" commit on base 3632ef64; only 25% of 4343 added lines in main; `manifest_checksum_sha256`, `corrupt-<ts>` world-file rename absent from main; `sha256-attestation` still present in company_skills.rs. Its own doc says cargo NOT run. src/bin/hypergraphd.rs, personal_agent.rs no longer exist on main (deleted by 565e6687 on 10-05) so those hunks need re-port. Hunks that still apply are real security fixes (read-principal gates, sandbox symlink escape, secret redaction). |
| fix/src-review-remaining | 167 (167) | STRANDED | 416 files, 14657 added lines, 24% present in main; 11 files absent on main (incl. migration 20260927010000__vcs_broker_proof_repository_identity.sql). Bulk "wip" series on base 526a60a4 (09-25); much overlaps main's 10-05 consolidation, unknown which hunks still apply. Needs a triage, not a merge. |
| fix/infra-review-p0s (09-24) | 9 (7) | not assessed (older than window) | 7 patch-unique |
| fix/review-p0s (09-23) | 7 (4) | not assessed (older) | 3 of 7 already in main; unique: launcher import, rootless tool paths, rustfmt |
| fix/ag3-... others, chore/harness-p1-isolate-p2-prune (09-24) | 1 (1) | not assessed (older) | |
| origin/fix/verify-consolidation-b | 1 (1) | not assessed | remote-only |
| older (April-Aug: session/meta-harness-scorer-integrity 31, backup/main-before-one-commit-squash 32, integration/land-org-chart 5, etc.) | n/a | out of window | not examined |

## 4. Terminal grant renewal

Initial state: 9eb98130 (integrate/p0-consolidation + feat/codebase-map) and 86b3e505 (fix/terminal-grant-renewal, based on efcd6d93) were not in main. Both are the SAME patch (identical `git patch-id` 77573fd5...). Now: main tip is 2369440e (02:09, patch-id identical) and `fix/terminal-grant-renewal` == main. `git cherry main 9eb98130` says "-" (equivalent). So the content IS in main; no action beyond pushing. integrate/p0-consolidation (33 behind main, 2 ahead: 9eb98130 duplicate + 7c0ec183 docs) should be rebased on main or have 9eb98130 dropped; do not merge it as is (it would duplicate the patch). 72-73 dirty files there are other sessions' work; untouched.

## 5. Side checkouts

| Location | State | Finding |
|---|---|---|
| /Users/cno/.codex/worktrees/authority-boundaries/hyper-stigmergic-morphogenesisII (codex/authority-boundaries-rest @ 640d80a6) | DIRTY: 130 modified + 20 untracked (6502+/3294-), files dated 2026-10-01 12:14 (after the 10:26 commit); 13 of 130 modified files byte-identical to main | STRANDED UNCOMMITTED WORK, not in main: 6 migrations (20261001040000 reachable_human_owner_oversight, 050000 human_exchange_issuer_role, 060000 host_cli_authorization_intents, 070000 cli_refresh_credential_class, 080000 host_email_signin_intents, 090000 tool_call_approval_attempts), human_access/cli_authorization.rs + email_signin.rs, policy_rules.rs, recursive_run_projection.rs, console email-sign-in routes/pages/libs + tests, a tenant-isolation probe evidence json. Main already uses versions 20261001040000..090000 for other migrations, so these would need renumbering. Also worktree stashes (3) exist in this repo's stash list. Needs an owner decision: port, or archive. |
| /Users/cno/GestionVeloraWebsite-2 (main) | working tree clean; 42bcc05 "Improve technical SEO and mobile hero video" (10-04 03:50) | NOT PUSHED: `main...origin/main [ahead 1]` (remote github.com/arnaudbellemare/GestionVeloraWebsite). Push needed to publish. |
| company-os-sdk (gitlink 160000 in parent; branch fix/client-defaults @ f1b663b) | 8 modified + 3 untracked, all mtime 2026-10-05 04:37-04:46 (same session burst, looks Claude/Codex-generated, author unknown) | Adds a `GET /api/company/companies/{id}/context/resolve` client (python `resolve_context`, TS index.ts, openapi 64 lines, contract list + check_contract entry, README x3, example python_context_and_story.py, tests scripts/test_resolve_context.py + resolve-context.test.mjs). The route exists in main (src/company_os/context.rs:167). Looks complete but uncommitted; I did not run its tests (so "finished" is unverified). ALSO: 2 local commits (f1b663b, da84596) are not on origin/fix/client-defaults (origin is at e0341d2), yet parent main's gitlink points at f1b663b: a fresh clone of main cannot fetch that submodule commit until the SDK branch is pushed. |

## 6. main consistency

- `git log main --merges -15` (before the two later merges): top 12 are the 10-06 merges above, then 33f0f2df, a8c46c08 (fix/cli-human-grants), 28d90641. Now preceded by 5d939ba8.
- `git grep -nE '^(<<<<<<<|>>>>>>>) ' main -- ':!*.md'` => 0 hits (re-run after main moved). Same check on *.md => 0 hits.
- No `=======`/marker leftovers in web_interface or scripts either.
- NOT verified: that main compiles or its tests pass (cargo forbidden; ports said root crate uncompiled). Treat the 38 unpushed commits as unbuilt until `bash scripts/cargo-reliable.sh check --lib` runs.

## Action list
1. Push main (after a root build) and the SDK branch (f1b663b); push GestionVeloraWebsite-2 main.
2. Run the atlas node test against main (fe269eba hand resolution).
3. Decide on Codex worktree uncommitted migrations/email sign-in/host CLI intent work (renumber or archive).
4. Triage fix/src-review-findings and fix/src-review-remaining (security fixes, never compiled); drop the rest.
5. Reset or rebase integrate/p0-consolidation on main (duplicate of 9eb98130).

Housekeeping: I wrote one file by mistake to a wrong scratchpad path (/private/tmp/claude-501/-Users-cno/hyper-stigmergic-morphogenesisII/...H_merge_state.md) and removed it with rm; the parent `-Users-cno` directory pre-existed. Scratch helper scripts/outputs are in .../scratchpad/audit/ (mergecheck.py, branchcov.py, cov1.txt, cov2.txt, allunmerged.txt, unmerged.txt, added.txt, main.txt, a.txt, m.txt, wt_mod.txt).
