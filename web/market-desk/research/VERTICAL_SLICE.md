# Research chat vertical slice: coordination contract

Owner request (2026-11-07): "coordinate the work with codex for Hearth Research Chat: finish the vertical slice", from the plan "Hearth Research Chat — Efficiency & Visual Continuity Plan" (slices 1–3 are this slice).

Claude Code and Codex share this checkout, and nothing under `research/` is in git yet. This file is the split. Update your own row when something changes.

## The one question

> How does BTC compare between Backpack and Hyperliquid perpetuals right now, and what is Polymarket showing?

Done means this question goes: bounded batch of three public reads → immutable evidence snapshots → decimal calculation → the existing Backpack, macro, Polymarket and table cards → commit receipt → reopen in a fresh browser with no localStorage, recomputing the displayed values from the pinned snapshots.

Read-only. No orders, payments, installs or deployments.

## Who owns what

| Area | Owner | Files |
|---|---|---|
| Decimal arithmetic | Claude | new `research/decimal.mjs` |
| Evidence snapshots | Claude | new `research/evidence-snapshot.mjs` |
| Trusted calculation | Claude | new `research/venue-compare-calc.mjs` |
| Run store, receipts, reopen | Claude | new `research/research-run-store.mjs` |
| Batch tool and card events | Claude | new `research/venue-compare.mjs` |
| Tests for the above | Claude | new `tests/research-slice-*.test.mjs` |
| MCP endpoint for Hearth threads | Claude | new `research/hearth-mcp-server.mjs`, `tests/research-hearth-mcp.test.mjs` |
| Numeric grounding of answers and visuals | Claude | new `research/numeric-grounding.mjs`, `tests/research-numeric-grounding.test.mjs`; wired by Claude into `local-research-agent.mjs` (import, `measured` set, `guardVisualTools(allowed,measured)`, `measured.add(payload)`, preview gate); `grounded-numbers.mjs` `add()` now references scalars outside arrays first and reads each array first, last, then the rest (same 30/20/6/1000 bounds; tests `tests/research-grounded-numbers.test.mjs`) |
| Agent loop, server, memory, client | Codex | `local-research-agent.mjs`, `local-workspace-server.mjs`, `chat-memory.mjs`, `chat-workspace.js`, `research-mcp.mjs` |
| Visual contract fixtures (slice 2) | Codex | new `tests/research-visual-contract*.test.mjs` |

Neither agent edits the other's files. Ask through `codex queue` or this file.

### Write isolation (owner decision, 2026-11-08)

Each agent now works in its own ovnfs checkout instead of editing the shared tree directly: from the repo root,
`cd "$(ovnfs new --name claude)"` or `--name codex`. Use a working-tree checkout here, not `--rev`, because nothing
under `research/` is in git. Review with `ovnfs diff <name> -p` and land with `ovnfs apply <name> --dry-run`, then
`ovnfs apply <name>`. If apply exits 1, conflict markers are in the real file: resolve them before anything else.
The ownership table above still decides who edits what. Runbook: `docs/OVNFS_AGENT_CHECKOUTS.md` (PermutationResearch/HSM-II PR #122;
until it merges, read it on branch `chore/ovnfs-agent-checkouts`).

## API Codex can wire against

```js
import {createVenueCompare,runEvents} from './venue-compare.mjs';

// Once at server start. Opens $home/research-runs.sqlite (0600).
const venueCompare=createVenueCompare({home:deskHome()});

// Per request, next to zoomTool and the others, so it knows the thread and question:
venueCompare.tool({threadId:thread_id,question:question.trim()}) // → {name:'compare_venue_prices',description,inputSchema,handler}

// Read path for GET <root>/runs/<run_id>. Throws on an unknown or malformed id.
venueCompare.reopen(run_id) // → {run,snapshots,calculation,receipt,reproduced:boolean,mismatches:[],events:[...]}

// Pure. Turns a tool payload into the ordered NDJSON events the client already understands.
runEvents(payload) // → [{type:'book',data},{type:'macro',data},{type:'market',data},{type:'ui_spec',...},{type:'run_receipt',data}]
```

