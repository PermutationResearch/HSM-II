# Lessons Ledger

A lesson is a mistake that happened plus the check that now stops it. When no check exists yet, the lesson names the check that would, and it is open work, not a rule to remember. A fix that lives in code with its own test does not need an entry here, and a lesson no check could ever catch is left out. Git history keeps the entries removed on 2026-10-17; `claudedocs/2026-10-17-rule-audit-hook-or-delete.md` lists them and the reasons.

## 2026-11-29: Verify the referenced composer states

- The Research composer first used colored backplates behind textarea text. The owner then supplied screenshots showing logo-bearing atomic tokens, yellow topic highlights, a company context panel and a comparison table; the earlier implementation did not cover those states.
- For this composer, verify company, topic and comparison states against the supplied references before calling the visual work complete. Keep the existing chat transport, but use the isolated Token Input editor for actual inline pills. Missing events, consensus and slides stay explicitly unavailable rather than borrowing sample figures.
- The owner then required coverage of every Research capability. Derive composer capabilities from the live tool registry, source manifests and public saved-object catalogs; branding examples must never become a supported-capability allowlist. Verify a newly registered tool/source, a company outside the examples, exact markets, saved objects and current-thread documents, and carry canonical selected references to the harness without changing the original authorization question.
- The universal preview then exposed tool forms, identifiers and raw fields as its main view; the owner asked for easy-to-understand visuals. Keep broad capability support behind a simple preview: useful figures, visual comparisons and short excerpts first. Parameters and evidence details are optional, and missing data must not produce grids of empty cards. Verify the collapsed default as well as the advanced controls at desktop and mobile widths with `node web/market-desk/tests/composer-universal-browser.test.mjs`.
- The owner then rejected static sample galleries and basic sparklines. Verify real retained source histories with labelled time/value axes, precise hover and keyboard values, and useful period/scale controls. Plot full bounded UI projections rather than model digests. A live Polymarket receipt omitted `kind`; identifying its exact history tool prevented showing `0.086` without its correct `8.6¢` unit. Keep that source-shape regression in `composer-visual.test.mjs` and verify price, funding interval and cents semantics separately.
- The owner clarified that the same treatment must cover all Research features, including sent answers. Inventory the actual registered capabilities, reuse the shared graph for timestamped answer results, and give every retained payload a structured table/record/document/status fallback. Share the projection between the host and client rather than maintaining separate inference rules. Representative family tests do not prove every provider payload was exercised; report them separately from the complete catalog inventory. Keep incompatible units in separate views and retain existing action controls.
- Verification: `npm --prefix web/research/ui run build:composer`, `node web/market-desk/tests/token-composer-browser.test.mjs`, and `node --test web/market-desk/tests/composer-context.test.mjs`. Browser fixtures identify their figures as test data; the host tests retain price evidence and reject missing or zero prices.

## Entry Template

- **Date:**
- **What happened:**
- **Check:** the hook, test, or command block that fails when it happens again, and the command that runs it. "None yet: <proposed check>" marks open work.
- **Source bead:** `bead:<id>@<fingerprint>` from `node scripts/bead-cite.mjs cite <id>`, when a Bead drove the lesson. `node scripts/bead-cite.mjs check` flags it once that Bead is reworded or reopened.

## Enforced

### 2026-08-19 — Never `git checkout --` a file you did not solely author

- What happened: in the shared checkout, `git checkout -- <file>` restored a file from HEAD to undo one small edit and destroyed about twenty lines of another session's uncommitted work.
- Check: `.cass/traumas.jsonl` (`trauma-git-worktree-destroy-2026-08-19`) blocks `checkout --`, `restore`, `reset --hard` and `clean -f` in agent shells. Undo your own change with the inverse edit.

### 2026-07-28 — Raw `br` is read-only

- What happened: direct `br close` kept incoming blocking edges, `br dep add` accepted closed blockers, and a bare `br close` once closed the last-touched issue.
- Check: `.cass/traumas.jsonl` (`trauma-raw-br-mutation-2026-10-17`) blocks raw `br` writes. `node scripts/br-governed.mjs` applies the postconditions and refuses a mutation with no explicit ID (`node --test scripts/br-governed.test.mjs`).

