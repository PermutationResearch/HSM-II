# Plan: Scion-style VCS, Grok-style bot, Marina/Geist/Kumo UI, market readiness

Date: 2026-10-15. Status: **approved 2026-10-15.** Slices UI-1, VCS-P0, MKT-1 and BOT-1 are committed on local branches and not yet pushed.

| Slice | Branch @ commit (worktree) | Verified | Not verified |
|---|---|---|---|
| UI-1 | `feat/console-marina-restyle` @ 51c2c44a3 (`/Volumes/HSMAuditBuildCache/wt-ui-marina-restyle`) | Contract and money-format tests pass. WCAG AA contrast passes in both themes. Browser-checked in dark and light at 1280px and 400px. | Typecheck has 7 errors and console tests have 2 failures, all from missing packages in the shared `node_modules` (the affected files are unchanged). The real table pages were not seen with data (no backend). |
| MKT-1 | `fix/market-honest-claims-auth` @ 12f39bd49 (`…/wt-mkt-honest-claims`) | Operator-auth test passes 5/5 and fails 0/5 without the fix. Shellcheck and gitleaks pass. | `company-os-up.sh` was not run for real. Local console sign-in now needs the key from `~/.hsmii/company-os-operator.secret`, unless `HSM_OPERATOR_AUTH_OPEN=1` is set. |
| VCS-P0 | `feat/vcs-merge-engine` @ 112d78103 (`…/wt-vcs-merge-engine`) | Crate tests pass (1 unit + 36 integration + 1 doctest). Breaking rule row 1 turns 9 tests red. rustfmt is clean. | Not yet wired into the root crate (that is P1). |
| BOT-1 | `feat/bot-mention-routing` @ 5da0dfb73 (`…/wt-bot-mentions`); Zeron `feat/bot-mention-readiness` @ 41e1e469 (`…/wt-zeron-bot-mentions`) | Mention-rule tests pass 11/11 via `rustc --test`; disabling routing turns 6 red. | **UNCOMPILED:** neither the root crate nor `zeron-ui` was compiled, and the new sqlx test did not run. The build-cache volume had 2.9 GiB free and the disk guard refused to start the build. No live smoke test was run (Postgres is down). |

Owner decisions on 2026-10-15:
- The bot covers both meanings: an @mention bot in any thread, and a chat assistant with connectors.
- **Pricing:** "do what most tech companies offer". Most of the products surveyed (Zed, Cursor, v0, Replit, Raycast, Bolt, Lovable) use pattern **B**: a subscription with included usage, overage near list price (Zed: +10%), and BYOK. Closed models stay BYOK until each provider approves a markup in writing. Local Ollama is free.
- **Pricing caveat:** Stripe subscriptions are not available to Québec customers, so choose a merchant of record (e.g. Paddle) before building billing. Billing is not part of the first four slices.
Sources: six read-only research subagents (2026-10-15). File paths are cited inline. Design tokens: `claudedocs/2026-10-15-company-os-design-spec-marina-geist-kumo.md`.

Decisions already made by the owner:
- VCS features are built on the existing VCS broker. We do not adopt Scion itself.
- The bot should behave "exactly as Grok bot does".
- The redesign starts with console tokens and table pages.
- Models: credits with a percentage margin. See section 4; a decision is still needed.

## Order of work

| Slice | Work | Why first | Blocked by |
|---|---|---|---|
| 1 | Console tokens and table restyle (UI-1) | Pure frontend; can be verified in the browser today | Nothing |
| 2 | VCS P0: `vcs_merge` pure Rust module (VCS-P0) | No DB and no broker; one gated `test --lib` run | Free disk ≥4 GiB; serialized build queue |
| 3 | Bot slice 1: mention routing, persona, free model, health (BOT-1) | Fixes the cosmetic-only `@` and the dead persona path | Local server is down: no Postgres or Docker (`~/.company-os-desktop/logs/company-os-agentchat.log`) |
| 4 | Honest README and website pass, operator-secret default (MKT-1) | Cheapest market-readiness win | Nothing |
| 5+ | VCS P1–P5, bot slices 2–3, Zeron restyle, billing | Each needs the slice before it | See each section |

All implementation happens in worktrees off `origin/main`, never in the shared checkout. Each slice gets its own branch and PR.

## 1. Landing without a merge queue, partial checkouts, history, Git import (VCS)

