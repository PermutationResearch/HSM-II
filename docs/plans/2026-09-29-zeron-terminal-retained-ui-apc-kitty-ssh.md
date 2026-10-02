# Zeron terminal: omp retained UI over APC, kitty keyboard + graphics, SSH

Status: PLAN — Phase 0 spikes done (findings below); phases 1–6 not started. Date: 2026-09-29.
Repos: desktop fork `external/company-os-desktop` (receiver, keyboard, graphics),
parent `tools/omp-extensions` (omp sender).

## Goal

Running `omp` inside the Zeron terminal — locally, on a Zeron remote device, or
over plain `ssh` — lets Zeron render omp's session natively (transcript, tool
calls, thinking, usage) from a structured event stream carried in-band as APC
strings on the PTY. Non-Zeron terminals see nothing different. Separately, the
Zeron terminal gains the kitty keyboard protocol and the kitty graphics
protocol (the subsets listed below — not "100% kitty compat").

## Ground truth (surveyed 2026-09-29)

Zeron terminal (paths relative to `external/company-os-desktop`):

- Output path: `portable-pty` reader (8 KiB reads) → `pump_output` 12 ms
  batches → `TerminalEvent::Data{seq, data: base64}` with a 1 MB replay ring
  (`crates/engine/src/terminals.rs` ~L50, ~L316, ~L346) → `SubscribeTerminal`
  stream (local, or relayed unchanged for remote devices, `crates/engine/src/rpc.rs:630`)
  → `apply_stream_event` (`crates/ui/src/terminal/panel.rs:663`) →
  `Emulator::feed` (`crates/ui/src/terminal/emulator.rs:197`).
- Chunk boundaries (read size, batch window, replay trim, reconnect at
  `after_seq`) can split any escape sequence, including APC.
- vte 0.15 swallows APC (`State::SosPmApcString`); alacritty never sees it.
  **Every APC consumer needs a pre-parser filter.**
- alacritty_terminal 0.26 tracks kitty keyboard mode flags but only when
  `Config.kitty_keyboard = true`; `Emulator::new` leaves it false. Key encoding
  is ours: `keystroke_bytes` (`crates/ui/src/terminal/view.rs:299`) is legacy
  xterm only. No key-up handling exists in `crates/ui`.
- Rendering is a custom GPUI `Element` (`TerminalElement`, `view.rs` ~L445)
  with known grid geometry; no image/overlay hook; `RenderImage` unused.
- Replies to the PTY (DA/DSR) go back immediately via `WRITE_TERMINAL`
  (`panel.rs:680-702`).
- Env on spawned shells: `TERM=xterm-256color`, `COLORTERM=truecolor`,
  `TERM_PROGRAM=Company OS` (`terminals.rs` ~L207).
- Native transcript renderer already exists: `rows_for_entry(&SessionMessageEntry, …)`
  (`crates/ui/src/transcript.rs:747`).

omp 17.3.5 (compiled Bun binary; no source locally):

- Extensions (`tools/omp-extensions`, `export default function(pi)`) receive
  `message_*`, `tool_execution_*`, `turn_*`, `agent_*`, `session_*` events
  in-process, can `process.stdout.write`, read `ctx.mode`, and consume raw stdin
  via `ctx.ui.onTerminalInput`. They **cannot replace the TUI renderer**.
- `omp --mode rpc|rpc-ui` already emits the same events as JSONL with a
  documented schema (upstream `pi-coding-agent/dist/modes/rpc/rpc-types.d.ts`)
  and accepts commands (`prompt`, `steer`, `abort`, `get_messages`, …) on stdin.
- Verified in phase 0: omp's stdin parser delivers a host-sent APC intact to
  `onTerminalInput` (see findings).

## Key decisions

1. **Sender = omp extension in TUI mode (not a fork, not `--mode rpc-ui`).**
   APC-on-stdout is what makes the SSH story free: the stream rides the same
   PTY bytes as the text UI. `rpc-ui` needs Zeron to own the process and has no
   terminal fallback. A fork is only needed for decision 3's "full takeover".
