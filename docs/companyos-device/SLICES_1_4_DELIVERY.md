# Company OS device delivery: Slices 1–4

## Slice 1 — live device runtime

Files: `crates/companyos-device/src/daemon_runtime.rs`, `service.rs`,
`daemon_main.rs`, and CLI wiring in `main.rs`.

Run:

```sh
companyos daemon start
companyos daemon status --json
companyos daemon restart
companyos daemon stop
```

The daemon publishes a private, atomic heartbeat state and accepts authenticated
commands through private file IPC. `status` proves a fresh heartbeat rather than
trusting the presence of a fixture or stale PID file. The macOS implementation
controls `launchd`; direct mode exists only for isolated tests and development.

Employee sees: live Engine health and actionable service errors. Admin sees:
nothing new until the mapped managed heartbeat is connected to the server.

Tests: `employee_can_start_observe_restart_and_stop_the_live_daemon`.

Remaining: production launchd lifecycle needs a signed installed-app acceptance
run; Linux systemd and Windows scheduled-task branches compile but have not run
in this macOS session.

## Slice 2 — doctor that repairs

Files: `crates/companyos-device/src/doctor.rs` plus CLI rendering in `main.rs`.

Run:

```sh
companyos doctor
companyos doctor --fix
```

`--fix` creates/protects local directories, writes a default policy and update
channel when absent, starts the daemon, checks the OS keychain, detects only
policy-allowed harnesses, and invokes the fixed package installer for missing
Claude Code or Codex. It does not install a disallowed or unknown adapter.

Employee sees: one check per path, policy, update channel, daemon, keychain, and
allowed harness. Admin sees: no new console state until Slice 5 joins heartbeats.

Tests: `doctor_fix_starts_the_daemon_and_installs_an_allowed_missing_harness`.

Remaining: the test uses a deterministic fake npm executable; a production
network install was not executed in this session.

## Slice 3 — native macOS first run

Files: `native/companyos_desktop`, `packaging/companyos/macos/Info.plist`, the
macOS bundle installer, and `companyos open`.

Run:

```sh
swift run --package-path native/companyos_desktop companyos-desktop
companyos open
```

Employee sees: a native Company OS window with Engine/Policy/Telemetry/Update
health, Repair, workspace selection, detected Claude/Codex cards, a local-mode
privacy statement, live session output, and menu-bar management state. The app
handles `companyos://connect?harness=...`. Provider credentials are stored in
macOS Keychain under service `com.companyos.desktop`.

Tests: two Swift core tests plus `companyos_open_launches_the_native_desktop_binary`.

Remaining: SSO and a signed/notarized `.app` release are later slices. Warm-start
latency was not benchmarked, so the 1.5-second target is not yet evidenced.

## Slice 4 — real harness control

Files: `crates/companyos-device/src/harness_runtime.rs`, daemon dispatch, CLI
`harness` commands, and native session controls.

Run:

```sh
companyos harness launch claude-code --workspace /path/to/repo --json
companyos harness events SESSION_ID --json
companyos harness pause SESSION_ID
companyos harness resume SESSION_ID
companyos harness attach SESSION_ID --json
companyos harness stop SESSION_ID
```

The engine enforces the existing allow-list and workspace roots, launches the
real `claude` or `codex` binary, keeps output in a local JSONL event stream, and
controls the process group. macOS Keychain credentials are injected only into
the matching child process. Session identifiers must be UUIDs, preventing IPC
path traversal.

Employee sees: live local output and session controls in the native window.
Admin sees: no source, output, prompt, or diff content; none of this local event
stream enters telemetry.

Tests: Claude lifecycle, Codex event stream, and the session path-traversal
regression test.

Update (2026-09-17): interactive adapters now run under a pseudoterminal
(`src/pty.rs`, ported from the platform's `attended_session.rs` recipe: no
`pre_exec`, one slave held, window size set after a slave opens), so a real
`claude` session stays alive and renders instead of exiting with the
`--print` error it produced through pipes. `companyos harness input
<session-id> <text>` delivers operator keystrokes; the daemon records only the
byte count. Proof: `harness_sessions_get_a_terminal_and_accept_operator_input`
plus a manual run of the real binary (alive at 8 s, 19 events, clean stop).

Remaining: no controlling terminal, so `^C`/`SIGWINCH` do not reach the child
(same trade-off as the platform); the native window renders the event stream
as text, not as a terminal, so a TUI's cursor-addressed output needs a
terminal view to be readable; harness-native structured tool/diff events are
not complete. Catalogued non-day-one adapters remain explicit stubs.

## Control-plane join

[`CONTROL_PLANE_JOIN_MAP.md`](CONTROL_PLANE_JOIN_MAP.md) maps enrollment,
identity, policy, managed inventory, telemetry, remote commands, and rollouts to
the repository’s actual runtime-daemon, governance, fleet-telemetry, and console
surfaces. It distinguishes managed inventory from anonymous fleet telemetry and
records every missing adapter rather than inventing a second server.
