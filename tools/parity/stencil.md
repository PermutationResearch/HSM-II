# Stencil (GitHub org `stencil-hq`) tools

Note: `stencilhq` (as named in the task) does not exist on GitHub; the org the project references is `stencil-hq`.
Sources: G = `gh repo list stencil-hq` and `gh api repos/stencil-hq/<repo>/readme` (read 2026-12-24). F = stencil-hq/tern FEATURES.md (via gh api). V = ~/hsm-stack/vibemon/README.md. W = ~/hsm-wt-omp. P = ~/hyper-stigmergic-morphogenesisII.

## Which tools the project uses or mentions

| feature (tool)                                      | what it does (source)                                                                                                         | in Blood               | evidence                                                                      | size | depends on                                                  |
| --------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------- | ---------------------- | ----------------------------------------------------------------------------- | ---- | ----------------------------------------------------------- |
| tern (MIT) - used                                   | Terminal and agent workspace (G; P/docs/plans/2026-10-04-omp-tern-surface-protocol.md)                                        | partly                 | Blood Terminal, desk, keep and look. See [the Tern checklist](tern.md).       | L    | see rows below                                              |
| roboomp (MIT) - evaluated, not adopted              | GitHub bot (G)                                                                                                                | partly, see roboomp.md | tools/issues, tools/agent                                                     | -    | GitHub                                                      |
| ovnfs (MIT) - used                                  | Agent checkouts (P/docs/OVNFS_AGENT_CHECKOUTS.md:13)                                                                          | partly                 | tools/checkout, see ovnfs.md                                                  | M    | mount support or a copy                                     |
| vibemon (MIT) - used                                | microVM sandboxes (P/docs/company-os/remote-execution-backend.md:224)                                                         | partly                 | tools/microvm, see vibemon.md; the Rust provider still uses `vmon`            | L    | Apple Virtualization, guest kernel from the vibemon release |
| abkit (no licence reported) - not used              | WebKit-based headless browser for agents (G; P/docs/plans/2026-12-22-local-agent-coding-stack.md)                             | not ported             | nothing here calls it, and without a licence its source may not be reused     | -    | -                                                           |
| dquickts (licence "Other") - not used               | Durable QuickJS (same sources)                                                                                                | not ported             | nothing here calls it; a C engine, so a port would be a new JavaScript engine | -    | -                                                           |
| Harness Playbook (article, not a tool)              | Design of an agent session kernel (P/docs/company-os/STENCIL_HARNESS_PLAYBOOK_COMPARISON.md:4)                                | partly                 | comparison is against Company OS (Rust), not Blood: same file :20-30          | -    | no                                                          |
| "Stencil's parallel walker", "Stencil's own SQLite" | Components deliberately not used (W/tools/code-index/README.md:44-45). Which repo ships them: not identified from what I read | no                     | decided against, with measurements: same lines                                | -    | -                                                           |
| slab (MIT) - not used                               | UI design language, pre-alpha (G)                                                                                             | not ported             | nothing here uses it                                                          | -    | -                                                           |
| wasm-grammars (licence "Other") - not used          | Tree-sitter grammars as WASM (G)                                                                                              | not needed             | code-index links the grammars themselves: tools/code-index/README.md          | -    | -                                                           |
| tern-sdk (MIT, archived) - not used                 | Old home of Tern's SDK (G)                                                                                                    | not ported             | archived by its authors                                                       | -    | -                                                           |

## Feature checklists

The detailed tables track the implementation in this tree. A supported feature
may still require a particular operating system, service or executable.

- [Tern](tern.md) covers terminal controls, session recovery, browser panes,
  plugins, editor, agent chat and desktop panels.
- [ovnfs](ovnfs.md) covers checkout storage, mounts, snapshots, transfers and merge behavior.
- [roboomp](roboomp.md) covers issue intake, reviews, approval and the optional proxy.
- [vibemon](vibemon.md) covers the VM lifecycle and remote sandbox API.
- [omp](omp.md) covers the agent CLI, tools and model providers.