2. **Payload = omp's RPC event schema, versioned, inside our own APC frames.**
   Reuse the existing, documented event JSON instead of inventing a component
   tree. "Prop deltas" are already what `message_update` carries.
3. **MVP view = native pane over a live grid, not a takeover.** omp keeps
   painting ANSI (editor, dialogs, fallback). Zeron renders the native
   transcript from the stream and keeps the grid for the editor rows; the user
   can flip to raw grid at any time. A no-ANSI "retained takeover" needs omp to
   suppress its own transcript rendering → upstream change or fork; deferred.
4. **Display-only trust.** Any program in the PTY can emit these frames
   (`cat` a file). Native view is presentation only: it never renders Company
   OS approval chrome and never executes actions on its own. Host→omp actions
   are sent only in response to user input in the native view.

## Wire protocol `zui` v1 (draft)

Frame: `ESC _ zui ; <k=v,…> ; <base64 payload> ESC \`

| key | meaning |
|-----|---------|
| `v` | protocol version (`1`) |
| `t` | `q` query, `hi` hello/ack, `snap` full snapshot, `ev` event, `rs` resync request, `act` host action |
| `s` | monotonically increasing frame seq (per omp session) |
| `m` | `1` = more chunks follow (kitty-style), `0`/absent = last |
| `id`| omp session id (lets the host drop frames from a stale/nested session) |

- Payload is base64(JSON) so it never contains ESC, BEL, or C1 ST. Chunk at
  4096 base64 bytes. Host caps an assembled frame (proposal: 4 MiB) and a
  pending-frame count; over-cap frames are dropped and trigger `rs`.
- Namespace `zui` cannot collide with kitty graphics (`G…`).
- **Handshake (in-band, SSH-safe):** extension writes
  `ESC_zui;t=q,v=1ESC\` followed by `ESC[c` (DA1) on `session_start` in TUI
  mode. Zeron answers `ESC_zui;t=hi,v=1,caps=…ESC\` before the DA1 reply.
  DA1 arriving without `hi` ⇒ not Zeron ⇒ extension stays silent. Env
  (`TERM_PROGRAM`, `LC_TERMINAL=Zeron`, which OpenSSH commonly forwards via
  `SendEnv LC_*`) is only a hint to skip the probe latency, never proof.
- **Snapshot + deltas:** after `hi`, the extension sends `snap` (session
  header + messages so far), then `ev` per event. Host detects a `s` gap
  (replay trim, reconnect, dropped frame) → sends `rs` → extension sends a
  fresh `snap`.
- **Host → omp:** `act` frames written into the PTY input (e.g. `abort`,
  `steer`, `prompt` from a native composer), consumed by the extension through
  `onTerminalInput`. Fallback if omp's input parser mangles APC (phase 0
  finding): a private OSC or DCS carrier.

## Phases

### Phase 0 — spikes (small, answer the unknowns)
- P0.1 Does a host-sent APC reach `ctx.ui.onTerminalInput` intact? Test with a
  throwaway extension under a PTY harness; if not, pick OSC/DCS for `act`.
- P0.2 Emit one `zui` frame from an extension and confirm it is invisible in
  Terminal.app/iTerm2/kitty/Ghostty/tmux (tmux needs `allow-passthrough on`
  and DCS wrapping — document, don't auto-enable).
- P0.3 Confirm GPUI in the pinned `wingleeio/zed` rev exposes key-up events
  (gates kitty `REPORT_EVENT_TYPES`).
- Exit: written findings appended to this plan; protocol draft amended.

#### Phase 0 findings (2026-09-29)

Harness: throwaway extension + Python `pty.fork` driver running real
`omp 17.3.5 --no-session --no-extensions --no-skills --no-rules --no-lsp -e spike.ts`
(scratchpad only; nothing installed, no omp session saved).

- **P0.1 — APC host→omp works, with extension-side reassembly.**
  - omp's stdin buffer (`packages/tui/src/stdin-buffer.ts`) classifies
    `ESC _ … ESC \` (and DCS `ESC P … ESC \`) as one sequence, capped at
    16 MiB. A complete `zui` frame reached `ctx.ui.onTerminalInput` as a single
    string, including a 200 KB frame. Returning `{consume: true}` keeps it
    out of the editor.
  - Split frames: a gap ≤ 50 ms between the two halves was reassembled by
    omp; a gap ≥ 100 ms made omp flush the prefix as one delivery and the rest
    as per-character deliveries (`E`,`N`,`D`,`ESC \`), still in order.
  - Consequence: the extension keeps a small reassembly state — after a
    delivery that starts with `ESC _ zui;` but lacks `ESC \`, consume and
    append every following delivery until the terminator (cap size and time).
    Host-side `act` frames stay small (< 1 KiB) and are written in one write.
  - omp's own probe on startup is `ESC[?u ESC[c` (kitty keyboard query + DA1).
    The `zui` probe (`ESC _ zui;t=q,v=1 ESC \`) was written by the extension on
    `session_start` at stdout byte 143, before the first TUI paint; `ctx.mode`
    was `"tui"`, `hasUI` true.
- **P0.2 — frames are invisible in:** iTerm2 and WezTerm (screenshots: a
  query frame plus a 2-chunk 8 KB frame printed between `BEFORE|` and
  `|AFTER` left nothing between the bars). **Untested:** Terminal.app (launch
  via `open` timed out, error -1712), kitty and Ghostty (not installed), tmux
  (not installed). omp already wraps its own escapes in tmux DCS passthrough
  (`ESC Ptmux; … ESC \`, ESC doubled) when `TMUX` is set — the `zui`
  extension must do the same.
- **P0.3 — GPUI (pinned `wingleeio/zed` 5d1f83d9) supports what phases 4–5
  need:** `KeyUpEvent` + `div::on_key_up` (mac `NSKeyUp` mapped in
  `crates/gpui_macos/src/events.rs:136`), `KeyDownEvent.is_held` (kitty
  repeat events), and `Window::paint_image(bounds, radii, Arc<RenderImage>, …)`.
- **Bonus — how omp picks terminal features (affects phases 4–5):**
  - Kitty keyboard: omp probes `ESC[?u` at startup, so once Zeron sets
    `Config.kitty_keyboard = true` (alacritty answers the query) omp should
    switch to kitty keyboard with no omp change. Needs confirming in phase 4.
  - Kitty graphics: omp picks the image protocol from a terminal-name table
    (kitty, ghostty, wezterm, warp → kitty; iterm2 → OSC 1337), keyed off env.
    `TERM_PROGRAM=Company OS` maps to no image protocol. `PI_FORCE_IMAGE_PROTOCOL=kitty`
    overrides it; Zeron can set that on spawned shells once phase 5 lands
    (local only — over SSH the user sets it or omp adds a Zeron entry upstream).

Protocol amendments from phase 0: `act` carrier stays APC (no OSC/DCS
fallback needed); extension implements fragment reassembly; extension wraps
output in tmux passthrough when `TMUX` is set.

### Phase 1 — shared APC splitter (Zeron, `crates/ui/src/terminal/apc.rs`)
- Stateful per-tab filter in front of `Emulator::feed`: states Ground / Esc /
  InApc(prefix, buf); passes every non-APC byte through unchanged and in order;
  emits `ApcFrame { namespace, params, payload }`; handles `ESC \` and C1 ST
  per vte's rules; CAN/SUB abort; size caps; reset on reconnect/replay resume.
- Routes `zui` → retained-UI decoder, `G` → graphics (phase 5), anything else
  → dropped (today's behaviour).
- Tests (unit, `cargo test -p zeron-ui terminal::`): every split point of a
  frame across two feeds; interleaved text+APC; oversize; unterminated then
  reset; byte-exact passthrough of the existing emulator test corpus.

### Phase 2 — `zui` protocol crate + omp sender
- Zeron: decoder (chunk reassembly, seq/gap tracking, version check,
  handshake responder writing `hi` via the existing PTY-reply path).
- Map omp RPC events → `SessionMessageEntry` so `rows_for_entry` renders them.
  Unknown event types are ignored, never fatal.
- omp: new extension `tools/omp-extensions/extensions/zui.ts` — probe, snapshot,
  event forwarding, chunking, `rs` handling; stays silent when not negotiated
  or `ctx.mode !== "tui"`. Registered in `package.json` `pi.extensions`.
- Contract fixture: recorded JSONL of real omp events checked into both repos'
  tests; round-trip test (TS encoder → Rust decoder) over the fixture.

### Phase 3 — native view in the terminal pane
- When a tab has an active `zui` session: native transcript view (reusing
  `transcript.rs` rows) occupying the pane, with the grid's bottom rows (omp's
  editor/status) still live; a toggle returns to the raw grid. Session end or
  `id` change reverts to grid.
- Native-view actions (abort, steer) emit `act`; keystrokes otherwise still go
  to the PTY unchanged.
- Verification: run real omp in Zeron, screenshot both views; grid fallback
  works when the extension is absent.

### Phase 4 — kitty keyboard protocol
- `Config.kitty_keyboard = true`; expose mode bits beside `app_cursor_mode`.
- New encoder: `CSI code[:alt] ; mods[:event] [; text] u` plus the legacy
  forms kitty keeps (arrows/F-keys with `CSI 1;mods X`), honoring the five
  flags: disambiguate (1), event types (2, needs key-up), alternate keys (4),
  all keys as escapes (8), associated text (16). Push/pop/query are handled
  by alacritty already.
- Tests: table-driven against the kitty spec examples; mode off ⇒ bytes
  identical to today's `keystroke_bytes`.
- Payoff: omp already uses kitty keyboard when available
  (`kittyProtocolActive`), e.g. Shift+Enter.

### Phase 5 — kitty graphics protocol (subset)
- Supported: transmission `t=d` (direct, chunked `m=1`), formats `f=24|32|100`
  (RGB, RGBA, PNG), `o=z` compression; actions `a=t|T|p|d|q`; placement by
  cursor with `c`/`r` cell sizing, `z` index; delete by id/placement/all;
  query responses (`OK` / `E…`) via the PTY-reply path; `q=1|2` quieting.
- Refused with an error reply: `t=f|t|s` (local file/temp/shm — a security
  and SSH hazard), animation (`a=f|a|c`), Unicode placeholders `U=1` (later).
- Storage: per-tab image store with a byte quota and LRU eviction; placements
  anchored to absolute grid lines so they scroll with content and are dropped
  when their lines leave scrollback; alt-screen clear drops placements.
- Rendering: `paint_image` in `TerminalElement::paint` at
  `origin + cell·(col,row)`; split-pane read-only views share the store.
- Tests: decoder units; `kitty +kitten icat` and `timg`/`chafa` manual checks.

### Phase 6 — SSH and remote hardening
- Mostly free by design (in-band handshake, byte-transparent stream). Work:
  e2e test `ssh localhost omp` inside a Zeron terminal; a fuzz harness that
  re-chunks a recorded PTY stream at random boundaries and asserts identical
  decoded frames + grid; slow-link behaviour (large `snap` chunking, no
  head-of-line stall of text); reconnect resync.
- The extension must be installed on the remote host's omp
  (`omp plugin install`); document it — no auto-install.
- Zeron remote devices already relay the stream unchanged; add one relay test
  (`crates/engine/tests/device_routing.rs`) carrying a `zui` frame.

## Risks

1. APC sent to omp's stdin is mangled → P0.1 decides the `act` carrier before
   phase 2 commits to one.
2. MVP "native pane + live editor rows" looks half-native → accepted for MVP;
   full takeover is a separate decision needing an upstream omp hook.
3. Frame spoofing by other programs in the PTY → display-only trust rule,
   session `id` binding, caps; no authority ever derives from `zui`.
4. Shared dirty trees (both repos have unrelated modifications) → work on
   feature branches, stage only owned hunks.

## Out of scope

`omp` fork; full retained takeover; kitty features beyond the listed subsets
(OSC 99 notifications, remote control, animation); auto-enabling tmux
passthrough; Windows PTY specifics.
