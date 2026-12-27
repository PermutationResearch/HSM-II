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
| [omp](omp.md)         |     187 |     184 |      3 |     0 |
| [Tern](tern.md)       |     206 |     200 |      6 |     0 |
| [vibemon](vibemon.md) |     246 |     246 |      0 |     0 |
| [roboomp](roboomp.md) |      89 |      89 |      0 |     0 |
| [ovnfs](ovnfs.md)     |      45 |      44 |      1 |     0 |
| **All five**          | **773** | **763** | **10** | **0** |

The 31 terminal helpers and 14 Look helpers identified in the earlier review
now have production callers. Output folding now survives reflow and handles
Kitty images. Desktop integration includes Explorer actions through WSL.
The Windows tests verify the registration commands with a stand-in.

Ten entries still have limitations. [Tern](tern.md) covers six of them across
surface rendering, plugins, headless scripting, the two mobile clients and
mobile alerts. [Agent](omp.md) records the remaining dependencies on licensed
tools, subscription providers and authenticated publishing. The [Checkout
launcher](ovnfs.md) requires WSL. Hardware and account checks are separate
from the source count.

The [Linux VM test](vibemon.md#vm-verification) booted Debian using the
production QEMU backend with software emulation. SDK compatibility tests ran
separately on the process stand-in.
