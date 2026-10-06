# Company OS plugin for Tern

This Tern plugin makes governed Company OS AgentChat the primary entry point
and adds a native operations cockpit for workspace health and the Beads work
queue. The Company Console is available as a separate browser action, and the
optional OMP MCP profile stays read-only.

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

Every probe and action runs the same Company OS command, resolved in this
order:

1. `HSM_COMPANY_OS_CLI`, when set.
2. The checkout's `scripts/company-os` through `/bin/bash`, where the checkout
   is `HSM_COMPANY_OS_REPO` when set, else the checkout this plugin is linked
   from. The bash launcher works even when a desktop-launched Tern does not
   inherit Node on `PATH`.
3. `$HOME/.local/bin/companyos`.

The same checkout is the Beads workspace. Actions open a new tab in the
focused pane's current directory, when available. For remote Tern sessions,
install the Company OS CLI on that session host or set `HSM_COMPANY_OS_CLI`
there.

## Palette actions

Open the command palette and search for **Company OS**:

| Action | What it does |
|---|---|
| Company OS AgentChat — Start governed chat | Runs `companyos chat` in a new Tern tab. Company OS admits the run and opens the OMP TUI. |
| Open Company OS Console | Opens `/workspace/start` on `127.0.0.1`, using `HSM_COMPANY_CONSOLE_PORT` or port `3050`. It does not start the Company OS services. |
| Check Company OS readiness | Runs `companyos status` in a new tab. |
| Open Company OS cockpit | Opens a native Tern block with workspace health, Beads queue counts, and the five highest-ranked ready Beads. Use **Refresh all**, `F5`, or `r` to rerun the read-only checks. |
| Open Beads ready work | Opens `br ready` in a Tern tab at the linked checkout or `HSM_COMPANY_OS_REPO`. |
| Open blocked Beads | Opens `br blocked` in a Tern tab at the linked checkout or `HSM_COMPANY_OS_REPO`. |
| Connect OMP to Company OS (read-only) | Runs `companyos mcp connect omp`. This explicit action installs the read-only Company OS MCP profile in OMP. |
| Check OMP connection | Runs `companyos mcp doctor --client omp` in a new tab. |

The Tern integration is available from the command palette. The cockpit shows
the Company OS readiness result and a read-only Beads snapshot: open, ready,
in-progress, and blocked counts plus up to five ready issues. The Company OS
readiness probe reports workspace, API, and AgentChat together; the Beads
counts and ready list come from the linked checkout's Beads workspace. Each
section has an explicit loading or error state. Refresh reruns both checks.
Use **Open Beads ready work** or **Open blocked Beads** to continue in the
Beads CLI, and use AgentChat for governed conversational work.
CLI actions leave an interactive shell open after the command finishes so their
output remains visible. `companyos` in the table means the command resolved as
described under **Install**.

The OMP profile is useful for read-only Company OS tools. Use **Company OS
AgentChat — Start governed chat** when a turn needs the host-admitted terminal
run and its Company OS governance receipts.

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

## Status line

When Tern's status line is on (**Settings → Status line**, `"status_bar": true`),
the plugin adds a **Company OS** segment:

| Segment | Meaning | Click |
|---|---|---|
| `Company OS` | `company-os status` reported a ready workspace URL | Starts governed AgentChat |
| `Company OS not ready` | The last check failed or timed out | Opens the cockpit |
| `Company OS …` | No check has finished yet | Opens the cockpit |

The **host** half runs `company-os status` shortly after the plugin loads and
then every 60 seconds (15-second timeout), once for the whole Tern daemon, and
stores only the phase in `tern.kv`. The **window** half copies that phase every
3 seconds (and on pane focus) into a cache and calls `tern.chrome.refresh()`
when it changed. The status formatter reads the cache and does no IO and no
allocation.

Why it is split: Tern disables a hook that exceeds its wall-clock budget (4 ms
for chrome formatters, 50 ms for window calls, 2 s for host calls) until the
plugin is reloaded, and the window half has blown 50 ms on process spawns when
the machine was loaded. The slow work now lives in the host half; the window
half only reads one small stored value. Under heavy machine load Tern can still
disable any hook, including the formatter. If the segment freezes or vanishes,
run **Reload plugins** (or `tern plugin reload`); the palette actions and the
cockpit block do not depend on the status line.

## Governed chat and the managed host

AgentChat admission, provider evidence, and receipt settlement always target
the managed Company OS runtime on `127.0.0.1:3847`, which
`scripts/company-os-agentchat.sh` pins. The terminal chat client ignores
ambient API-base aliases on purpose, so another loopback service cannot
receive a governed admission request.

## Trust and scope

Tern plugins run with the current user's access to files and programs; Tern
does not prompt for per-plugin permissions. This plugin opens the Console URL,
registers palette actions, adds one status-line segment, and provides one
native block. It does not read or store Company OS credentials, make direct
API requests, or send telemetry. Review `window.luau` and `host.luau` before
linking it.

What runs, and when:

- **Palette actions** start the fixed command shown above in a new tab, through
  Tern's login shell, and leave a shell open afterwards so the output stays
  visible.
- **The status line** runs the read-only `company-os status` from the host half
  shortly after the plugin loads and every 60 seconds after that, with a
  15-second timeout, whether or not the status line is switched on.
- **The cockpit block** runs the read-only `company-os status`,
  `br stats --no-activity --json`, and `br ready --limit 5 --json` when it
  opens and when you refresh it. The `br` executable is `HSM_COMPANY_OS_BR`
  when set, else `br` on the daemon's `PATH`, else `~/.local/bin/br`. The two
  Beads palette actions resolve it the same way in the tab's shell. When no
  `br` is found the cockpit shows the Beads card as unavailable and the tab
  prints how to fix it.

None of these probes change Beads issues or Company OS state. They run on the
current session host, so remote sessions need the CLI and Beads workspace at
the configured paths there.