Architecture (from the design subagent):
- **Store.** The broker owns one bare Git store per `(company, repository)` at `vault/stores/<company>/<repo>.git`. Agents never see it.
- **Refs.** Postgres is the authority for refs (`company_vcs_refs`, which holds a version per ref). Git refs are a copy that the broker repairs at startup.
- **Landing.** The broker rebases outside any transaction. It then calls `company_vcs_land_commit`, a SECURITY DEFINER function that runs one short transaction:
  1. take the company authority lock;
  2. `UPDATE … WHERE version = $v`;
  3. write the ref log and landed index;
  4. write a `governance_events` receipt.
  On a conflict it retries with jittered backoff, staying within the broker's 180 s response timeout.
- **Merge engine.** A deterministic Rust merge (`line-diff3-v1`) using `similar`. The installed Apple Git 2.39 has no `merge-tree --merge-base` and no `git replay`. Conflicts come back as data, never as markers.
- **Change IDs.** Rebased commits keep jj-compatible `change-id` headers, so retries are idempotent.
- **Partial checkouts.** A shared blob cache (`vault/blob-cache`, hash-verified, LRU, honours a free-space floor) is filled from `ls-tree` limited to the requested paths. Files are cloned into staging with `fclonefileat`, then published with `RENAME_EXCL` as today.
- **History.** A broker operation `QueryHistory{log|blame|diff|is_ancestor|merge_base|read_path}` runs against the store. Output is capped at 1 MiB.
- **Import.** `ImportGit` is admin-only and needs approval. It walks history in topological order, records a deterministic change ID per commit, and keeps a `company_vcs_git_mappings` table. Re-running it imports only new commits.
- **Placement.** Everything lives in the `vcs-broker` plugin family (R2a). Routes go under `/vcs/repositories/:repository_id/…`. Tools are `company_vcs_land`, `company_vcs_history`, `company_vcs_sparse_set`.

Phases. Each one is proven red-then-green, and builds run one at a time through `scripts/cargo-reliable.sh`.
- **P0.** `vcs_merge` pure module: table tests for every Scion §8.3 rule, binary-file detection, adjacent hunks, file/directory conflicts, and byte-identical determinism.
- **P1.** Per-repository store, refs ledger and fast-forward-only land. sqlx tests on the 5499 test cluster:
  - when two compare-and-swap updates race, exactly one wins;
  - a retry is idempotent;
  - row-level security denies cross-company access;
  - revoked capability and safe mode are refused;
  - a receipt is written.
- **P2.** Rebase plus the retry loop: a race forces a retry, same-line edits return conflict data, disjoint edits merge.
- **P3.** History queries.
- **P4.** Importer: incremental re-run, fidelity, and rejection of gitlinks.
- **P5.** Partial checkouts and blob cache: a corrupt entry is fetched again, CoW block sharing works, and edits outside the checked-out paths are refused.

Each phase that adds a broker operation needs a privileged broker reinstall and the adversarial matrix in `docs/company-os/VCS_BROKER_MACOS.md`.

Open questions for the owner:
1. Should P1 wait for the open broker P0 bead `hsm-e3q`?
2. When a land overlaps another agent's exclusive file lease, should we warn or block? Recommendation: warn, matching `DEV_SESSION_FILE_LEASES.md` phase 1.
3. Who may approve agent lands to `main` and `release/*`?
4. Should the blob cache be shared across companies or partitioned? Recommendation: shared, readable only by the broker.
5. May we install Homebrew Git ≥2.45 as a test oracle for the merge engine?

Out of scope: Scion's per-path read ACLs and history filtering, and redaction without rewriting history. Company OS has no per-path read policy today.

## 2. Grok-style bot in Zeron (BOT)

**What "Grok bot" means is ambiguous; the owner needs to confirm.**
- The @grok pattern on X: tag the bot in a thread, it reads the thread, and it replies in place with sources. This is secondhand; help.x.com returned 403.
- The "Grok Bot" agent that connects to remote MCP servers. The 2026-10-14 plan (`claudedocs/2026-10-14-grok-marketplace-remote-mcp-deploy-plan.md`) covers listing Company OS in that marketplace.

The plan below covers both: an @mention bot in any thread, a chat assistant, and connectors over MCP.

Today, verified in code at the desktop fork HEAD:
- Tapping a bot creates a server "room". `post_group_turn` (`src/company_os/agent_channel.rs:3082`) creates one task per member for **every** message.
- The `@` picker only inserts text. The server has no mention routing.
- The bot's persona reaches the model only through `BotChatSeed::fold_into`. Its caller, `prepare_bot_chat` (`crates/ui/src/composer.rs:5641`), has no callers.
- The default model is `openrouter/free`. Ollama is accepted server-side, with fallback `ollama/qwen2.5:1.5b`.
- A group task runs only if three things are in place: an adopted model, an agent adapter, and the 15 s dispatch tick. None of these is shown to the user.

