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

Counts below are the `yes` / `partly` / `no` cells in each checklist's
"In Blood" column after the 2026-12-26 lane merges. They describe source
coverage, not a pass on every platform.

| Checklist             |    Rows |     yes | partly |    no |
| --------------------- | ------: | ------: | -----: | ----: |
| [omp](omp.md)         |     187 |     179 |      8 |     0 |
| [Tern](tern.md)       |     206 |     206 |      0 |     0 |
| [vibemon](vibemon.md) |     246 |     245 |      1 |     0 |
| [roboomp](roboomp.md) |      89 |      89 |      0 |     0 |
| [ovnfs](ovnfs.md)     |      45 |      43 |      2 |     0 |
| **All five**          | **773** | **762** | **11** | **0** |

Tern, vibemon, ovnfs and roboomp together are 586 rows: 583 yes, 3 partly, 0 no.
