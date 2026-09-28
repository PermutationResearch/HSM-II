# Git worktree and uncommitted-change audit — 2026-09-28

Snapshot: 2026-09-28 04:26 UTC, after commit `703d1dd6`. The companion
[path inventory](git-worktree-inventory-2026-09-28.tsv) records every path
reported by `git status --porcelain=v1 -z --untracked-files=all` in all 32
worktrees. It has 959 path rows and SHA-256 digests for untracked files.
SHA-256 of the TSV at capture: `a4337ed509088510db26bc3cc5015100165a7f942e880628da253d18a5326fbb`.
The audit files themselves were created after the capture and are excluded.

## Inventory

| Scope | Tracked dirty paths | Physical untracked files | Staged paths |
| --- | ---: | ---: | ---: |
| Main checkout | 154 | 666 (85 collapsed Git status groups) | 0 |
| Four substantive linked worktrees | 90 | 2 | 0 |
| Other 27 linked worktrees | 27 | 20 | 0 |

There are 32 worktrees total: main plus 31 linked. Twenty-four linked
worktrees are dirty and seven are clean. These are separate checkouts, not
evidence of 31 active agents. The linked worktrees with substantive source
edits are `ag3-adapter-type-guard`, `ag3-remaining-gaps`,
`src-review-findings`, and `src-review-remaining`. The other dirty linked
worktrees have 26 deletions of two recurring skill files, 20 untracked
artifacts or notes, and one modified machine-local launch configuration.

The 666 untracked main files include 324 source-review batch JSON records,
180 generated Company Console OSS package files, and 71 research/evaluation
evidence files. The remaining 91 are individually listed in the inventory;
they include source modules, scripts, tests, migrations, documentation,
images, and temporary files. The 108 fix and 108 review batch records are
syntactically valid JSON, but their own statuses include 34 `INCOMPLETE`,
four `COMPILE_RISK`, and one `WRONG_STATUS` review verdict. Their presence
does not establish a finished source-review pass.

## Main checkout integration findings

1. Four modified Rust module declarations depend on untracked files:
   `crates/hsm-agent-transport/src/cache_identity.rs`,
   `src/company_os/edit_format_selection.rs`, `src/plugins/mod.rs` and its
   subtree, and `src/repository_map.rs`. Committing only tracked Rust edits
   would leave a fresh checkout incomplete.
2. Modified memory embedding paths read new columns and functions defined
   only in untracked
   `migrations/20260927010000__memory_embedding_revision_fences.sql`.
   The untracked `20260925010000` task-index migration also remains to be
   attributed and verified. The shared-tree doctor warns on both.
3. `scripts/company-os-up.sh` sources the untracked cache-model preset;
   `src/company_os/colgrep_bridge.rs` embeds four untracked agent-research
   JavaScript files; and the Console package scripts require the untracked
   OSS packaging script. Each source bundle must be staged with its runtime
   inputs and focused tests.
4. Fourteen edited imported Hermes skills contain mechanical Claude-to-Codex
   substitutions that corrupt commands, model IDs, package names, URLs, or
   attribution. `skills-lock.json` names `skills/jevgrep/SKILL.md`, which is
   absent. The skill catalog checker does not detect either problem.
5. The proposed Honcho plugin relocation copies most former modules but
   removes the public `Peer` and `PeerKind` API. No current caller surfaced;
   the API removal still needs an explicit compatibility decision. Six links
   in the untracked source-review report still point to the former
   `src/honcho/` paths.
6. The `company-os-sdk` gitlink points to a clean local commit with no
   remote-tracking branch containing it. Seven tracked `agents/*.PNG` files
   are deleted without a proven replacement; two untracked root PNGs have
   different Git blob IDs. The modified Beads namespace marker should not be
   bundled into a code commit without governed ledger evidence.

## Linked branch integration findings

- The two AG-3 branches overlap each other and `src-review-findings` in
  source paths. `ag3-remaining-gaps` is five commits behind main and its
  migration names 12 still-unguarded owner/admin SQL routines. Its SQLx tests
  were not run. `ag3-adapter-type-guard` also has unrun SQLx tests and a
  failing rustfmt check. Neither is ready for a wholesale merge.
- `src-review-findings` reports unrun full Cargo checks and about 25 unrun
  SQLx tests, plus partial and decision findings. The 153 commits
  ahead of main on `src-review-remaining` affect 398 files; its only dirty
  path is a two-line comment. That comment is not evidence that the branch
  as a whole is integrated or verified.
- Six branches contain 32 commits ahead of main by ancestry. A clean
  `codex/review-required-approval-gate` commit is absent from main; current
  main still treats `ReviewRequired` as execution-allowed in two paths. The
  clean `fix/infra-review-p0s` branch contains additional root-confinement,
  tenant-ledger approval, and chat-history fixes absent from main, but has
  merge conflicts and unrun integration tests. `fix/review-p0s` largely
  duplicates it; merging both wholesale would duplicate patches.
- `feat/harness-token-efficiency` has 19 commits ahead and 12 behind main.
  Its version of migration `20260924010000__llm_gateway_cache_usage.sql`
  materially differs from the committed main migration. Preserve the
  existing migration checksum and use a later migration when integrating.
  Its note also calls out missing `.hsm-tool-results` exclusion and tests.
- Twenty-six repeated legacy skill deletions are checkout drift candidates:
  `blackbox/SKILL.md` was removed on main, while
  `hermes-agent/SKILL.md` remains present on main. Untracked Remotion skill
  copies match main byte-for-byte. Playwright captures and `.memoire` files
  are local artifacts. One launch config points to a machine-local untracked
  server absent from that worktree.

## Checks run in this audit

- `bash scripts/cargo-reliable.sh check --lib --offline` passed after
  rebuilding a stale `hsm-agent-transport` artifact. The first check used a
  cached pre-change transport API and failed with unresolved
  `CacheRequestIdentity`/`ProviderUsage` and missing `ChatResponse` fields.
  Source timestamps preceded the cached artifact; touching the transport
  crate forced the correct rebuild. Root library tests were not run: the
  repository's test wrapper requires 24 GiB free for the root link and the
  host had about 8 GiB free.
- The command registry initially failed two local-auth tests because its
  pre-existing `external-repository` side effect is not in the runner enum.
  Commit `703d1dd6` changed it to `external-system`, included the three
  already-present desktop release commands, and regenerated the architecture
  document. The 14 local-auth tests then passed; the command-architecture
  check and test, and three desktop release tests, passed.
- The OSS package verified 4,174 files. Focused checks passed: eight
  agent-research tests, one Solana MCP test, five harness-atlas tests, two
  Console OSS/task-group tests, the cache-preset shell test, 14 Python
  evaluation tests, and four skill-catalog tests.
- All 431 untracked JSON files parsed; 15 Python, 18 JavaScript, four shell,
  and five CSV/TSV files passed syntax or format checks; 143 image signatures
  were valid. The 24 untracked Markdown files had 1,370 local links checked
  under repository-root and relative-path conventions; six obsolete Honcho
  links remained. `git diff --check` passed for main and the four substantive
  linked worktrees. These format checks do not prove behavioral correctness.

## Commit disposition

The standalone command registry and generated-document pair was committed as
`703d1dd6` after focused verification. No other dirty path in the inventory
was staged or committed by this audit. The remaining changes require
feature-level integration, ownership decisions, or the checks listed above;
`git add -A` would combine incompatible and incomplete work.