### 2026-09-15 — Never run whole-file rustfmt on a shared, dirty file

- What happened: other sessions' uncommitted hunks in the same file looked like formatting churn.
- Check: `scripts/hooks/rustfmt-staged.sh` checks HEAD's copy at commit and says to format only your hunks (`bash scripts/hooks/rustfmt-staged.test.sh`). Nothing stops a whole-file `rustfmt` before the commit.

### 2026-09-03 — Guard the monolithic root Rust test link

- What happened: a filtered `cargo test --lib` still linked the whole root test harness, filled the disk and destabilized the host.
- Check: `scripts/cargo-reliable.sh` refuses below `HSM_CARGO_MIN_FREE_KIB` (default 1.5 GiB), runs builds one at a time, and exits 66 when a filtered run selects zero tests (`bash scripts/cargo-reliable.test.sh`).

### 2026-09-15 — "Remediation completed" needs a test that a gate runs

- What happened: a first-run test passed by hand but sat outside `npm test`, so no gate would catch a regression.
- Check: on push, `node scripts/console-orphan-tests.mjs` fails on a console test outside the `npm test` chain. `scripts/console-orphan-tests.allowlist` holds the older orphans and may only shrink.

### 2026-10-17 — Tests run from a git hook inherit `GIT_DIR`

- What happened: the first push of PR #106 ran a fixture `git init` under the pre-push hook's `GIT_DIR`, which set `core.bare = true` in the shared config and broke every checkout.
- Check: `scripts/check-before-push.sh` unsets the `GIT_*` location variables; `bash scripts/hooks/pre-push.test.sh` fails with `core.bare=true` without that. None yet for a new test that spawns git outside the push path: give it an env with `GIT_*` filtered out.

### 2026-08-08 — Never quit or restart a running desktop host to get CDP

- What happened: launchers and supervisors restarted Codex/ChatGPT to manufacture a debugging port, against the user's requirement that the app stay open.
- Check: the Attune launcher and supervisor contract tests (`services/company-os-attune/src/hosts.test.ts`) run on push when that service changes. The push fails with the install command if its `node_modules` are missing.

### 2026-08-31 — An open desktop is not the current build

- What happened: an installed app or runtime that lagged the source was shown as current work several times; opening a window proved only that something launched.
- Check: `scripts/install-company-os-desktop-app.sh` publishes the runtime atomically and byte-compares the installed `hsm_console` (`bash scripts/install-company-os-desktop-app.test.sh`). It only helps when the installer is used.

### 2026-10-13 — ADD COLUMN on a whole-row-snapshot ledger table needs a rebase in the same migration

- What happened: three times (companies, runs, memory entries) a column change made every ledger snapshot drift from its row, so UPDATE and DELETE failed with "projection drift". It was fixed each time by a later rebase migration.
- Check: the pre-commit hook `ledger-column-guard` (`scripts/ledger-column-guard.mjs`) fails a migration that adds, drops, renames or retypes a column on a whole-row ledger table without rebase events in the same file. It derives the ledgers from the migrations; `--list` prints them. A provable exception says `-- ledger-rebase: not needed: <reason>`. Tests: `node --test scripts/ledger-column-guard.test.mjs`, which flag exactly the three incidents across every existing migration. Probe live drift as `hsm_company_migration_owner` with `TimeZone=UTC`, because psql renders `to_jsonb(timestamptz)` in the session zone.

### 2026-10-18 — An embedded picker selects by the owning app's live queue, not a saved index

- What happened: in the Tern Spotifast pane, `play-uri` replaced the playlist with one track, a two-minute stale-file guard disabled every saved row, and Spotify's Web API queue order differed from librespot's, so clicks reached the wrong song or none.
- Check: `python3 -B integrations/tern-spotifast/test_player.py` (selection then reselection, unchanged playlist context, expired saved queue, a different live queue, in-pane playlist picking). Run helpers with `-B` so bytecode does not hot-reload the plugin.