Slices:
- **BOT-1.** Server: mention routing in `post_group_turn`. Only `@handle`s get tasks; in a 1:1 room the single bot does.
- **BOT-1.** Persona goes into the group-turn task spec.
- **BOT-1.** Model: an installed Ollama tag first, then `openrouter/free`.
- **BOT-1.** The UI says why a bot can't answer: no DB, no model, or no adapter.
- **BOT-1.** Proof: `scripts/agent-chat-endpoint-check.sh`, then a 2-message live smoke via `scripts/company-os-harness.sh smoke`.
- **BOT-2.** Grounded answers: company-record search with cited sources (tasks, memory, runs, documents), plus "Explain this" on tasks, runs, traces and diffs. The reply chain is the history, following the llmcord (MIT) pattern.
- **BOT-3.** @bot inside task, run and trace threads, not just on the Bots page. Optional web search with citations. Connectors via the existing MCP server. Image input last.

Reuse: llmcord (MIT) and LibreChat (MIT) as pattern references. Do not fork Open WebUI ≥0.6.6, whose branding clause is not OSI-approved.

Risks:
- Zeron lives in an untracked fork, `external/company-os-desktop`, with no reachable remote.
- Several bot fixes were never compiled.
- `br` is broken by duplicate id `hsm-2wr4` (`.beads/issues.jsonl:434`).

## 3. UI: Marina, with Geist and Kumo (UI)

Target, measured from Marina's live DOM:
- **Ground and text:** a near-black blue-tinted ground (`#010202` bg, `#040608` card, `#161b20` border) and warm off-white text `#f1eee7`.
- **Accents:** mint `#4ae2ac` for interaction and state, amber `#f6ca70` for money and rank.
- **Type:** Geist UI and Geist Mono for KPIs.
- **Tables:** 12px text, 10px uppercase headers with 0.7px tracking, 53px rows, no shadows. Depth comes from 1px borders and tint steps.
- **Rank:** colour only (top 3 in amber).
- **Money:** compact (`$4.54M`).

The light theme is a design choice, not a measurement, and needs a contrast check. Fonts: Geist is OFL. Drop IBM Plex. Do not copy Marina's logo or Cloudflare orange.

Seams, from the inventory subagent:
- **Console.**
  - `web/company-console/app/globals.css` is the single token file. It is light-first and uses the OS dark preference.
  - `tailwind.config.ts`.
  - `app/layout.tsx` loads fonts; Geist Mono is loaded, Geist Sans is not.
  - `@layer components` classes: `pc-page-title` in 42 files, `pc-panel` in 24, `pc-table-row`.
  - shadcn primitives: `button` is imported in 115 files.
- **Zeron.** `crates/theme/src/builtins.rs` (`zeron_dark()` line 239, `zeron_light()` line 273) and the constants in `crates/ui/src/theme.rs`.

Slices:
- **UI-1.** Tokens in `globals.css` and `tailwind.config.ts`, plus Geist Sans.
- **UI-1.** Retune `pc-table-*`, `pc-panel` and the nav link classes.
- **UI-1.** Leaderboard pilot on `radar` (ranked next moves) and `costs` (spend by agent).
- **UI-1.** Verify with typecheck, console tests, and a browser check in light and dark at desktop and 400px.
- **UI-2.** `ConsoleAppShell.tsx` and `WorkspacePagePattern.tsx`.
- **UI-2.** Then `beads`, `fleet`, `agents`, and the audit "D" pages.
- **UI-3.** Zeron palette in `zeron_dark()`/`zeron_light()`, then `data_table.rs`, `badges.rs`, and the Bots page.

Conflict to resolve: `.impeccable.md` and the related docs still describe a dark-only Nothing system. Update them to the new system in UI-1 so later agents do not revert it.

## 4. Crediting users for models and taking a margin (BILLING)

What the market does (official pricing pages, fetched 2026-10-15):

