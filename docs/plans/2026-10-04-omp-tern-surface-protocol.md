# OMP ↔ Tern Surface Protocol integration — implementation evidence

**Date:** 2026-10-04
**Status:** OMP TSP emission and ANSI fallback verified; Company OS readiness block rendered in Tern

## Direction

Use OMP's native Tern Surface Protocol (TSP) path when a governed OMP session runs in Tern. A program describes a semantic UI tree (`list`, `progress`, `table`, `diff`, `kv`, `card`, `el`, …); Tern owns layout, native drawing, and animation. Company OS-specific durable panes belong in the existing Tern Luau plugin (`plugin.toml` + `host.luau`, `tern.block.define` with `init`/`view`/handlers, `tern.ui.*` helpers).

## Verified 2026-10-04, updated after the initial note

- The [Tern Plugin SDK](https://docs.stencil.so/tern/) is public. Its [Surface Protocol](https://docs.stencil.so/tern/protocol/index.html) pages specify framing, handshake, frame ops, input, and flow control. Installed Tern 0.4.5 also generates matching Luau signatures with `tern plugin types DIR`.
- This checkout now has a linked `integrations/tern-companyos/` plugin. It began with a window half for palette actions and no host block.
- Installed OMP is `omp/18.6.0`. Tern's SDK explicitly describes OMP's native TSP startup and ANSI fallback. A source checkout of [can1357/oh-my-pi](https://github.com/can1357/oh-my-pi) at `1c0993c3d12e70042169a951663bb2702e2c0a9e` (package version 18.6.2) is available locally at `/private/tmp/omp-tern-source` for implementation work.
- OMP already implements TSP emission: `packages/tui/src/terminal.ts` sends the hello query and parses replies/events; `packages/tui/src/native/encode.ts` frames APC messages; `packages/tui/src/native/backend.ts` owns surfaces, frame reconciliation, credits, and event routing; `packages/wire/src/tsp.ts` defines wire shapes. `packages/tui/test/native/` contains probe and emitter harness tests.
- A no-prompt run of installed OMP 18.6.0 in an isolated Tern window reached OMP through `/Users/cno/.local/bin/companyos chat`, `scripts/company-os-chat.mjs`, the typed `company_os.provider.tui` operation, and the Company OS provider broker. `PI_TUI_TSP_RECORD` captured two opens (`o`), palettes (`t`), nine frames (`f`), and a close (`x`). Tern returned `ack` events for every emitted frame sequence; OMP also received resize, activate, select, and action events. The surface frames contained semantic tree operations and setup/chat UI; no chat prompt was sent. OMP's setup flow reached its chat UI. The no-prompt run was then stopped and the governed shell command exited with status 1 during cleanup; this verifies the governed TSP launch path, not a successful conversational turn.
- Outside Tern, an xterm-configured PTY run with no `PI_TUI_NATIVE` override sent OMP's `ESC _ tsp;q;…` hello query. The PTY returned no TSP hello, OMP emitted no `o` or `f` TSP surface messages, and the captured output contained ANSI CSI sequences and clear-screen commands. This verifies OMP's fallback to its ANSI renderer when no TSP terminal replies. A separate forced-disable probe (`PI_TUI_NATIVE=0`) also produced ANSI output, but is not needed for the fallback conclusion.
- `companyos chat` in `scripts/company-os-chat.mjs` launches the provider broker with inherited stdio and environment, so it does not intercept TSP frames or terminal input. The captured inbound `activate`, `select`, `action`, `resize`, and `ack` traffic confirms Tern and OMP continued to exchange native input and flow-control events through the existing OMP path.
- The linked `companyos` plugin reports `status: ready`, `host: true`, `window: true`, one `readiness` block, and no problems from `tern plugin list --json` in an isolated Tern config. The block opened through its palette action and rendered a ready state, Workspace URL, progress indicator, and Refresh button. With a temporary failing `companyos status` fixture it rendered `Needs attention` and the fixture's error text; clicking Refresh raised the fixture probe count from one to two. The filtered palette still showed the existing Company OS actions, including AgentChat, Console, readiness, and OMP actions. Tern also logged that the plugin's existing `status` hook exceeded its 4 ms budget and was disabled until reload; palette entries and the readiness block remained available.

## Seam in this repo

`src/bin/tui_codex_demo.rs` owns terminal setup and the event loop for `src/tui_codex_style.rs`. It is a gated demo, not the governed OMP path. `src/tui_agent_hub.rs` is draw-only and currently has no module declaration or caller. Do not treat either as the OMP integration point.

## Scope and remaining verification

The SDK contract and OMP source are available. OMP already supplies the handshake, emitter, frame reconciliation, credit handling, and input loop; installed OMP negotiated a Tern surface and used ANSI output after an unanswered hello in an xterm PTY. The Company OS readiness block is registered and its ready, error, and Refresh paths rendered in Tern. The governed `companyos chat` path was exercised without a prompt; cleanup stopped that run with exit status 1, so successful turn completion and receipt settlement were not verified. No native TSP contract failure was observed. Do not change OMP's emitter unless a specific event or frame fails against the published contract.

## Execution path

1. Keep `companyos chat` as the governed OMP launch. Verify that installed OMP negotiates TSP in a Tern pane and falls back to ANSI elsewhere; use OMP's own handshake, emitter, and input loop.
2. Add the first Company OS Luau block to the linked plugin for a read-only readiness/progress cockpit, with explicit refresh and error state.
3. Verify the block's manifest, host/window registration, and Tern render path. Keep the plugin's existing palette actions working.
4. If a native OMP behavior fails, isolate the failing TSP event/frame with the published contract before proposing an OMP source change.

## Do not do early

Do not build a render backend abstraction around the dormant ratatui files for this integration. OMP already owns its terminal renderer, and the Company OS-specific surface can use Tern's plugin API directly.

## Follow-up verification — 2026-10-05

- Installed versions are Tern `0.5.0` and OMP `18.6.1`. `tern plugin list --json` reports the linked Company OS plugin as `ready`, with `host: true`, `window: true`, one readiness block, and no problems. The readiness block's ready, error, and explicit Refresh paths were exercised in Tern; the existing Company OS palette actions remain registered.
- The linked plugin now invokes the checkout shell launcher for readiness when no CLI override is configured, avoiding reliance on GUI-launched Tern inheriting Node on `PATH`. Its refresh button uses the documented generic `tern.ui.node("el", ...)` builder. The 4 ms status hook was removed after Tern disabled it for exceeding its execution budget.
- The governed terminal finish client now settles through the authenticated Company OS client, scoped to the admitted company and host API origin. The broker inherits that same origin and tenant binding. The finish handler loads the immutable `host_model_binding` from the admitted run, checks that its terminal-selected provider and model match the grant, and records the binding in the terminal receipt. `node --test scripts/company-os-chat-finish.test.mjs` passes, as do Node syntax checks and `bash scripts/agent-red-squigglies.sh`.
- Post-fix Rust compilation and live settlement remain unverified. Two `cargo check --lib` attempts were interrupted after the internal volume fell to 353 MiB and then 267 MiB free; Cargo's test helper requires at least 1.5 GiB free, so `cargo test --lib` was not run. The external build volume still had 66 GiB free. The current local launcher reports that port 3847 is already owned by PID 44392 while `company-os status` reports the workspace is not ready, so the running service was not stopped or restarted and no post-fix terminal receipt was claimed.
- No TSP event or frame failure was observed, so no OMP source change is proposed. The remaining verification is to build and start the updated host when the internal build volume has safe headroom, then exit a no-prompt governed OMP session and confirm its finish receipt.
- The cockpit follow-up now shows live Beads queue counts and five ready issues in a full Tern tab. The installed Tern API requires `companyos.readiness` as the block kind; the `plugin.` prefix is reserved for command actions. A live palette launch, explicit Refresh, and the ready Beads action were exercised. The Beads action initially failed in Tern's GUI shell because `br` was absent from `PATH`; it now uses the installed absolute executable or `HSM_COMPANY_OS_BR`, and keeps the resulting terminal open so its output can be read. The cockpit ignores diagnostic stderr when a Beads JSON command succeeds, removing the debug log that previously filled the surface.
- The Company OS status palette action also ran successfully in Tern and left its workspace URL visible. The local workspace currently reports ready, superseding the earlier not-ready observation above. This does not verify the edited Rust host or terminal settlement: the internal volume has 1,110,556 KiB free, below the repository's 1,572,864 KiB Cargo test floor, and no new host build or no-prompt finish receipt was completed in this follow-up. `node --test scripts/company-os-chat-finish.test.mjs`, `git diff --check`, `bash scripts/agent-red-squigglies.sh`, and `node scripts/shared-tree-doctor.mjs --attribute` passed.

## Status line follow-up — 2026-10-06

- The `status` hook disabled on 2026-10-05 is back as a pure formatter over an in-memory cache. That does not keep it inside the 4 ms budget under memory pressure: Tern's log (`~/Library/Logs/Tern/tern.log`) shows overruns at 20:50, 21:01 and 22:41 on 2026-10-05 for the earlier formatter, and one more at 05:20:04 on 2026-10-06 for the cache-only formatter (machine load average about 10). A disabled formatter hides the segment until reload. The formatter now only indexes segment tables built at load, the cheapest form available; no formatter can avoid overruns while the UI thread itself is stalled.
- The window-half poller that fed it ran `company-os status` from a `tern.timer` callback. Tern disabled that `timer` hook for exceeding 50 ms at 01:09, 02:02 and 02:13 on 2026-10-06, which stopped polling and froze the segment until reload. The window `load` hook also exceeded 50 ms at 02:34–02:36, so under memory pressure any window-side work can lose its hook.
- Polling now runs in the host half and publishes `{phase, seq}` through `tern.kv`; the window re-reads it from its timer and from `focus` and `command_finished` events, and shows "status stale" after three missed polls. In an isolated Tern 0.5.0 daemon the host published `error` for a not-ready workspace (matching `company-os status`, exit 1) and `ready` with an incremented `seq` for a CLI that reported a URL. The window half was not run live: `tern shot` does not load user plugins.

## Completion bar — 2026-10-07

- Native panels are not the completion bar. The integration is proven only when one governed `companyos chat` turn makes a governed tool call (settled or explicitly denied by the host) and settles with a finish receipt naming harness `omp` and the admitted model. `node scripts/company-os-governed-turn-proof.mjs` runs that turn and checks the host records; `--run-id … --receipt …` checks an interactive Tern turn. Runbook: `docs/company-os/GOVERNED_TURN_PROOF.md`.
- Not yet run live. Record each attempt below with its `--json` output.
