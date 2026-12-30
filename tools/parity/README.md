# What is ported and what is not

The tables compare each original program with its Blood counterpart. The
original survey dates from 2026-12-24. Each row describes implementation
coverage. Check the test results separately for platform support and skips.

| Original              | Table                    | Ours                                                |
| --------------------- | ------------------------ | --------------------------------------------------- |
| omp 19.8.11           | [omp.md](omp.md)         | `agent`                                             |
| Tern 1.0.3            | [tern.md](tern.md)       | [`term`](../term/README.md), `keep`, `look`, `desk` |
| vibemon 0.4.1         | [vibemon.md](vibemon.md) | [`microvm`](../microvm/README.md)                   |
| roboomp               | [roboomp.md](roboomp.md) | [`issues`](../issues/README.md), `agent`            |
| ovnfs                 | [ovnfs.md](ovnfs.md)     | `checkout`                                          |
| Stencil's other tools | [stencil.md](stencil.md) |                                                     |

## Checklist totals

The source review on 2026-12-27 counted the `yes`, `partly` and `no` cells
in the "In Blood" column. Platform validation is tracked in each checklist.

| Checklist             |    Rows |     yes | partly |    no |
| --------------------- | ------: | ------: | -----: | ----: |
| [omp](omp.md)         |     187 |     185 |      2 |     0 |
| [Tern](tern.md)       |     206 |     203 |      3 |     0 |
| [vibemon](vibemon.md) |     246 |     246 |      0 |     0 |
| [roboomp](roboomp.md) |      89 |      89 |      0 |     0 |
| [ovnfs](ovnfs.md)     |      45 |      44 |      1 |     0 |
| **All five**          | **773** | **767** |  **6** | **0** |

The 31 terminal helpers and 14 Look helpers identified in the earlier review
now have production callers. Output folding now survives reflow and handles
Kitty images. Desktop integration includes Explorer actions through WSL.
The Windows tests verify the registration commands with a stand-in.

Six entries remain partial. [Tern](tern.md) has limits in the surface
renderer, Luau window UI and film editor. [Agent](omp.md) still depends on
licensed binary analysis software and vendor subscription clients.
[Checkout](ovnfs.md) requires WSL for drive mounts.

The mobile and registry rows count the implemented clients and their
automated tests. They do not certify real device delivery, a signed install,
a live registry upload or vendor accounts. The separate [Stencil catalog](stencil.md)
lists other projects outside the five implementation tables.

The [Linux VM test](vibemon.md#vm-verification) booted Debian using the
production QEMU backend with software emulation. SDK compatibility tests ran
separately on the process stand-in.

## Interactive comparison

The UI review used Tern 1.0.4, omp 19.8.14 and Vibemon 0.4.1. The original
checklist versions remain above. Compare the first pane, split, second tab,
command palette and find bar using a 1000 × 640 dark terminal. Test the
palette by switching to a live split and then a saved session. Narrow the
results with `#panes` followed by a pane title.

Start Agent on a fresh terminal without credentials. Press Enter to defer
setup, type `/` and try Tab, then narrow the menu to `/model`. An unsent
draft must survive a missing provider. A script with no subcommand should
still fail. Check `agent login` and `/login` for available clients and try
cancelling the picker. See `start-settings.test.mjs` and `login.test.mjs`
in `tools/agent`.

For the fleet UI, check sign-in, the overview range, table alternatives,
host and team links, template ID copying, filters, the creation dialog, actions on paused and running guests and
sign-out. At phone width, each sandbox should show identity, state and its
action menu without horizontal scrolling. The browser fixtures in
`tools/microvm` exercise the UI separately from the QEMU boot path.
