# `totec448-spec/chat-on-steroids` source review

Date: 2026-08-26

Upstream snapshot: [`bd2d6fde6c5687e0b5abb0abe1ff327555d33538`](https://github.com/totec448-spec/chat-on-steroids/commit/bd2d6fde6c5687e0b5abb0abe1ff327555d33538) (`v2.0.1`, committed 2026-08-25)

License: MIT

Scope: external-repository evidence only. This note identifies comparison candidates; it does not decide whether Company OS already has an equivalent under another name.

## Executive finding

Chat On Steroids is implemented software, not a concept repo. It is a focused Windows desktop bridge that lets a user keep ChatGPT's web UI while a local Electron app exposes approved PC capabilities through MCP. A companion Chrome extension supplies the unusual part: it observes ChatGPT's rendered and React/Fiber state, correlates connector calls to exact conversations, replaces generic tool rows with locally recorded evidence, carries a durable local session across a fresh ChatGPT conversation, and opens/reuses worker chats.

The strongest candidates for “it has this and Company OS may not” are therefore not basic MCP/file/terminal tools. They are:

1. **In-place augmentation of ChatGPT's own web UI.** The extension observes ChatGPT, binds its connector request ids to local records, and can replace the page's generic “Called tool” rows with exact local outcomes. It also puts Compact, Goal and worker controls beside ChatGPT's composer. This is implemented in [`extension/fiber.js`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/extension/fiber.js#L508-L525), [`extension/content.js`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/extension/content.js#L4005-L4067), and the tool-summary reducer in [`src/main/session/summarize.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/session/summarize.ts#L1-L12), with extensive DOM tests in [`test/content-script.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/content-script.test.ts).
2. **Compact & Resume as a crash-recoverable conversation transfer.** The app asks ChatGPT for a handoff, then atomically rebinds the same local session, workspace and swarm identity from conversation A to conversation B. The implementation has durable claim/commit/recovery state rather than treating a summary as the authority: see [`src/main/session/continuation.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/session/continuation.ts#L1-L55), the rebind in [`src/main/session/store.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/session/store.ts#L1766-L1843), and [`test/resume.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/resume.test.ts).
3. **Reusable ChatGPT worker conversations.** A prime conversation spawns separate ChatGPT tabs; finished workers sleep, free a concurrency slot, and can be reopened in the same conversation with their transcript and workspace intact. Identity is the browser-proven conversation, not a model-carried token. The state machine and durable acceptance barriers are in [`src/main/agents.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/agents.ts#L1-L72) and are exercised in [`test/agents.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/agents.test.ts#L1641-L1802).
4. **A per-chat autonomous continuation loop.** An optional second model on OpenRouter reads only user messages and final ChatGPT answers, returns a strict `stop|continue` JSON decision, and—when work is explicitly unfinished—types the next user message into ChatGPT. Provider reasoning, malformed output, control tokens and ambiguous `NO_REPLY` results fail closed. This is source-backed in [`src/main/goal.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/goal.ts#L1-L39), its strict OpenRouter request contract ([lines 448–485](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/goal.ts#L448-L485)), its output guard ([lines 709–757](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/goal.ts#L709-L757)), and [`test/goal.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/goal.test.ts).
5. **Frame- and snapshot-fenced Windows Computer Use.** Screenshot coordinates are bound to retained immutable frame ids, UI Automation references are bound to snapshot/generation identity, batches expose partial-completion routes, and the same call can wait for a compact postcondition and capture the resulting state. The implementation is in [`src/main/computer/index.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/computer/index.ts#L887-L979) and its frame enforcement ([lines 1053–1127](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/computer/index.ts#L1053-L1127)), with coverage in [`test/computer.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/computer.test.ts), [`test/computer-stale-ref.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/computer-stale-ref.test.ts), and [`test/computer-frame-bounds.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/computer-frame-bounds.test.ts).
6. **A highly productized local-to-ChatGPT connection path.** The setup UI guides the user through separate Core and Desktop MCP apps, OpenAI Secure MCP Tunnel configuration, browser-extension pairing and observed health. The two MCP surfaces have separate secret paths and discovery budgets rather than one large tool catalog; see [`src/main/mcp/surfaces.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/surfaces.ts#L1-L21) and [`src/renderer/index.html`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/renderer/index.html#L175-L370).

These are real implementation seams, but no live ChatGPT session was run during this review. The extension-dependent behaviors are source- and test-backed, not independently validated against today's ChatGPT production DOM.

## Architecture

The source supports four cooperating planes:

| Plane | Implemented responsibility | Primary evidence |
| --- | --- | --- |
| Electron main process | Permission/config authority; MCP servers; file, command and desktop execution; local persistence; tunnels | The upstream architecture map and authority split in [`AGENTS.md`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/AGENTS.md#L21-L67) |
| Core MCP surface | `read`, `view_image`, `find`, `apply_patch`, `exec_command`, `write_stdin`, `session`, `agents`; at most seven live schemas | [`docs/tool-surface.md`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/docs/tool-surface.md) and [`src/main/mcp/surfaces.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/surfaces.ts#L88-L130) |
| Desktop MCP surface | `observe` and batched `computer` for screenshots, windows/UIA, input and clipboard | [`src/main/mcp/surfaces.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/surfaces.ts#L132-L160) and [`src/main/mcp/tools-desktop.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/tools-desktop.ts) |
| Chrome MV3 extension + loopback bridge | Chat identity, transcript and tool evidence, page augmentation, compaction, Goal delivery, worker-tab orchestration | [`extension/manifest.json`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/extension/manifest.json), [`extension/content.js`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/extension/content.js), and [`src/main/bridge.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/bridge.ts) |
| Electron renderer | Local permissions, connection/setup health, retained-session viewer, handoff and worker status; deliberately not a replacement chat client | [`src/renderer/index.html`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/renderer/index.html#L88-L175) and [`src/renderer/chat.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/renderer/chat.ts#L1-L9) |

Persistence is local files rather than a database or hosted service. Session activity is append-only JSONL, canonical streaming messages are atomically replaceable shards, and assets/handoffs are separate files ([`src/main/session/store.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/session/store.ts#L1-L20)). Swarm and extension-command state use small atomically renamed JSON snapshots ([`src/main/durable.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/durable.ts#L1-L15)). This is credible local crash recovery; it is not evidence of multi-user or distributed durability.

## Feature and integration inventory

### Source-backed product capabilities

- Approved-root file reads/search and multi-file V4A/Codex-compatible text patches, including per-operation create/edit/move/delete permissions.
- Real PowerShell/cmd execution plus interactive `node-pty` sessions; related command batches can share one shell process and working directory.
- Local retained session search/read with exact authored prose, bounded tool expansion, cursors and incremental suffix updates.
- Browser-captured transcript and connector evidence with exact request-id-to-conversation correlation that fails closed on conflicting identities. The correlation tests are in [`test/correlation.test.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/test/correlation.test.ts).
- Screen capture, window/UI-control inspection, mouse, keyboard and clipboard actions on Windows.
- Compact & Resume, optional auto-compaction around the locally estimated 400k-token line, optional Goal loop, and experimental reusable worker chats.
- Home, Setup, Chat and Activity views. The checked-in screenshots show a concrete permissions/health dashboard, a worker-aware session timeline and an extension pairing/overwrite popup: [`app-home.jpg`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/docs/images/app-home.jpg), [`app-chat.jpg`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/docs/images/app-chat.jpg), and [`extension-popup.jpg`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/docs/images/extension-popup.jpg).

### External integrations

| Integration | Evidence and boundary |
| --- | --- |
| ChatGPT web custom MCP apps | Primary product path. Requires a ChatGPT workspace with Developer mode/custom MCP availability; the app does not host the model or replace ChatGPT's UI ([README requirements](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/README.md#L47-L68)). |
| OpenAI Secure MCP Tunnel | Recommended path; separate Core/Desktop tunnel ids. Release builds bundle a pinned tunnel client, and the setup reads its health ([`src/main/tunnel/index.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/tunnel/index.ts#L1-L12)). |
| Cloudflare quick tunnel / self-hosted HTTPS tunnel | Alternative transports, implemented as tunnel adapters and documented in the setup ([README](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/README.md#L88-L96)). |
| OpenRouter | Used only by optional Goal mode/model listing, not as the app's primary chat runtime ([`src/main/goal.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/goal.ts#L42-L92)). |
| Windows / Chrome | Windows 10/11 x64 and Windows 11 ARM64; Chrome 116+ for the extension-dependent experience. No macOS, Linux, Firefox or Edge release is evidenced. |

No business-system connectors, company/tenant data model, task/project ledger, hosted collaboration service, provider-agnostic model runtime, or workflow-definition engine is present in the inspected source. The product is intentionally a local personal bridge around ChatGPT.

## Security and control boundaries

There is meaningful hardening:

- MCP binds to `127.0.0.1`, uses a different random secret path for each surface, rejects non-loopback Host/Origin headers, and rebuilds handlers from live permissions ([`src/main/mcp/server.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/server.ts#L1-L12), [listener setup](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/mcp/server.ts#L259-L282)).
- Filesystem paths are canonicalized and checked against approved roots, including symlink/junction escape handling ([`src/main/sandbox.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/sandbox.ts#L1-L10)).
- Secrets use Electron `safeStorage`, which maps to Windows DPAPI ([`src/main/secrets.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/secrets.ts#L1-L15)).
- The renderer uses context isolation, no Node integration, Electron sandboxing and a deny-all permission-request handler ([`src/main/index.ts`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/index.ts#L71-L82), [lines 251–252](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/src/main/index.ts#L251-L252)).

The word “controlled” must still be qualified. Fresh installs intentionally start with every capability enabled, read-only off and experimental multi-agent on. Commands run with the user's ambient Windows authority and are not folder-sandboxed; desktop control is not folder-scoped; path containment is application-level rather than kernel/VM isolation ([README security boundaries](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/README.md#L106-L119)). This is a configurable local permission boundary, not a governed per-action approval/receipt system and not a strong execution sandbox.

The extension and worker automation are also an explicit risk boundary: upstream says they depend on observing and automating ChatGPT's web UI, are not a documented public ChatGPT automation API, and may implicate account terms or break as the site changes ([README warning](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/README.md#L98-L104)).

## Deployment and UX maturity

- `v2.0.1` has separate Windows x64 and ARM64 NSIS installers, a standalone extension zip and SHA-256 checksum file. The installers are unsigned, so SmartScreen warnings are expected ([release](https://github.com/totec448-spec/chat-on-steroids/releases/tag/v2.0.1); [README](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/README.md#L102-L104)).
- Release CI verifies, packages and natively smoke-tests both architectures, then publishes reviewed notes and checksum-verified artifacts. See [`release.yml`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/.github/workflows/release.yml) and [`publish.yml`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/.github/workflows/publish.yml).
- The UX is more complete than a typical developer bridge: guided setup, effective permission toggles, read-only kill switch, tunnel diagnostics, observed ChatGPT arrival/tool-call clocks, session search/timeline, worker states and extension status are all represented in source and screenshots.
- It remains explicitly **beta**, the installers are unsigned, the extension is loaded unpacked, and the architecture is Windows/Chrome/ChatGPT-specific.

## Maturity and verification evidence

GitHub's public API was queried on 2026-08-26. At that point the repository had been created on 2026-08-22 and reported 139 stars, 14 forks and 2 open issues ([repository API](https://api.github.com/repos/totec448-spec/chat-on-steroids)). The `v2.0.1` release was published on 2026-08-25; its assets then showed 35 x64 installer downloads, 3 ARM64 installer downloads, 8 extension-zip downloads and 5 checksum-file downloads ([release API](https://api.github.com/repos/totec448-spec/chat-on-steroids/releases/latest)). Those numbers show early interest and real release consumption, not production longevity.

The checked-out public history contained only 10 commits and 2 tags. This is not necessarily the development history: upstream documents that it deliberately flattened the public branches and deleted historical tags after a maintainer-email/privacy incident ([incident report](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/docs/public-history-privacy-incident-2026-08-24.md)). Consequently, commit count and the `2.0.1` version cannot support a long-maturity claim.

Testing is substantial:

- The tree has 50 Vitest files covering MCP surfaces, sandboxing, patch/exec parity, session recording, continuation recovery, request correlation, browser DOM/Fiber behavior, workers, desktop automation, tunnel lifecycle, IPC, secrets and packaging. The package scripts run privacy-history verification, TypeScript checking and tests ([`package.json`](https://github.com/totec448-spec/chat-on-steroids/blob/bd2d6fde6c5687e0b5abb0abe1ff327555d33538/package.json#L8-L28)).
- Upstream's Windows CI for the inspected commit completed successfully ([CI run 32903512696](https://github.com/totec448-spec/chat-on-steroids/actions/runs/32903512696)). The final publish run for the same commit also succeeded ([publish run 32903708018](https://github.com/totec448-spec/chat-on-steroids/actions/runs/32903708018)).
- Local `npm ci` completed with zero reported audit vulnerabilities, but warned that this machine's Node 22.16.0 was below the engine ranges requested by `jsdom` and `undici`.
- Local `npm run verify` on macOS was **not green**. Privacy verification and TypeScript checking passed; Vitest collected 1,581 tests, with 1,486 passed, 10 failed and 85 skipped across 50 files. The failures were in Windows-specific paths, PowerShell commands and process/timing assumptions, consistent with upstream's explicit Windows-only CI policy. This result is not evidence that the suite passes cross-platform; the authoritative green evidence is the upstream Windows run.

No code coverage percentage, signed installer, penetration test, independent security audit, production deployment history, or live ChatGPT end-to-end run was evidenced in this review.

## Implemented versus claimed

| Claim or surface | Verdict from inspected evidence |
| --- | --- |
| Local Windows Electron MCP bridge | Implemented, packaged and released |
| Separate Core/Desktop permission and discovery surfaces | Implemented in source and heavily tested |
| Approved-root filesystem containment | Implemented application-level boundary; explicitly not kernel/VM containment |
| Durable local session history | Implemented as JSONL/shards/assets with retention and recovery tests; local-only |
| Compact & Resume preserving one local session | Implemented state machine and tests; no live ChatGPT validation in this review |
| Exact browser conversation/tool attribution | Implemented via extension/Fiber/request-id evidence and tests; dependent on private/unstable web UI structure |
| Reusable multi-agent worker chats | Implemented broker, persistence and tests; experimental browser automation, one prime run at a time |
| Goal loop | Implemented OpenRouter path and fail-closed parsing tests; optional, credit-consuming, off by default |
| Desktop Computer Use | Implemented Windows helper and tests; not folder-scoped, no live Windows probe in this review |
| “Controlled” command execution | Only partially supported: enable/disable permission exists, but commands retain ambient user authority |
| Mature production platform | Not supported by the short public/release history; upstream calls it beta |
| Cross-platform desktop product | Not supported; Windows-only |
| Public supported ChatGPT browser-automation API | Explicitly not supported by upstream |

## Company OS comparison

The comparison target is the canonical Company OS product path: Rust `hsm_console`, Postgres, the Company Console, and the one-command launcher ([`CANONICAL_PRODUCT_PATH.md`](../company-os/CANONICAL_PRODUCT_PATH.md)). The optional Zeron-derived desktop repository is not listed as part of that supported spine, so it is not used to turn experimental or companion behavior into a shipped Company OS claim.

### What Chat On Steroids has that canonical Company OS does not

| Capability | Company OS evidence | Verdict |
| --- | --- | --- |
| Live augmentation of ChatGPT's own web conversation, including browser-proven call attribution, replaced tool rows, and controls beside the ChatGPT composer | Company OS owns its operator chat UI in the Company Console. Its dedicated MCP server is a local stdio wrapper around Company OS APIs, not a ChatGPT extension or Secure MCP Tunnel client ([`COMPANY_OS_MCP_SERVER.md`](../company-os/COMPANY_OS_MCP_SERVER.md)). | **Genuine gap**, if ChatGPT itself is a desired distribution surface. |
| Crash-recoverable Compact & Resume from ChatGPT conversation A to B while preserving one local session, workspace, and worker topology | Company OS automatically compacts older operator notes, retains exact archived notes for deterministic recall, and writes summaries to shared memory ([`agent-chat-server.ts`](../../web/company-console/app/lib/agent-chat-server.ts#L4061)). It does not rebind a live session across two ChatGPT browser conversations. | **Partial analogue, missing product action.** Company OS has stronger durable recall; Chat On Steroids has the clearer rollover UX and transfer protocol. |
| Reusable browser-hosted worker conversations that sleep, free slots, and reopen the exact ChatGPT tab/conversation | Company OS already has durable agents, task ownership, specialist invites in chat, subagent delegation, run forks, isolated branch workspaces, and task/run evidence. Its live product map treats agent-chat and native worker execution as one task/run spine ([`TASK_OS_SYSTEM_MAP.md`](../company-os/TASK_OS_SYSTEM_MAP.md#agent-chat-and-native-worker)). | **Not a general multi-agent gap.** Only the exact “workers are ChatGPT tabs” implementation is absent, and Company OS should not replace its stronger ledger-native model with that constraint. |
| Per-chat second-model Goal loop that decides `stop|continue` and types the next browser user turn | Company OS has first-class goals, recurring workers, triggers, automations, dynamic loop workflows, and task execution, but no equally simple per-chat switch that continues the current ChatGPT conversation until a user-authored goal is met. | **UX gap, not orchestration gap.** Worth borrowing as an operator control over existing durable loops, without browser typing. |
| Windows-wide Computer Use: screenshots, windows/UIA, mouse, keyboard, and clipboard, with every coordinate/ref bound to a retained frame/snapshot and optional same-call postconditions | HSM-II's documented action layer includes browser navigation/click/type/screenshot, files, shell, git, HTTP, and MCP tools ([`HSMII_ACTION_LAYER.md`](../HSMII_ACTION_LAYER.md#what-hsm-ii-provides-today)). No canonical Windows desktop-control surface is documented or exposed in Company OS. | **Genuine capability gap.** The frame/snapshot fencing is the part to copy if Company OS adds GUI automation. |
| Guided Windows x64/ARM64 installers with bundled matching Chrome extension, pinned tunnel client, checksums, and setup steps that become green only after each hop is observed | Company OS has a shell installer/one-command local startup and a partial first-run flow; its own system map labels onboarding partial ([`TASK_OS_SYSTEM_MAP.md`](../company-os/TASK_OS_SYSTEM_MAP.md#beginner-product-spine)). | **Genuine packaging/onboarding gap**, specifically for Windows and ChatGPT MCP distribution. |
| One-screen local capability controls plus a global read-only kill switch | Company OS has materially stronger scoped governance, tenant authority, approvals, execution policy, isolation, and receipts. Its Console permissions route currently centers protected assignment rather than a simple local-machine capability dashboard. | **Genuine usability gap, not a policy gap.** A global “safe mode” projection over existing policy would be valuable. |

### What is not missing from Company OS

Chat On Steroids does not establish a lead in the underlying agent platform:

- File, search, patch, shell, interactive-process, image, browser, HTTP and MCP-connected tools already exist in HSM-II's action layer.
- Company OS already has server-side conversation compaction, exact archived-note recall, shared memory, durable context re-entry, workspace files, evidence artifacts and session/run history.
- Agent coordination is broader: companies, projects, goals, tasks, personas, DRIs, subagents, run forks, approvals, spend, connectors, schedules, webhooks and workflow definitions share one Postgres-backed graph. The live/partial status of these surfaces is catalogued in [`TASK_OS_SYSTEM_MAP.md`](../company-os/TASK_OS_SYSTEM_MAP.md).
- Company OS has stronger execution governance. Chat On Steroids starts fresh installs with every capability on and read-only off; its commands and desktop control run with ambient Windows-user authority. Company OS supports tenant-scoped claims, governed approvals and receipts, thread workspaces, VM/Docker/host isolation and stricter executor paths ([`HSMII_ACTION_LAYER.md`](../HSMII_ACTION_LAYER.md#what-hsm-ii-provides-today)).
- Provider/runtime scope is broader. Chat On Steroids deliberately delegates primary inference to ChatGPT and uses OpenRouter only for Goal mode; Company OS owns model selection, native worker execution, policy, evaluation and promotion.

The scale difference is also material, though size is not quality: the canonical `src/company_os` scan produced 398 Rust files and 250,762 Rust code lines, while the Console scan produced 377 source files and 80,797 TypeScript/TSX/JavaScript/CSS code lines, excluding dependencies and build outputs. Chat On Steroids' inspected tree has 198 tracked files. Company OS is an operating system/control plane; Chat On Steroids is a focused personal bridge.

### What Company OS should borrow

1. **A capability home with an obvious read-only/safe-mode switch.** Project existing Company OS policy into a comprehensible “what can agents do on this machine right now?” page, with live health and immediate revocation.
2. **Explicit session rollover.** Keep Company OS's durable compaction and recall, but add an operator-visible “Compact & Continue” action backed by a claim/commit/recovery receipt. It should create a new run/thread identity while preserving task, workspace, company memory and agent topology—without depending on ChatGPT DOM automation.
3. **Risk-separated tool surfaces.** Chat On Steroids' Core/Desktop split is good product design. If Company OS adds desktop control, discover and authorize it as a separate high-risk capability surface rather than silently adding it to the ordinary worker catalog.
4. **Frame/snapshot-fenced computer use.** Reuse the invariant, not the Windows helper: coordinate actions name an immutable screenshot frame; semantic refs name a bounded UI snapshot; stale geometry fails closed; postconditions produce evidence in the same receipt.
5. **Observed setup, not checklist setup.** First-run should turn green only after Company OS has observed the API, model, worker, MCP client and optional desktop-control path actually working.

### What Company OS should not copy

- Do not depend on ChatGPT's private DOM/Fiber structure for a canonical product path. Upstream itself labels the browser augmentation experimental and subject to breakage and account terms.
- Do not make every capability enabled by default. The current Chat On Steroids default contradicts Company OS's fail-closed governance posture.
- Do not treat approved folders as sufficient isolation for an ambient-authority shell or desktop controller.
- Do not replace durable agents/tasks/runs with browser tabs. A ChatGPT-tab adapter could be an optional edge, but the Company OS ledger must remain authoritative.
- Do not replace Postgres governance and receipts with local JSON session files. Chat On Steroids' persistence is appropriate for a personal bridge, not a multi-company operating ledger.

## Bottom line

Chat On Steroids is ahead in **productizing ChatGPT as the front end to one Windows machine**. Company OS is ahead in **operating a durable, governed multi-agent company**. The highest-leverage response is not to clone the app. It is to import three design ideas—simple capability/safe-mode UX, explicit crash-safe session rollover, and snapshot-fenced computer use—while keeping Company OS's native task ledger, stronger authorization and provider-independent runtime.

## Post-review Company OS response

Company OS implemented the four recommendations that fit its canonical architecture after this review:

- Capability Home now projects effective registered and policy-constrained powers, with a company-global safe/read-only switch enforced at canonical mutation admission.
- Compact & Continue now uses a durable prepare, claim, committing, commit, and reconciliation lifecycle while preserving the source dialogue until the deterministic successor is proven.
- Optional desktop control now has its own separately packaged MCP surface with only `observe` and `computer`; frame and UI-snapshot evidence is database-immutable except for one-way supersession.
- First-run readiness now stays blocked until fresh API, model, worker, and Core MCP evidence exists. Desktop readiness is separately observed and optional.

This narrows, but does not erase, Chat On Steroids' product lead. Company OS still does not have ChatGPT DOM/Fiber augmentation, browser-hosted worker tabs, a production Windows desktop adapter, or the signed Windows installers and extension/tunnel onboarding that make Chat On Steroids immediately useful on one PC. The Company OS desktop surface intentionally fails closed until an adapter is registered; an MCP contract is not being presented as shipped Windows automation.

The response is implemented in [`capability_home.rs`](../../src/company_os/capability_home.rs), [`dialogue_continuation.rs`](../../src/company_os/dialogue_continuation.rs), [`desktop_control.rs`](../../src/company_os/desktop_control.rs), [`setup_readiness.rs`](../../src/company_os/setup_readiness.rs), and the separate [`company-os-desktop-mcp-server`](../../services/company-os-desktop-mcp-server/). No unpublished migration was applied to the live/shared database during the work.
