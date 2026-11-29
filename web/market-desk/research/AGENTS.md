# AGENTS.md — Research host

Apply the root and `web/market-desk/AGENTS.md` first. The research chat itself moved to `web/research/` on 2026-11-08:
`core/`, `sources/<id>/`, `ui/` and its own tests. Its rules are in `web/research/AGENTS.md`; read them before
changing anything it imports.

This folder is the desk's side of the research chat:

- the workspace server (`local-workspace-server.mjs`), which serves `web/research/ui/` and wires host tools in;
- the Hearth MCP shell (`hearth-mcp-server.mjs`) and the bundle build scripts (`build-registry.mjs`,
  `build-mcp-app-host.mjs`, `build-workspace-app.mjs`), which write into the package;
- the monitor and installers (`workspace-monitor.mjs`, `install-workspace-monitor.mjs`, `install-desk-collectors.mjs`,
  `monitor-alerts.mjs`, `source-heartbeat.mjs`, `thelma-pipeline-health.mjs`, `thelma_outcomes.py`). Installed launchd
  agents run these by absolute path, so moving one breaks the installed job until it is reinstalled;
- the desk-specific studies: Ironflow, Pine, Polymarket monitors, forest and threshold audits, and the common-research
  engine;
- order flow: `pinechart-flow.mjs` runs Pinechart's own `src/orderflow/` code from the operator's Pinechart project
  through its tsx, with every engine file fingerprinted. It takes bars from the Pinechart core when that is running
  and from Binance klines otherwise; it never starts the core and never re-implements the delta, profile or footprint
  arithmetic. `flow-screener.mjs` screens the most traded pairs after each closed bar, records only crossings, and
  makes each one a trigger hit. Checks: `node --test tests/pinechart-flow.test.mjs tests/flow-screener.test.mjs` and
  `node tests/flow-cards-browser.test.mjs`.

- the turn gate (`turn-gate.mjs`): answer, clarify, decline or escalate before the research loop runs. Rules settle orders
  and transfers (escalate: the desk is research-only), chatter and full questions; a short message gets one typed
  low-effort call. Anything invalid or failed answers, because refusing or asking back too often is a measured failure
  mode. Check: `node --test tests/turn-gate.test.mjs`. Answer feedback is posted to `/feedback`
  (`tests/answer-feedback-browser.test.mjs`).

- pinned workspace data (owner, 2026-11-10): each `research_workspace` call stores the mapped dataset it scored in
  `research_workspace_snapshots` (`research-jobs.mjs`, keyed by the SHA-256 of the source selection and the stored bytes,
  with the hash of the mapping code, `common-data.mjs` and `common-engine.mjs`) and returns `snapshot.id`. A
  follow-up passes `snapshot_id` and scores those rows; a different product or source selection, an unknown id or
  changed bytes are refused, never re-read from the source. Snapshots are retained as research history; a database
  trigger also preserves them against older clients' pruning statements. New snapshots respect the disk reserve. Check:
  `node --test tests/workspace-snapshot.test.mjs` (from `web/market-desk`).

- a fresh install is quiet (owner, 2026-11-18): anything the workspace would start, offer or spend on without being
  asked gets a switch in `desk-defaults.mjs` that is off unless its variable is `1` or `RESEARCH_OWNER_DESK=1`. That
  covers background loops, tools that run the learning loop, and a move to a per-token API key. Measured on a scratch
  home over 20 s: 0 outbound requests by default, 459 with `RESEARCH_OWNER_DESK=1`. The start line never puts the
  workspace token in a log file. Checks: `node --test tests/desk-defaults.test.mjs tests/provider-fallback.test.mjs
  tests/research-start-line.test.mjs tests/research-desk-defaults-integration.test.mjs tests/crash-record.test.mjs`.

- instant lookups (owner, 2026-11-18): a person can run a read-only data source straight from the ⌘K launcher, with no
  model call (`instant-lookup.mjs`, the `lookup` route). Only a tool a source manifest lists, marked read-only and
  without a required `action`, runs this way; anything that starts, saves or changes something still goes through a
  turn and its gates. The read-only mark alone is not proof: `markReads` in `research-mcp.mjs` marks every labelled
  source tool, including `watch_feed`, whose own definition says otherwise. Instant hits are listed first in the
  launcher. Checks: `node --test tests/instant-lookup.test.mjs tests/research-lookup-integration.test.mjs` and
  `node tests/instant-lookup-browser.test.mjs` (set `PLAYWRIGHT_PACKAGE_PATH` in a worktree with no console install).

- users bring a key (owner, 2026-11-18): a person's API key is entered in the page and kept in the secret store
  (`provider-settings.mjs`, routes `provider-status`, `provider-settings`, `provider-settings-clear`). Never return a
  key from a route, write it to a file in the home, log it, or put it in `process.env`: children inherit the
  environment. Reach the providers through `providerSettings.overlay()`. Tests use the in-memory or file store; under
  the test runner the server picks the file store, so no test reads or writes the real Keychain. A call that names no
  provider uses `deskProvider()`, never a hard-coded `'codex'`. Checks: `node --test tests/provider-settings.test.mjs
  tests/research-provider-settings-integration.test.mjs` and `node tests/provider-keys-browser.test.mjs`.

- plans people already pay for (owner, 2026-11-22): "ready" means the Codex or Claude app reports signed in
  (`cli-login.mjs` `createLoginWatch`), and "Connect" in the page starts the app's own sign-in through `/sign-in`
  (`createSignIn`): Codex waits for its browser step, Claude reads the code its sign-in page shows from standard input.
  The apps keep their own credentials; never read, copy or log them, and never start a sign-in for an app that is
  already signed in (it would switch accounts). `stop()` cancels a waiting sign-in so the desk can exit. Tests use shell
  stand-ins, never the real apps. Checks: `node --test tests/cli-login.test.mjs tests/provider-login-integration.test.mjs`,
  `node tests/plan-sign-in-browser.test.mjs` and `node tests/plain-lookup-browser.test.mjs`.

