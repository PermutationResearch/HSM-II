# Company OS plugin for Tern

This Tern plugin makes governed Company OS AgentChat the primary entry point
and adds a native readiness block. The Company Console is available as a
separate browser action, and the optional OMP MCP profile stays read-only.

## Install

From the repository root, link the plugin into Tern:

```sh
tern plugin link ./integrations/tern-companyos
tern plugin list
```

Tern reloads linked plugins when their files change. To remove the link, run:

```sh
tern plugin unlink companyos
```

The palette actions run `HSM_COMPANY_OS_CLI` when it is set, or
`$HOME/.local/bin/companyos` otherwise. This explicit path works even when a
desktop-launched Tern shell does not inherit the login shell's `PATH`. The
actions open a new tab in the focused pane's current directory, when available.
For remote Tern sessions, install the Company OS CLI on that session host or
set `HSM_COMPANY_OS_CLI` there.

## Palette actions

Open the command palette and search for **Company OS**:

| Action | What it does |
|---|---|
| Company OS AgentChat — Start governed chat | Runs the machine-local Company OS CLI in a new tab. Point the CLI to `./company-os chat` from this checkout; Company OS then admits and owns the OMP TUI run. |
| Open Company OS Console | Opens `/workspace/start` on `127.0.0.1`, using `HSM_COMPANY_CONSOLE_PORT` or port `3050`. It does not start the Company OS services. |
| Check Company OS readiness | Runs `companyos status` in a new tab. |
| Open Company OS readiness cockpit | Opens a native Tern block that runs `companyos status` once and shows a ready, checking, or error state. Use its Refresh button, `F5`, or `r` to check again. |
| Connect OMP to Company OS (read-only) | Runs `companyos mcp connect omp`. This explicit action installs the read-only Company OS MCP profile in OMP. |
| Check OMP connection | Runs `companyos mcp doctor --client omp` in a new tab. |

The Tern integration itself is available from the command palette and status
bar. The readiness cockpit is a native Tern block; it reports the CLI's
read-only readiness result, including the ready Workspace URL or the CLI error.
Its progress indicator covers the overall workspace check, not individual
services. The Console action opens the separate Company Console browser view.
Use AgentChat for governed conversational work.

The OMP profile is useful for read-only Company OS tools. Use **Company OS
AgentChat — Start governed chat** when a turn needs the host-admitted terminal run and its
Company OS governance receipts.

When Tern's status bar is enabled, an **AgentChat** segment is also shown. Click
it to start governed AgentChat in a new tab.

To add a key binding, add an unused chord to Tern's `settings.json`:

```json
{
  "keybinds": {
    "cmd+shift+g": "plugin.companyos.agentchat"
  }
}
```

Choose a chord that is free in your active Tern preset. User key bindings take
precedence over plugin defaults.

## Trust and scope

Tern plugins run with the current user's access to files and programs; Tern
does not prompt for per-plugin permissions. This plugin opens the Console URL,
adds one status segment, registers palette actions, and provides one native
block. Selecting a CLI action starts the fixed command shown above through
Tern's login shell. Opening or refreshing the block runs only `companyos
status`, with a 15-second timeout. It does not read or store Company OS
credentials, make direct API requests, run commands automatically when Tern
starts, or send telemetry. Review `window.luau` and `host.luau` before linking
it.

The host half defines the readiness block. It adds no shell hooks and does not
change command output handling. Its status probe runs on the current session
host, so remote sessions need a Company OS CLI at the configured path there.
