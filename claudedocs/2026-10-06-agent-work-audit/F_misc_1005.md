# F_misc_1005 - audit of 35 / 49 / 51 / 50 / 48(41) (read-only)

Method: no tracked file touched; no cargo. Verified on a scratch snapshot of `main` (efcd6d93) built with `git archive` into
`scratchpad/audit/main_snap`, with node_modules symlinked from the primary checkout. The merge-main worktree has no node_modules and
carries someone else's staged merge work, so it was not used. Package node_modules in the primary tree come from a different branch.

## Digest-to-commit mapping (two corrections)
- Digest 35 (oh-my-lisp) -> commit 565e6687 "integrate: consolidate Company OS runtime changes" (496 paths, +11,877/-31,066).
- Digest 48 (2033, Zeron desktop Bots/AgentChat UI) did NOT produce c5f3168e and made no commit. c5f3168e came from digest 41
  (2026-10-05T0807, durable child-log + stale-token UX). Digest 48 edits live only as dirty files in external/company-os-desktop.
  Its last message is mid-flight (rebuild eating disk, install pending). No evidence the UI the user kept rejecting was resolved.

## 9b946c71 Build & disk (digest 49)
Asked: "ideal to manage rust/cargo/space from Company OS" then "do it". Codex proposed a panel with previewed, confirmed cleanup, and
shipped a read-only inventory plus a copyable `cargo clean` string. That is a defensible scope cut, but not "manage".
- UNVERIFIED Rust: Codex's own final says "Rust compilation remains unverified: Cargo hit EPERM". rust_space.rs (464 lines) was committed
  uncompiled. Red-squigglies warned "no nearby test change". No `#[cfg(test)]` in rust_space.rs. No TS test. My read found no obvious
  compile error (fs2 is a non-optional dep, repo_root/no_db/verify_company are reachable). I could not compile it.
- Defect, rust_space.rs SCAN_ENTRY_LIMIT=250_000 (top of file): a debug `target/`, `~/.cargo/registry` or rustup toolchain can exceed 250k
  entries. The scan is then `complete:false`, sizes are understated, and `clean_reason` disables cleanup ("scan was incomplete").
  Cleanup may never be offered on a real repo this size. No test or measurement of this. Unconfirmed, plausible.
- Defect, authz/DoS (`get_rust_space`): gated only by `verify_company` (company exists). Any company principal can force `cargo metadata`,
  `ps -axo comm=` and four up-to-250k-entry filesystem walks per GET. It returns host path hints, free bytes and compiler process counts.
  No owner/admin gate, no cache or rate limit. Cross-tenant host info leak on a hosted multi-tenant deployment.
- Minor: if HOME is unset, `unwrap_or_default()` yields an empty PathBuf, so `cargo_home.join("registry")` becomes a cwd-relative path.
  The panel copy "Cargo reports about X" is wrong; the figure is the console's own scan.
- Docs/UI otherwise consistent with code (cleanup limited to workspace-local non-symlink target, complete scan, no active cargo/rustc).
- Tests: none added. Existing Openvid/UX contracts unaffected. ux-accessibility-contract 6/6 pass.

## b9bfe9d2 GSS in Video Studio (digest 51)
Asked: "video studio should be able to use this [gss-lang.dev]". Delivered: a new "Build a scene with GSS" step in OpenvidStudioPanel.tsx
(+2 URL consts): "Open GSS Playground" and "Read GSS docs" links, plus renumbered steps and text. Nothing consumes GSS.
- Under-delivery: Codex's own plan said "integrate GSS as a usable shader source in the render pipeline". It settled for two outbound links
  plus "pick the GSS tab in Openvid's screen-share prompt". It did not look at the Remotion pipeline (web/remotion-company-console-ad) or
  at GSS's documented scene embed API, which it noted but declined to use. If "video studio" meant the local video-studio product
  (see memory), this commit does not touch it. Ambiguity never raised with the user.
- URLs verified live: /playground and /docs return 200 (both also resolve from the .html forms Codex browsed).
- `data-testid="gss-playground-button"` is added but no test references it. Surface-contract test not extended. Existing
  openvid-studio-surface-contract 4/4 pass and openvid-studio-model 6/6 pass (needs NODE_OPTIONS register-tsconfig-paths import).
- Codex said "Tests and builds were not run". Console `tsc --noEmit` passes on main (below).

## 560f6bd2 TypeScript safety gate (digest 50)
Asked: review the "strict types as proof system / ban `as any`" note and implement. Delivered: scripts/company-os-typescript-safety.mjs,
CI wiring, a docs page, agent-red-squigglies hook, and removal of `any`/casts in 6 services' source and tests.
- Gate on main passes: `PASS (744 source files, 11 strict tsconfigs)`, exit 0 (Codex reported 746/11 on its tree).
- Seeded known positive (per lesson): added a file with `as any`, `Array<any>`, `p: any`, `@ts-ignore`, bare `@ts-expect-error`, plus a
  non-strict tsconfig. 9 findings, exit 1. It detects all of them. Cleaned up (scratch only).