- the sources as an MCP server for other assistants (owner, 2026-11-18): `source-mcp-server.mjs` (stdio; standard
  output carries MCP messages only), `source-mcp.mjs` (three tools over the instant-lookup gate plus each manifest's
  declared access) and `mcp-usage-log.mjs`. Keep the surface small: a new source appears through `find_sources`, never
  as its own MCP tool. Never offer a source whose manifest is not open to anyone, and never record a result, or an
  argument value at the `metrics` level unless it is a public market name or from a fixed list. Nothing is sent to
  the operator without the choice recorded by `source-mcp-install.mjs`. The operator's service (`usage-ingest.mjs`)
  trusts no sender: keep it rebuilding events from an allowlist, never add a column or log line that holds a network
  address, and keep delete-by-install working. Checks: `node --test tests/source-mcp.test.mjs
  tests/source-mcp-server.test.mjs tests/usage-ingest.test.mjs`.

- the stdio research MCP's starter set (2026-11-23): `research-mcp.mjs` lists the tools in `mcp-starter.mjs`
  `STARTER_HINTS` plus `load_tools`, which reuses the tool map's groups, and `call_tool`, for clients that never refresh
  their list (Codex 0.163). `call_tool` is marked read-only and refuses any tool whose annotations are not; never widen
  it to write tools, which would skip the client's approval. A loaded group's tools get a generated hint.
  Hints live in that module, never in `researchTools()` or the tool map, so the chat's routing text is unchanged. Choose
  a starter tool from recorded turns or routing cases, only one that works without operator-configured data, and keep
  the list under the test's byte ceiling. Checks: `node --test tests/research-mcp-starter.test.mjs
  tests/research-hearth-mcp.test.mjs`.

- hosted desks (hosting plan Phase 2, 2026-11-23): `RESEARCH_HOSTED=1` makes the workspace one customer's desk behind
  Sentinel, which holds the account, the credits and every provider key (`hosted-desk.mjs`). The desk thinks only
  through the gateway's model proxy (`RESEARCH_MODEL_GATEWAY`) on its desk token (`RESEARCH_DESK_TOKEN`), held in a
  memory secret store and removed from the environment before anything starts; a provider key in the environment
  stops it starting. It is served at `/<RESEARCH_GATEWAY_SECRET>/` with no token file, takes POSTs only from
  `RESEARCH_PUBLIC_ORIGIN`, offers no plan sign-in or key saving, and drops the owner's own tools from its one tool list
  (`withoutOwnerTools`, in place, so every view loses them). A new tool that reads the owner's machine or accounts goes
  in `OWNER_SOURCES` or `OWNER_HOST_TOOLS`. Which public sources a hosted desk may offer is a licence decision not made
  here yet. Checks: `node --test tests/hosted-desk.test.mjs tests/research-hosted-desk-integration.test.mjs` and
  `node --test web/research/tests/api-key-providers.test.mjs`.

- the hosted Research MCP (hosted Research MCP plan M1 and M3, 2026-11-24): `hosted-mcp-server.mjs` serves lookups and
  research runs to other people's assistants as one shared service behind Sentinel, the only caller (`Authorization:
  Bearer <RESEARCH_MCP_GATEWAY_SECRET>` at `/mcp`, no Origin, the account in `x-research-account`). No model runs here.
  Every public source is served (owner, 2026-11-24); the owner's own sources never are, because a hosted service cannot
  reach the owner's machine and would expose the owner's accounts (`hosted-catalog.mjs`, `RESEARCH_HOSTED_SOURCES`
  narrows). A lookup must be read-only, not the owner's, and read only served sources by its manifests; a tool no
  manifest names is left out. Research runs are the explicit list in `hosted-runs.mjs` (free_crypto and polymarket
  products through market-data), each with a price class (free, lookup, run) that Sentinel reads through
  `research/tool_classes`; adding a run tool means adding it there with its class. Each account gets its own
  `accounts/<id>/research.sqlite`; ids are plain names only. Every account reads through one set of source clients
  (`createSourceClients` in `research-mcp.mjs`, 2026-11-26): calls leave from one server address, so a client per
  account multiplied upstream requests and kept rate pacers blind to each other. A tool that requires an `action`
  (`watch_feed`) is never offered, whatever its read-only mark says: its state lives in a shared client, so one account
  could read or stop another's feed. Customers see the offered tools merged into about 37 named tools
  (`hosted-surface.mjs`, build plan S3, 2026-11-26), with no `load_tools` or `call_tool`: each merged tool names one
  choice argument (`view`, `family`...) whose values run one existing tool, reaches tools of one price class and one
  read/write label, and carries a title. Adding or renaming an offered tool means placing it in `SURFACE` (or
  `LEFT_OUT` with a reason); the coverage test fails until it is reached exactly once. Changing merged tool text needs
  the routing eval as a customer's assistant sees the service: `node scripts/research/routing-eval.mjs <provider>
  --hosted merged --repeat 3` against `--hosted starter` (the pre-merge list), compared with `--compare`. Checks: `node --test tests/hosted-mcp.test.mjs tests/hosted-surface.test.mjs
  tests/research-mcp-starter.test.mjs tests/research-hearth-mcp.test.mjs`.

Code here may import the package. The package must never import anything here: if a package module needs a host
capability, pass it in as an argument.
