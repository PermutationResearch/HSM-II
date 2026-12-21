# Lessons: current view

Read this file. `tasks/lessons.md` is the archive behind it: open it only when a rule here sends you there, and keep adding new lessons to it (dated entry, evidence, verification command).

Built 2026-12-01 from the archive at 1,424 lines (commit `a2ec93da1` plus one uncommitted 2026-11-29 entry). 33 rules.

The archive was pruned the same day, with the owner's approval, to 1,012 lines. The 46 entries removed were duplicates of `AGENTS.md`, rules that code, a test or a hook already carries, and one-off notes. They remain in git at `a2ec93da1`. A further 26 entries were moved to their own homes (listed at the end) and two more were deleted, leaving 644 lines.

**How this file is kept short.** It is rewritten from scratch, never appended to. When the archive has about ten new entries, a model that did not write them rereads the archive and rewrites this file, capped at 40 rules. A rule leaves the view when a hook, test or script enforces it, when `AGENTS.md` already states it, or when its subject is gone.

Each rule ends with a quoted phrase; search the archive for it to find the full entry.

## Shared checkout

1. Before editing a file, run `git diff --stat -- <file>`. If it already has changes, undo your own edit with an inverse edit; never restore, check out or stash the file. A hook blocks the first two, not stash. ("a file you did not solely author")
2. Never run whole-file `rustfmt` on a file that holds other sessions' edits. Run `rustfmt --check` on `git show HEAD:<file>`; if HEAD is not clean, hand-format only your lines. ("Never run whole-file rustfmt on a shared, dirty file")

## Rust and tests

3. Export `DATABASE_URL` (from `HSM_COMPANY_OS_DATABASE_URL` in `.env`) before any full Rust test run, or the sqlx tests panic. ("Any full-suite Rust run must export `DATABASE_URL` first")
4. Never read a pipeline's exit code as the verdict when it ends in `| grep` or `| tail`; set `pipefail` or read the log. (same entry)
5. A test proves a change only if you record the exact command that ran it and the gate's suite reaches it. For the Console that suite is the `npm test` script. ("needs the runner that makes its test green")
6. A capability is done when it is reachable end to end (exported, registered, fed by the real data source) and one behaviour test runs the real path. A grep-style contract test alone is not enough. ("A capability slice is not done until its module is reachable end to end")

## Database and ledger

7. A migration that adds, drops or retypes a column on a ledgered table (`companies`, `agent_runs_stored`, `company_memory_entries_stored`, `memory_edges`, anything with a `*_append_transition` trigger) must append rebase events in the same migration, and its test must seed rows before the column change. This has broken three times. ("needs a rebase in the same change")
8. Before measuring ledger drift, or running DELETE/UPDATE on a ledgered row from psql, run `SET LOCAL TimeZone = 'UTC'`. The runtime pools use UTC. ("is a session-timezone artifact")
9. A per-tick writer checks for an existing row in its canonical stored form before writing, and skips every side effect, receipts included, when the write is refused. ("Per-tick writers need an idempotency check")
10. In a SQL trigger that mirrors Rust `BigDecimal`, compare `column = (claimed)::numeric`, never text. ("SQL/Rust numeric parity in validation triggers")
11. `jsonb_set` does not create missing parent objects. In a policy test, merge the parent object, then read back the effective policy before trusting route behaviour. ("PostgreSQL does not create missing intermediate path objects")
12. When a read-only route uses governance preflight, check function privileges under `hsm_company_readonly`, the role its pool really uses. ("Read-only governance needs a nonlocking delegation capability")
13. On a Console route behind a proxy, compare the browser `Origin` with the forwarded host and protocol. `req.nextUrl.origin` can name the internal Next server. ("Check browser Origin against the public console host")

## Beads and commands

14. `.beads/issues.jsonl` is an archive, not a queue. Before calling a bead open or unbuilt, confirm with `br show <id> --json` or `br ready`, and grep the tree for the artifact it would produce. ("A bead description is not a bead status")
15. Never probe a mutating command with a bare invocation; use `--help` or a read-only subcommand. ("Implicit mutation targets and unverified")
16. Before calling a lock file or a config value stale, check that its PID is dead, or what the runtime actually resolves. (same entry)
17. A wrapper that can run under another typed command sources `company-os-command-bootstrap.sh` and uses the runner handed down to it. It never calls `cargo run` again. ("Nested typed wrappers must reuse their parent command runner")