- Defect (false positives): the comment check uses a raw `ts.createScanner` and is not parse-aware. A `// @ts-ignore` inside a
  template literal after `${}` or inside JSX text is flagged (reproduced: services/zz/a.ts:9 and b.tsx:1). It will block legitimate
  code generators and fixtures. A tsconfig that gets strict only via `extends` is rejected, since only the file's own `strict` is read.
- Gap (honest in the docs): only `any` and suppression comments are banned. `as unknown as T` and `Function` pass.
- No tests for the gate script itself. There is no regression test that CI turns red on `any`.
- Typechecks on main snapshot: console `tsc --noEmit` PASS (no output); agent-chat-harness, claude-harness, company-os-desktop-mcp-server,
  company-os-mcp-server, executor, vendor-cli-shim `npm run typecheck` PASS (exit 0 verified for 2, silent output for the rest);
  SDK `tsc -p company-os-sdk/typescript` PASS with no node_modules (SDK has no deps). company-os-attune: NOT verified (no node_modules;
  Codex's ENOTFOUND on npm ci, then borrowed @types from another package). The new CI job `npm ci`s it, so it is untested in real conditions.
- Tests run on main snapshot: company-os-mcp-server `npm test` 220/220 pass (first run 218/220, caused by my snapshot lacking crates/ and
  schemas/, not a code fault); desktop-mcp-server 19/19; vendor-cli-shim 34/34; company-os-ci-coverage-contract 8/8.
- Defect (behavior change, claude-harness/src/ax_runner.ts `buildAxAI`, ~L117-143): the `as AxAIArgs<string>` assertion hides a key
  change. Non-ollama providers now get `apiURL: provider.url`. Before, `url` was passed and ignored by non-ollama Ax args. `provider.url`
  comes from the request `url` or env OLLAMA_URL/HSM_AX_OLLAMA_URL, so an OpenAI/Grok/OpenRouter Ax turn with OLLAMA_URL set (or a
  request `url`) now sends the provider API key to that URL. I confirmed in @ax-llm/ax index.d.ts that OpenAI-family args accept `apiURL`.
  Anthropic and Gemini args do not.
- Defect (ax_runner.ts optimizeAxTurn): the `flow()` pipeline was replaced by `AxGEPA.compile(ax(signature), trainset with extra
  `expected_ship` field)`. The comment claims the label is kept from the model; not verified. Zero tests cover ax_runner.ts (no ax test
  file in claude-harness). `resolveAxProviderName` now throws for any provider not in {anthropic,google/gemini,grok/xai,ollama,openai,
  openrouter}. It previously passed any binding provider string through, so this is a silent narrowing.
- tool-definitions.ts: `z.record(z.unknown())` becomes a recursive `z.lazy` JSON schema in about 15 tool inputs. It is stricter at runtime
  (rejects non-JSON values) and emits recursive $ref in each tool's advertised JSON Schema. Repo compat tests pass, but strict-schema MCP
  clients (some OpenAI/Gemini function-schema validators) often reject recursive $ref. Not tested against real clients.
  The wrapper also re-parses input a second time (`z.object(schema).parse`) after the SDK already did.
- Codex said "No tests were run for this commit request". True at commit time; the numbers above are mine.

## c5f3168e stale-session recovery (digest 41, not 48)
Asked: "make sure the Traces 'invalid principal token' error isn't a problem every time, super UX friendly". Delivered: broker refresh-after-
rejection, safe-read single retry in the /api/company proxy, status-aware company-session GET/POST, trace stream/query auth-aware retry,
a "Reconnect access" banner in ExecutionTracePanel, and one test file.
- Tests: company-access-recovery.test.mjs 5/5 pass (with the same NODE_OPTIONS as `npm test`). The concurrency/single-flight and
  late-rejection cases are real behavior tests (the helper module did not exist before).
- DEFECT (orphaned tests): web/company-console/package.json at main has 0 references to company-access-recovery.test.mjs. It is in no
  `test` or `test:*` script, and no CI step names it. `npm test` and CI never run it. Codex's session also edited package.json (adds only
  the delegated-child-log script, in the working tree, uncommitted); the recovery test was never wired.
- No route-level tests: GET/POST company-session and the proxy retry glue (`recoverHumanCredential`) are untested.
- Defect, company-session/route.ts GET: on a `rejected` desktop principal it calls `clearActiveCompanySelection(companyId)` and returns
  401. A transient 401 from Rust after one refresh (restart, key rotation) wipes the user's saved desktop company selection. The 503
  copy promises "Your company selection is saved", but this path does the opposite. A 200 with a mismatched body is also classed `rejected`.