| Pattern | Who | Margin |
|---|---|---|
| Fee on credit top-up; tokens at provider price | OpenRouter (5.5%, 8% business; BYOK free to $25k/mo, then 5%), Cloudflare AI Gateway (5%) | The fee |
| Zero markup | Vercel AI Gateway | None. The customer pays card fees; Vercel earns elsewhere |
| Subscription with included usage, overage at list +10% | Zed ($10 including $5 of tokens; +10%), Raycast, v0, Replit | The subscription spread |
| Credits that expire or are non-refundable | Lovable, v0 | Breakage |

Provider terms (must respect):
- **Anthropic: never serve users through a Claude subscription.** Pro, Max or Claude Code plans must not serve other users or be intermediated. This applies to the Company OS desktop subscription routes.
- **Anthropic API resale.** The Commercial Terms D.4 bar resale "except as expressly approved". Get Anthropic's written OK before marking up Claude tokens. Until then, Claude goes BYOK.
- **Mistral.** Keys must not be bought, sold or transferred, and end users must be bound by the same restrictions.
- **Gemini.** No general resale ban. Grounding results must not be resold.
- **OpenAI and xAI.** Not verified (403). Treat as BYOK until read.
- **Open weights.** Llama requires "Built with Llama". Apache/MIT models (most Qwen and Mistral, DeepSeek R1) require keeping the notices. Check each model card.

Recommendation (pick one):
- **A. Recommended.** Free local tier (Ollama). Hosted open models at cost +10–20%. Closed models BYOK with a small platform fee. Optionally, an OpenRouter-style 5–8% fee on credit top-ups.
- **B.** A $10–20/mo subscription with included credit; overage at list +10%; BYOK free.
- **C.** Top-up fee only, at 5–8%.

Plumbing:
- **Stripe Billing.** Credits apply only to metered prices. They cannot be stored value. Fees are 2.9% + CA$0.30 for cards plus 0.7% Billing. Stripe subscription plans are not available to customers in Québec, so check this before choosing B.
- **Merchant of record.** Paddle or Lemon Squeezy at 5% + $0.50; they file the taxes.
- **Québec.** GST 5% and QST 9.975%; registration from CAD $30k. This is third-party information; confirm with an accountant.
- **What exists.** `spend_events` already exists. The homepage promises "3,000 credits", but there is no metering code behind that.

**"Crediting the model" in the UI:** every bot reply shows the model, the provider and the cost in credits. Show licence attribution where it is required (e.g. "Built with Llama").

## 5. Market readiness (MKT)

The repo's own gate: `docs/company-os/supported-capabilities.json` says `releaseGate: "blocked"` and private-preview. 0 of 17 capabilities are release-supported, and 11 of the 13 must-prove items have no evidence. The last market-readiness run (2026-09-16) failed 18 of 20 gates.

Only the owner can do these (not engineering):
1. Make the GHCR image public.
2. Publish `@hsm/company-os-mcp-server` to npm.
3. Stand up `get.companyos.app`.
4. Sign and notarize with an Apple Developer ID.
5. Clear the GitHub billing block (CI has been dead since 2026-08-05).
6. Decide the licence and the open-core line.

Engineering, in ranked order:
1. **MKT-1.** Make README and website claims match the private-preview truth: the install path, the DMG, credits, "works with" harnesses, and the hosted features.
2. **MKT-1.** Never default to `HSM_OPERATOR_AUTH_OPEN=1` (`scripts/company-os-up.sh:1866-1868`). Generate the operator secret at install, and add `SECURITY.md`.
3. A scripted clean-machine first run (create company → model → proof task → AgentChat) that passes reliably and records evidence for the 8 first-run capabilities.
4. Land `integrate/desktop-cutover` (#67), fix the desktop-task-binding hang, and give Zeron a tracked remote.
5. Prove upgrade, rollback and purge on a clean machine.
6. Write a customer quickstart, a troubleshooting page, and name a support owner.
7. Fix the duplicate `hsm-2wr4` in `br` through the governed repair, so the ledger is usable for planning.

## Verification rules for every slice

- Each fix gets a test, shown red without the fix and green with it.
- Console changes: `npm --prefix web/company-console run typecheck` and `test`, a browser check, and `bash scripts/agent-red-squigglies.sh`.
- Rust: one gated `scripts/cargo-reliable.sh` build at a time, with ≥4 GiB free on `/` (11 GiB free today).
- Migrations: choose a version strictly greater than the latest (`20261013120000` at research time) on both main and the integration candidate. Verify fresh and upgrade databases via `scripts/company-os-integrate.mjs`.
- Run `scripts/check-before-commit.sh` before each commit and `scripts/check-before-push.sh` before each push. Never use `--no-verify`.