## Claims that something is missing

18. Do not report a company capability as missing from the Company OS MCP catalog alone. Check the company's own CLI, MCP server, skills, dashboard and scheduled jobs first. ("Capability discovery must cross the Company OS/domain boundary")
19. Before calling a vendor integration blocked, check the installed tool, its generated types, its public reference and one bounded live probe. ("Verify installed vendor contracts before calling integration blocked")
20. A plugin lock lists what is installed, not what runs. Audit each harness plugin's registered tool names against the built-ins. `~/.omp/agent/extensions/pi-fff.json` disables the `pi-fff` overrides, and deleting it re-enables them silently. ("defaults can silently override governed tools")

## Models, providers and credentials

21. Interactive work uses the model its host selected. A daemon model is a fallback for unattended work only and is always labelled `background-runtime-only`. ("Never replace host-model affinity with a daemon fallback")
22. A provider preset replaces the whole provider order. Verify routing from the runtime health `llm_providers` list and model, not from a label, and run `scripts/agent-chat-endpoint-check.sh` after any provider or env change. ("A provider preset must replace the route, not just its label"; "Worker LLM unavailable for agentic execution")
23. Readiness belongs to the exact harness, provider and model together. A governed subscription lane fails closed when its named login is missing; it never falls back to an ambient profile or another provider. ("Readiness belongs to the exact execution composition"; "must not fall back to ambient profiles")
24. When installing an authorised credential, never put the value in prose, argv, logs, diffs or notes. Validate through a non-billable endpoint first, then restart every consumer. ("Explicit credential installation still needs a silent proof path")
25. Keep an external provider key out of the Company OS ACP provider environment unless the user separately approves sending governed prompts to that provider. ("Authorization is not a usable model connection")
26. Claim a governed turn complete only when that exact run has a host receipt. Model output, the local MCP audit and a run row are three separate pieces of evidence. ("Prove terminal replies against the host ledger")
27. In any adaptive loop, learned instructions stay opt-in and carry no authority, and admission stays independent of selectors and memory. `node scripts/runtime-inventory-contract.mjs` checks it. ("skilled automata")

## UI and delivered artifacts

28. A reference image or asset the user supplies is the acceptance test. Use the exact asset, then inspect the real rendered screen at desktop and narrow widths. A build, or presence in the accessibility tree, is not visual proof. ("Product references must shape the working interaction"; "Verify the referenced composer states"; "embed that exact asset")
29. Build the product the user asked for. Do not hand over a demo, mock data or a similar feature in its place; say exactly what is missing. ("Follow the requested product, not a substitute demo")
30. An open window is not the current build. Before showing desktop work, compare the installed binary with the build artifact. Install with `scripts/install-company-os-desktop-app.sh`, which also publishes the managed `hsm_console`. ("Opening the desktop is not build verification"; "Desktop installation includes the managed API runtime")
31. Check that a path exists before handing it over, and copy deliverables out of the scratchpad or `/private/tmp` first. ("Never hand off a stale temporary artifact path")
32. Never quit or restart a running desktop app (Codex, ChatGPT) to gain a debugging port, and never put a quit-first launcher under `launchd`. ("Never manufacture CDP by restarting a running desktop app")

## Measuring agents

33. A metric that reads the same for every arm is measuring the harness. Show final answers and token cost beside retrieval recall, and review saved answers before trusting a regex scorer. ("Measure compaction as a window, not a summary"; "Show answer outcomes and token cost for agent research")

## Moved out of the archive

On 2026-12-01, 26 entries that belong to other places were moved there verbatim. Put new lessons of these kinds in those files, not here.

- Desktop app (harness admission, connectors, the model picker, the transcript): `external/company-os-desktop/docs/company-os-lessons.md`, 18 entries.
- Tern Spotifast player: `integrations/tern-spotifast/LESSONS.md`, 4 entries.
- MailOps (tender links, email drafts): `docs/lessons.md` in the MailOps checkout, 3 entries. The two drafting rules are also in the `company-mailops` skill.
- Hearth (message actions): `docs/lessons.md` in the Hearth checkout, 1 entry.

Two tldraw entries dated 2026-07-22 and 2026-07-29 were deleted, not moved: the vendor-installed `tldraw-offline` skill already covers them. They remain in git at `a2ec93da1`.