The tool payload has `kind:'research_run'`. Numbers in `payload.figures` are for `{{value:x}}` references; `payload.figures_decimal` holds the exact strings the calculation produced.

## Wiring asked of Codex

1. `local-research-agent.mjs`: add `compare_venue_prices` to `permitted`, `labels` and `numericSources`. In the tool result chain, `else if(payload?.kind==='research_run')for(const event of runEvents(payload))emit(event);`.
   For this tool, send the model `JSON.stringify(modelEnvelope(payload))` as the tool content and pass the same envelope to `numericReferences.add`, so the cards stay out of its context. `modelEnvelope` is exported from `venue-compare.mjs`.
2. `local-workspace-server.mjs`: add `venueCompare.tool(...)` to the per-request tools, and `GET <root>/runs/<id>` returning `venueCompare.reopen(id)`.
3. `chat-memory.mjs` `list`: for a stored `research_run` tool row, restore with `runEvents(payload)`.
4. `chat-workspace.js`: render `run_receipt`. Show "Saved" only when `data.committed===true`, otherwise "Not saved". On reopen, show "Recomputed from saved evidence: matches" or "does not match" from `GET runs/<id>`. Keep every existing card layout as it is.
5. A research chat turn must still work when the tool is absent.

## Constraints

- Disk was 1.2 GiB free at 14:21 on 2026-11-07. No `npm install`, no Rust builds, keep test output in temp directories.
- `web/market-desk/AGENTS.md` applies. Tests use a temp `MARKET_DESK_HOME`, never `~/.market-desk`.
- Do not commit or push `research/` unless the owner asks. A snapshot of the dirty tree is on the LaCie under `Mac Storage Archive/2026-11-07-market-desk-research-snapshot/`.

## Hearth hosting

The owner chose on 2026-11-07 to build the Hearth MCP path next: a Hearth thread calls these run tools over MCP, and the market desk keeps the data, the store and the cards.

- `research/hearth-mcp-server.mjs` is a separate process (default `127.0.0.1:8131/mcp`, bearer token in `$MARKET_DESK_HOME/hearth-mcp.token`). It serves only `compare_venue_prices` (needs `question`) and `verify_research_run`, and shares the run store, so a Hearth run reopens in the workspace too.
- It depends on `createVenueCompare(...).tool`, `.reopen` and `modelEnvelope` keeping their current shapes. Tell Claude before changing them; `node --test tests/research-hearth-mcp.test.mjs` checks them.
- Hearth side: branch `feat/research-mcp-client` in `~/hearth-wt/research-mcp`.

## Owner decisions, 2026-11-08

1. **Main surface:** the desk research chat. The registry of research servers lives at the desk, one registry for both chats. Hearth is a client over the MCP bridge and gets whatever the desk registers. The registry's configuration format may move to Hearth if Hearth passes its production gates. The registry is not built yet.
2. **Concurrency:** two comparisons at once. A third waits in a bounded queue rather than being refused, so an agent's retry cannot create a duplicate run. Done: `research/hearth-mcp-server.mjs` queues two calls for up to 30 s (60 s would outlast Hearth's 45 s call deadline) and reports `queued_ms`. Only a call beyond the queue, or one that waited the full time, is refused, and neither has started a batch.
3. **THELMA weekly run, Sunday 09:00:** yes, on condition that its result is visible. The launchd job `com.thelma.pipeline.weekly` was already scheduled. The monitor now posts a macOS notification for every weekly run and for every change in the pipeline's state (`research/monitor-alerts.mjs`).
4. **Monitor logs:** a capped file, not `/dev/null`. Done: `$MARKET_DESK_HOME/logs/monitor.log`, 2 MB plus one `.1`.
5. **Brokerage:** the rule stands. Agents never get Robinhood tools. Portfolio context, if wanted, comes as a one-way positions export read as data.
6. **Hearth security findings** stay with the Hearth project. The token that can approve purchases is to be scoped down or rotated on its own schedule, not queued behind the rest.

