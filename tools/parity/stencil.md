# Stencil (GitHub org `stencil-hq`) tools

Note: `stencilhq` (as named in the task) does not exist on GitHub; the org the project references is `stencil-hq`.
Sources: G = `gh repo list stencil-hq` and `gh api repos/stencil-hq/<repo>/readme` (read 2026-12-24). F = stencil-hq/tern FEATURES.md (via gh api). V = ~/hsm-stack/vibemon/README.md. W = ~/hsm-wt-omp. P = ~/hyper-stigmergic-morphogenesisII.

## Which tools the project uses or mentions

| feature (tool)                                      | what it does (source)                                                                                                         | in Blood            | evidence                                                                                                                                                                                 | size | depends on                                                  |
| --------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- | ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---- | ----------------------------------------------------------- |
| tern (MIT) - used                                   | Terminal and agent workspace (G; P/docs/plans/2026-10-04-omp-tern-surface-protocol.md)                                        | yes                 | Blood Terminal, desk, keep and look. See [the Tern checklist](tern.md): 206 yes, 0 partly, 0 no.                                                                                         | L    | see rows below                                              |
| roboomp (MIT) - evaluated, not adopted              | GitHub bot (G)                                                                                                                | yes, see roboomp.md | tools/issues, tools/agent. [roboomp.md](roboomp.md): 89 yes, 0 partly, 0 no.                                                                                                             | -    | GitHub                                                      |
| ovnfs (MIT) - used                                  | Agent checkouts (P/docs/OVNFS_AGENT_CHECKOUTS.md:13)                                                                          | partly              | tools/checkout, see ovnfs.md: 43 yes, 2 partly, 0 no. Live WinFsp and a Windows `checkout.exe` remain.                                                                                   | M    | mount support or a copy                                     |
| vibemon (MIT) - used                                | microVM sandboxes (P/docs/company-os/remote-execution-backend.md:224)                                                         | partly              | tools/microvm, see vibemon.md: 245 yes, 1 partly, 0 no. The Rust provider still uses `vmon`.                                                                                             | L    | Apple Virtualization, guest kernel from the vibemon release |
| abkit                                               | WebKit engine and ABHost wire protocol                                                                                        | partly              | [abhost-client](../abhost/README.md) speaks the wire protocol to a separately installed ABHost. The WebKit fork and native presentation layer remain external.                           | L    | matching ABHost installation                                |
| dquickts                                            | Native TypeScript, resumable execution and heap snapshots                                                                     | partly              | [durable-js](../durable-js/README.md) hosts the pinned C engine from Blood. Full and incremental checkpoints, branch slices and suspended calls. No interactive editor or Node/Bun host. | L    | native dquickts library                                     |
| Harness Playbook (article, not a tool)              | Design of an agent session kernel (P/docs/company-os/STENCIL_HARNESS_PLAYBOOK_COMPARISON.md:4)                                | partly              | comparison is against Company OS (Rust), not Blood: same file :20-30                                                                                                                     | -    | no                                                          |
| "Stencil's parallel walker", "Stencil's own SQLite" | Components deliberately not used (W/tools/code-index/README.md:44-45). Which repo ships them: not identified from what I read | no                  | decided against, with measurements: same lines                                                                                                                                           | -    | -                                                           |
| slab (MIT) - not used                               | UI design language, pre-alpha (G)                                                                                             | not ported          | nothing here uses it                                                                                                                                                                     | -    | -                                                           |
| wasm-grammars (licence "Other") - not used          | Tree-sitter grammars as WASM (G)                                                                                              | not needed          | code-index links the grammars themselves: tools/code-index/README.md                                                                                                                     | -    | -                                                           |
| tern-sdk (MIT, archived) - not used                 | Old home of Tern's SDK (G)                                                                                                    | not ported          | archived by its authors                                                                                                                                                                  | -    | -                                                           |

## Feature checklists

The detailed tables track the implementation in this tree. A supported feature
may still require a particular operating system, service or executable.

- [Tern](tern.md) covers terminal controls, session recovery, browser panes,
  plugins, editor, agent chat and desktop panels.
- [ovnfs](ovnfs.md) covers checkout storage, mounts, snapshots, transfers and merge behavior.
- [roboomp](roboomp.md) covers issue intake, reviews, approval and the optional proxy.
- [vibemon](vibemon.md) covers the VM lifecycle and remote sandbox API.
- [omp](omp.md) covers the agent CLI, tools and model providers.

## Checklist totals

Counts are the `yes` / `partly` / `no` cells in each checklist after the
2026-12-26 lane merges.

| Checklist             |    Rows |     yes | partly |    no |
| --------------------- | ------: | ------: | -----: | ----: |
| [Tern](tern.md)       |     206 |     206 |      0 |     0 |
| [ovnfs](ovnfs.md)     |      45 |      43 |      2 |     0 |
| [roboomp](roboomp.md) |      89 |      89 |      0 |     0 |
| [vibemon](vibemon.md) |     246 |     245 |      1 |     0 |
| [omp](omp.md)         |     187 |     179 |      8 |     0 |
| **All five**          | **773** | **762** | **11** | **0** |

Tern, ovnfs, roboomp and vibemon together are 586 rows: 583 yes, 3 partly, 0 no.