### 2026-11-30 — A new mutation route keeps its lock and revalidation where the auth inventory sees them

- What happened: the first web search gateway handler delegated to a `&PgPool` helper. The auth inventory follows delegates only through `Transaction<…>` or `ConsoleState` parameters, so it reported no authority lock and no revalidation, and flagged an unreviewed locking helper.
- Check: `node scripts/company-os-mutation-auth-inventory.mjs` (no new `classification_errors` or `undiscovered_locking_helpers` entry) and `node scripts/company-os-mutation-receipt-coverage.mjs` (the route names its receipt path). Keep `lock_mutation_authority_tx` and `revalidate_mutation_admission_tx` in the handler, or register a reviewed helper.

## Open: needs a check

### 2026-08-27 — A harness plugin can register tools named like the built-ins

- What happened: an omp plugin enabled by default registered `grep` and `read`, replacing the built-ins that governance was written against. An absent feature file turned every feature on.
- None yet: a check that fails when an installed harness plugin registers a tool name that is also a built-in. Disable overrides in `~/.omp/agent/extensions/pi-fff.json`; plugin inventory is in `tools/omp-extensions/README.md`.

### 2026-10-18 — Match the selected skin before recreating an app's look

- What happened: a generic charcoal Winamp treatment replaced the user's selected `chobits-chiii.wsz` skin, and a fixed size cap left most of the sidebar empty.
- Check: None yet: compare the rendered pane with the selected skin and the supplied layout. `python3 integrations/tern-spotifast/sync_skin.py` only imports the archive.

### 2026-11-01 — Message actions belong below the message

- What happened: copy and revert controls were placed beside the prompt and above the reply instead of under each message.
- Check: None yet: a built-console browser fixture asserting action positions and visibility (the earlier `web/console/e2e/message-actions-fixture.mjs` is not in this tree).

### 2026-11-04 — Email drafts use the real signature and attach what they promise

- What happened: a Gestion Velora draft lost its paragraph formatting and real signature, and a proposal promised a contract it did not attach.
- Check: None yet: a pre-send draft check for the configured signature and promised attachments.

### 2026-11-06 — An agent interface runs an agent, and builds the product asked for

- What happened: a keyword-routed demo and later dashboards and diagrams were presented in place of the requested chat-first, tool-using research agent, and a model invented a number in its summary.
- Check: None yet: a browser check of one live question through model, tool and result in the requested interface. `node web/market-desk/tests/local-research-workspace.test.mjs` covers the workspace server only.

### Contract tests that exist but no gate runs

Each lesson behind these is fixed in code, and its test carries the invariant, but nothing runs the test.
None yet: run each in `scripts/check-before-push.sh` when the branch touches its paths.

- `node scripts/runtime-inventory-contract.mjs`: flywheel anti-lock-in. Learned rules and selectors never feed canonical admission (2026-07-25).
- `node --test scripts/company-os-supervision.test.mjs`: a provider preset replaces the whole route, and auto-migrate-off skips schema-dependent workers (2026-08-20, 2026-09-03).
- `bash scripts/company-os-provider-broker.test.sh` and `bash scripts/company-os-provider-history.test.sh`: subscription bridges never fall back to ambient profiles, and session history outlives worktrees (2026-08-17, 2026-10-05). Also `npm --prefix services/companyos-durable test`, which already runs on push when that service changes.
- `python3 scripts/company-os-oauth-contract-tests.py`: provider OAuth contracts differ per provider (2026-09-07).
- `node scripts/verify-beads-ranking-consistency.mjs`: closed dependency edges are satisfied history, not cleanup (2026-07-28).
- `node --test scripts/shared-tree-doctor.test.mjs`: tag-only `push` workflows are not default-branch gates (2026-08-24).
- `npm --prefix web/company-console run test:cli-auth` (allowlisted outside `npm test`): compare a browser Origin with the forwarded public host (2026-10-03).