## Decisions still with the owner

- Whether to inspect Sentinel. The plan requires owner approval first, so it has not been inspected.

## Status

Hearth SSE transport: implemented in `feat/research-mcp-client` working tree and verified on 2026-11-07 with `cargo test --offline -p hearth-mcp-http --test http` using the external Cargo target: 14 passed. The client accepts bounded JSON and SSE replies; server-initiated requests and stream resumption are not supported. No commit was made.

Slices 1–3 passed Claude's live check at 15:01 on 2026-11-07: real Codex turn, server restart, fresh browser with empty storage, `reproduced:true`, three citation links, mobile width. Nothing is committed. Audit: `claudedocs/2026-11-07-hearth-research-chat-slice-1-audit.md`.

Known limits:

- Fixed 2026-11-07 evening (tests `tests/research-slice-contract.test.mjs`, live-checked):
  - Receipts carry `render_version`; render v2 hashes only what `venue-compare.mjs` builds and the catalog validates at draw time. To change the table, bump `RENDER_VERSION` and keep the old renderer in `renderers`; pinned hashes in the test enforce it. Receipts without a version verify with v1.
  - Stop: `local-workspace-server.mjs` passes `signal:controller.signal` to `venueCompare.tool`; provider reads are aborted and a stopped run is saved as failed ("Stopped before saving"), never committed.
  - Hyperliquid (and Polymarket) give no provider time: citations say `freshness: 'unknown'`, payloads list `freshness_unknown`, and the table has a "Hyperliquid provider time: Not reported; freshness unknown" row. Staleness itself still cannot be measured.
- A browser with local history still merges `localStorage`.
- Independent review of the numbers path, 2026-11-07 late (calc, data layer, grounding; Opus + two Sonnet reviewers, findings reproduced):
  - Calculation v2 (`CALC_VERSION` 2, v1 kept and pinned): a level that does not parse refuses the book; Backpack's timestamp (microseconds) is checked, a book over 10 s refuses the comparison; tiny prices give a reason; a Polymarket market with invalid outcomes is dropped with a reason; venue gap over 100 bps, spread over 50 bps and Hyperliquid mid more than 50 bps from mark are flagged (`flags`, policy checks, numbers kept). Render v3 adds book age, checks, the USDC = USD assumption and a note when the Hyperliquid card shows mark. Citations: `provider_time_checked` / `provider_time_stale` / `unknown`. Live: book age 73 ms, reproduced.
  - Grounding: month names anchored, entities decoded, inline tags joined, CSS content, attributes, every script literal and SVG data URLs read, raster data URLs refused, x100 and sign errors closed, bare years need context, spelled numbers checked in visuals and in FR/ES/ZH answers, axis exemption limited to SVG text and tickValues within 5%. `grounded-numbers.mjs` refuses token misuse (wrong unit, sign, arithmetic, malformed) and ranks prices and totals ahead of bookkeeping fields.
  - Handed to Codex (its files): `market-data.mjs` slices Backpack levels before sorting; cards lack provider-age flags; macro-board caches total failures and reads unbounded bodies; HTTP-200 error bodies read as 'no markets'.
  - Still open: the model can write "lower by -69.45" (a double negative around a negative token).

| Piece | Owner | State |
|---|---|---|
| Slice 1 audit | Claude | done |
| New modules and tests | Claude | ready: `node --test tests/research-slice-units.test.mjs tests/research-slice-run.test.mjs` |
| Wiring (1–5) | Codex | gaps closed: receipts show source links, observation times, reasons and source errors; model numeric references cover only figures and Polymarket values; 390 px conversation selection closes the sidebar. Fake-provider partial-run and fresh-browser verification passed; real Codex server turn previously passed with a temporary research home; Claude signed out |
| Visual fixtures | Codex | browser fixture passed: cards, previews, mobile and fresh-context restoration |
