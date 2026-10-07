# Audit: Codex + OMP/DeepSeek work, 2026-10-03 → 2026-10-06

Read-only audit. Scope: 62 Codex user/subagent threads (103 Codex guardian-review threads excluded),
7 OMP sessions on `deepseek-v4-pro`, and every git location they touched. No repo file was edited
except this folder. No cargo was run (root disk 8.3 GiB free; another session was already running
`cargo check` on `main`). Per-workstream detail with file:line evidence is in the sibling files A–H.

Snapshot at audit end: `main` = 2369440e, **38 commits ahead of origin/main (a29999c3), unpushed**.
Checked-out branch `integrate/p0-consolidation` is ~33 behind `main` with ~73 dirty files.
`main` moved twice during the audit (another session merged feat/proactive-partials and the grant renewal).

## Where the work lives

| Location | State |
|---|---|
| main repo, 10-03 Codex CLI/MCP/OMP commits | pushed (ancestors of origin/main) |
| 565e6687 "integrate: consolidate" (496 paths, −31k lines) | in main, unpushed; swept in all 7 DeepSeek sessions + several Codex sessions |
| 9b946c71, b9bfe9d2, 560f6bd2, c5f3168e (10-05) | in main, unpushed |
| 10-05 audit-delivery slices, durable session storage, delegated-child-log, Tern v2, surface e2e fixture | **dirty tree only** on integrate/p0-consolidation, never committed |
| external/company-os-desktop | 2 unpushed commits (63241174, b6748525) + 18 dirty files (3 bundles, Bots redesign unfinished) |
| feat/zeron-bots-roster-git-surfaces (fork) | unpushed, unmerged, conflicts with dirty agent_groups.rs rewrite |
| .claude/worktrees/bots-server | uncommitted server 403 allowlist for human group creation |
| external/company-os-desktop-v0299 (13 dirty) | superseded, safe to drop |
| company-os-sdk (nested, gitlink) | 11 dirty files (resolve_context client); 2 local commits not on its remote → fresh clone of main can't fetch the submodule commit |
| ~/.codex/worktrees/authority-boundaries | 130 modified + 20 untracked (10-01), 6 migrations whose versions now collide with main's |
| /private/tmp/tern-video-block-work | tern-video-block work exists ONLY here (temp dir), 2 local commits + uncommitted fix |
| ~/GestionVeloraWebsite-2 | clean, 1 unpushed commit (42bcc05) |
| fix/src-review-findings, fix/src-review-remaining | stranded security fixes (~25% of lines in main); need re-port, not merge |

## Blocking / high severity

1. **Duplicate migration version on main** — `20261001100000__human_only_decisions.sql` (on origin, applied on dev DB)
   and `20261001100000__trigger_delivery_state.sql` (arrived via feat/proactive-partials merge 5d939ba8 today).
   `crates/company-os-core/src/database.rs:95` uses stock `sqlx::migrate!`; expect startup migration failure on an
   already-migrated DB and trigger_delivery_state never applying. Not runtime-tested. Renumber before pushing main.
2. **Desktop governance checks are dead code at the committed fork HEAD** — `verified_governed_native_contract`,
   `exact_model_config_warrant`, `company_os_authorization_required`, `governed_permission_mode_set` in
   `crates/harness/src/acp/mod.rs` have only test callers (likely a v0.2.99 merge loss). Codex's dirty warning cleanup
   gates them `#[cfg(test)]`, hiding the signal. Verified by grep.
3. **Cross-tenant reads still open (review R1)** — `list_companies`, `get_company`, `get_memory`, `list_memory` take no
   principal. Also open: R2 company deletion leaves blobs/files, R10 caller-supplied `run_id` on external-effect approval.
4. **Grant renewal may not survive token rotation (D1, plausible, not live-tested)** — refresh revokes all other active
   access tokens for the CLI session (`src/company_os/cli_auth.rs` ~633–668); `terminal-chat-client.ts:80-90` pins the
   launcher's access token with no 401 refresh. If the MCP sidecar refreshes first, the 20-min renewal can 401.
5. **Bots 1:1 chat is not the agent** — `BotChatSeed::fold_into` makes a local model chat prefixed "You are <bot>",
   not a run under the company agent identity (dirty desktop code).
6. **ax_runner key leak risk (560f6bd2)** — OpenAI-family providers now get `apiURL` via an `as AxAIArgs` cast; with
   `OLLAMA_URL`/request `url` set, the API key goes to that URL. No ax_runner tests.

## Medium

- 9b946c71 Build & disk inventory: never compiled (Codex hit EPERM), no tests, any company principal can trigger
  `cargo metadata`/`ps`/fs walks and see host paths.
- 565e6687 deleted `src/main.rs` (15k lines), `database.rs`, gepa, dks, legacy bins — consistent with DeepSeek's RooDB
  retirement and `default-run = hsm_console`, but undisclosed in the commit message; docs/scripts still reference them.
- Migration `20261004030000` comment is wrong (SELECT * views don't auto-expand); harmless because `040000` recreates
  the view and both ship together. Dev DB stops at `20261004020000`.
- Tern plugin `timer` hook exceeds Tern's 50 ms budget and gets disabled (tern.log 01:09/02:02/02:13 today) → status
  segment freezes.
- Runs admitted before the dirty `run_capability_evidence.rs` change will 409 on finish; two runs stuck "running".
- c5f3168e: rejected principal on GET wipes saved desktop company selection; recovery test not wired into any `test` script.
- Dirty `context.rs:227` resolves agent role by name, not token principal id.
- Dirty `external_adapter.rs:2756`: cancelled-never-claimed external runs refuse claims forever, nothing settles them.
- MCP server suite on dirty tree: 213/214 (`omp-integration.test.ts` mock lacks the new `localBearer`).

## Asked but not done

- Pi agent in a self-redeploying Durable Object (OptChat memory): never built; `companyos-durable` is a local SQLite sketch.
- Agent-facing memory zoom tool: expand exists only on HTTP/console routes; compression is extractive truncation.
- "Collapse 104 event/receipt tables": 1 of ~104 migrated.
- Desktop background/wallpaper question (10-03): never diagnosed. Incognito chat / model hub: not built.
- GSS in video studio: two links + capture instructions only; no GSS source consumed.
- tern-video-block: nothing landed in the repo.
- Review sections 144–187, 231–238, Velora comparison: not covered.

## Verified passing (this audit)

MCP server on main 226/226; chat-finish 5/5; OMP extensions 10/10; governance hook 40/40; launcher test PASS;
run-story contract 9/9; delegated-child-log 6/6 (via `npm run test:delegated-child-log` only); console `tsc` 0 errors;
TS safety gate PASS (744 files) and catches a seeded positive; claude-harness 24/24; agent-chat-harness 10/10;
companyos-durable 6/6; SDK contract 46 ops; isolated Postgres surface-runtime e2e passed; no conflict markers on main;
all 12 merges of 10-06 carried their branch content (atlas hand-resolved 17/15 vs 18/14 — not re-tested).

## Not verified

Any Rust compile or Rust test on main or the dirty tree; every new sqlx regression test from Codex/DeepSeek (none
ever ran, no red/green proof); live host/DB/OMP sessions; desktop app build.