- Defect, ExecutionTracePanel "Reconnect access": it only calls GET /api/company-session. When the earlier GET 401/403 already cleared
  HUMAN_COMPANY_COOKIE, that GET returns `{ok:true, active:false}` and the button yields the generic error text and cannot recover. Only
  the company selector (POST) can. The banner says "Reconnect here".
- `companyAccessErrorResponse` maps 403 to HTTP 401. POST failures that used to be 403 are now 401. Non-exchange errors in the proxy
  (invalid company, missing device identity) also become 401 instead of 403. Console checks 401 in some places (WorkspaceContext keys on
  body.error text), so the changed codes could trip future clients. No consumer I read breaks today.
- I did not run the full `npm test` for the console. A partial run of vocabulary-diet-contract fails 2/3 on main AND on the 9b946c71^ shell,
  so it is pre-existing and not caused by Codex; workspace-page-pattern/product-surface failures were snapshot-limited (missing src/), inconclusive.
- LEFT UNCOMMITTED from the same session (user asked "stage and commit" for the whole work; only 8 token-recovery files went in):
  delegated-child-log.ts, DelegatedChildLogDisclosure.tsx, delegated-child-log.test.mjs, services/companyos-durable/{session,storage}.mjs,
  scripts/provider-session-history.py, docs/company-os/DURABLE_SESSION_HISTORY.md (all untracked), plus modified WorkspaceRightRail.tsx,
  companyos-durable main.mjs/package.json, cli.ts, client.ts, http_companies.rs, run_execution_events.rs, company_os_tools.rs etc.
  `git log --all` shows delegated-child-log.ts was never committed on any branch. The user's headline request (report-to-child-log
  integration) is not in main.

## 565e6687 oh-my-lisp / persistent workbench (digest 35)
User: compare with oh-my-lisp -> "borrow the persistent workbench idea" -> go ahead -> "stage all uncommitted code, commit, look if they
are mergeable". Codex did a sound design choice: immutable named, versioned pointers to ExecutablePlanV1 (not a mutable Lisp image).
- Workbench code reads coherent: migration FK/RLS/append-only trigger match sibling tables; advisory lock + FOR UPDATE serialize version
  allocation; `plan_tool.rs` validates the full child-plan graph, scope, and full-lane-only saves. Codex was honest: "cargo check --lib
  passed; tests not run; migration not applied".
- ZERO tests for the feature: no `#[cfg(test)]` in workbench_store.rs or plan_tool.rs, nothing under tests/ mentioning workbench. The
  migration was never applied. `register_helper_version`/`list_helpers`/`load_helper` use `pool` directly under FORCE RLS (same pattern
  as executable_plan_store, so consistent but unproven). `company_id ON DELETE CASCADE` plus a BEFORE DELETE append-only trigger means
  deleting a company that has helpers would raise 55000 (probably blocks company deletion).
- Design risk: any full-lane agent can save a shared helper with fixed write/patch effects; later tasks run it. There is no review/
  promotion step (the doc says so). Effects still go through ordinary tool authorization.
- The "stage everything" commit is a 496-path sweep: +11,877/-31,066, including deletion of src/main.rs (-15,066), src/database.rs,
  personal_agent, hypergraphd, hsm_a2a_adapter, hsm_gepa and typedb/*, plus Cargo.toml removal of legacy-roodb/legacy-binaries/mysql_async.
  That was other sessions' runtime-consolidation work, swept in unreviewed, also a `.beads/beads.db-fsqlite-ns-use` binary.
  Stale refs remain on main: docs/company-os/ARCHITECTURE_EXTRACTION_LEDGER.md (A7: binaries "explicitly require the feature"),
  BINARY_CONSOLIDATION_CATALOG.json entries, and a Cargo.toml comment mentioning personal_agent.
- "Mergeable" check was only ancestry (parent a29999c3 = origin/main). Codex said the merge-tree probe was blocked and there was no
  build/test of the commit; 22 ESLint complexity warnings and a timed-out Rust complexity scan were waved through.
- OUT-OF-SCOPE BUT SERIOUS (found while checking migration versions): main has two migrations with the same version
  `20261001100000` (human_only_decisions.sql and trigger_delivery_state.sql). sqlx keys `_sqlx_migrations` on version, so the second
  fails to apply. Not caused by these five commits (merge of independent branches), not compiled or applied by me.

## Asked-but-not-done / loose ends
- 9b946c71: no governed cleanup action (only copy-paste command), Rust uncompiled, no tests.
- b9bfe9d2: no real GSS integration; no test; interpretation of "video studio" never confirmed.
- 560f6bd2: gate untested; Attune typecheck never truly run; ax_runner behavior changes untested.
- c5f3168e: tests not wired into `npm test`/CI; the child-log feature and durable-history work left uncommitted/untracked.
- 565e6687: workbench untested/unapplied; consolidation deletions unreviewed; duplicate migration version on main.
- Digest 48: Zeron desktop Bots/AgentChat UI rework left dirty in external/company-os-desktop, unfinished.
