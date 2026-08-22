# `osolmaz/pi-workflows` source review for Company OS Desktop

Date: 2026-08-20  
Upstream snapshot: [`6a95b970a9a7ed240b5f92c857d22dcdbc38101b`](https://github.com/osolmaz/pi-workflows/commit/6a95b970a9a7ed240b5f92c857d22dcdbc38101b) (`0.11.1`, committed 2026-08-19)  
Decision: useful as a source of viewer/interaction patterns and possibly a thin adapter target; not a suitable replacement for Company OS workflow authority, persistence, or execution.

## Evidence boundary

This is an evidence-constrained primary-source review. GitHub repository metadata, the recursive repository tree, the upstream `0.11.1` commit, `README.md`, `package.json`, `herdr-plugin.toml`, `DESIGN_PHILOSOPHY.md`, and the native Herdr integration plan were inspected. A follow-up inspected the targeted graph, replay, inspector, controller, decision, and executor files named below at the same exact commit. A complete source archive was not audited, and upstream tests were not executed. Documented product behavior is distinguished below from source-level verification of its implementation.

## Focused UX comparison

The targeted source inspection confirms that the useful part is deeper than a generic “workflow viewer,” while still being separable from the Pi-owned runtime:

| Surface | What `pi-workflows` does | What Company OS should take |
| --- | --- | --- |
| Live graph | Deterministic layout, explicit queued/running/waiting/terminal states, separate replay focus, and current/waiting-node following in [`tui/src/layout.rs`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/src/layout.rs), [`tui/src/render.rs`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/src/render.rs), and [`tui/src/ui/mod.rs`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/src/ui/mod.rs). | Stable positions, distinct live/replay styling, branch/attempt cues, and active/waiting focus—but derive every status from the Company OS ledger/run story. |
| Temporal replay | Workflow and fine-event cursors, explicit Live rejoin, timestamp-paced transport, revision-gap resnapshotting, stale-on-reconnect display, and sequence-defined causality in [`tui/src/ui/timeline.rs`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/src/ui/timeline.rs), [`docs/live-replay-protocol.md`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/docs/live-replay-protocol.md), and [`docs/session-event-journal.md`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/docs/session-event-journal.md). | Company OS `run_story` snapshots plus monotonic patches; sequence is truth, timestamps are animation; replay-bounded panes and explicit stale/live state. |
| Node inspector | Steps, trace, conversation, and info scopes share one replay cutoff in [`tui/src/ui/mod.rs`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/src/ui/mod.rs). | Overview, evidence/trace, conversation, and receipts/policy tabs; default to replay-visible data and make full-run/spoiler scope explicit. |
| Controller UX | A strong desired/observed reconciliation model in [`docs/CONTROLLERS.md`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/docs/CONTROLLERS.md), but mostly command/raw-JSON presentation in [`src/extension/controller-host.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/extension/controller-host.ts) and [`src/viewer/cli.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/viewer/cli.ts). | Keep reconciliation semantics; improve the product with readiness, desired-vs-observed state, conditions, retries, effects/receipts, child runs, blocker, and next action. Skip raw-JSON-first controls. |
| Human decisions | Canonical subject separated from allowlisted presentation, digests/revision, durable parking, verified human source, immutable first-writer settlement, and exactly-once continuation in [`src/workflows/decision-presentation.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/workflows/decision-presentation.ts), [`src/extension/decision-channels.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/extension/decision-channels.ts), and [`docs/HUMAN_DECISIONS.md`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/docs/HUMAN_DECISIONS.md). | Adapt the contract nearly wholesale. The model may propose a choice but never attest that a human approved it; Zeron displays only Company OS legal choices and sends the exact winning decision back to Company OS. |

Its executor seam is narrow enough to inspire an adapter boundary, but the shipped headless executor launches Pi specifically: compare [`src/workflows/types.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/workflows/types.ts) with [`src/host/rpc-executor.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/src/host/rpc-executor.ts). Company OS should normalize Pi, OMP, Claude, Codex, cloud API, and local-model events behind its own adapter/broker seam; provider-native records remain evidence, not workflow or approval authority.

## What is directly evidenced upstream

The repository describes itself as a “workflow engine, JSON control-flow tool, and live terminal viewer for the pi coding agent.” It is a public TypeScript repository created on 2026-07-18, with 71 stars, 5 forks, and one open issue at the review snapshot. Its repository topic is `herdr-plugin`, and GitHub classifies its license as MIT. See the [repository](https://github.com/osolmaz/pi-workflows) and [GitHub repository API record](https://api.github.com/repos/osolmaz/pi-workflows).

The release commit provides stronger implementation evidence than that summary:

- [`package.json`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/package.json) identifies an npm package, `@osolmaz/pi-workflows` version `0.11.1`, described as a workflow/controller runtime with a live terminal viewer for Pi. Its lockfile shows at least one concrete storage dependency, `better-sqlite3`; this is evidence of a local SQLite-backed component, but the inspected diff does not establish what data is authoritative in it. See [`package-lock.json`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/package-lock.json).
- [`tui/Cargo.toml`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/tui/Cargo.toml) defines a Rust crate, also version `0.11.1`, whose description is “Terminal viewer and live replay server for pi-workflows run bundles.” This evidences a real terminal UI/replay surface, not a native desktop GUI.
- [`herdr-plugin.toml`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/herdr-plugin.toml) declares plugin id `osolmaz.pi-workflows`, Linux/macOS support, and minimum Herdr `0.7.0`. Crucially, its own description is narrow: “Open the active Pi Workflows run in piw from a managed Herdr pane.” That is viewer/pane hosting, not evidence that Herdr owns workflow state or execution.
- [`test/cli.test.ts`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/test/cli.test.ts) contains an automated CLI test that supplies a fake `herdr` executable, reads the installed plugin record, and asserts a `pi-workflows.herdr-sync.v1` result including version and enabled state. This establishes an implemented CLI synchronization contract and some automated coverage. It does not establish end-to-end tests against a real Herdr host or Pi runtime.

The upstream [`README.md`](https://github.com/osolmaz/pi-workflows/blob/6a95b970a9a7ed240b5f92c857d22dcdbc38101b/README.md) documents a TypeScript graph model with `agent`, `compute`, `notify`, `action`/`shell`, and `checkpoint` nodes; structured outputs and explicit edges; composition by including child workflows; local durable run bundles; a standalone host for parked runs; controllers with desired/observed state; human decision gates; and the `piw` live/replay viewer. Agent nodes are documented as running inside the current Pi conversation. Runs are documented under `~/.pi/agent/workflows/runs/`, with `pi-workflows host` able to resume parked work. These are first-party product contracts, but their failure, fencing, and persistence semantics were not independently verified against all implementation modules in this review.

## Architecture and dependency interpretation

The inspected evidence supports a three-part shape:

1. A TypeScript/npm workflow and controller package associated with the Pi coding agent.
2. A Rust `piw` terminal viewer/live replay server for run bundles.
3. A thin Herdr plugin/CLI integration that discovers or synchronizes the plugin and opens the active run in a managed pane.

The evidence does **not** support treating Herdr as the workflow engine or system of record. The manifest wording and mocked CLI contract instead point to Herdr as a host and lifecycle/viewer integration. Replacing this layer with Company OS would mean implementing equivalent launch/discovery/run-selection behavior at the Company OS desktop boundary, not importing a Herdr authority model.

The following implementation details remain unverified in this review: the complete JSON/tool schema; all validation rules; scheduling, retry, cancellation, and resume fencing; the run-bundle and live-replay wire formats; SQLite schema and transaction ownership; and the complete public API behavior. These should not be treated as Company OS-compatible merely because the upstream first-party docs describe the associated product behavior.

## Maturity and implemented-versus-aspirational assessment

There is clear evidence of implemented, versioned software: an npm package, Rust TUI crate, plugin manifest, CLI integration test, and an `0.11.1` release commit. The repository was only about one month old at the snapshot, so the version number and visible popularity should not be mistaken for long production history. No claim is made here about a published GitHub Release, CI status, test count, coverage, production deployments, API stability, or real-host integration because those surfaces were not inspected.

| Claim or surface | Verdict from inspected evidence |
| --- | --- |
| Pi-oriented workflow/controller package | Implemented package surface exists; detailed semantics unverified |
| JSON control-flow tool | Project-level claim only in inspected material; representation/execution unverified |
| Terminal viewer | Implemented Rust crate is evidenced |
| Live replay server | Implemented crate surface is evidenced; protocol/behavior unverified |
| Herdr integration | Implemented manifest plus tested sync contract |
| Herdr as workflow authority | Not supported; evidence indicates managed-pane/viewer hosting |
| Native desktop application | Not evidenced; the visible UI is a terminal viewer |
| SQLite persistence | Dependency evidenced; ownership/schema semantics unverified |

## Fit with Company OS Desktop / Zeron

Company OS already has the authority and workflow layers that `pi-workflows` appears to overlap. The desktop fork explicitly makes Company OS authoritative for principals, permissions, tasks, approvals, evidence, receipts, and terminal outcomes, while its Loro/CRDT state is only a viewport cache ([`external/company-os-desktop/COMPANY_OS_FORK.md`](../../external/company-os-desktop/COMPANY_OS_FORK.md)). Company OS also already defines native dynamic-workflow planning, a sole-ledger rule, conservative v1-to-v2 conversion, and an explicit prohibition on a second workflow language, ledger, scheduler, or execution engine ([`docs/company-os/native-dynamic-workflows.md`](../company-os/native-dynamic-workflows.md)). Its strict v2 model is represented by [`schemas/company_os_workflow_definition.v2.json`](../../schemas/company_os_workflow_definition.v2.json), while [`src/company_os/run_story.rs`](../../src/company_os/run_story.rs) already exposes one server-authoritative `hsm.company_os.run_story.v1` projection containing nodes, frames, events, economics, receipts, blockers, conclusions, and legal actions.

The native Zeron fork now closes the first bounded product gap. Its RPC surface includes `ReadCompanyWorkflows` and `DecideCompanyWorkflowApproval` in [`external/company-os-desktop/crates/rpc/src/lib.rs`](../../external/company-os-desktop/crates/rpc/src/lib.rs); [`external/company-os-desktop/crates/engine/src/company_surfaces.rs`](../../external/company-os-desktop/crates/engine/src/company_surfaces.rs) fetches the bounded run catalog and one server-owned run story, and [`external/company-os-desktop/crates/engine/src/company_workflow_story.rs`](../../external/company-os-desktop/crates/engine/src/company_workflow_story.rs) reduces it to a prompt/payload/credential-free projection. The poll-refreshed native panel in [`external/company-os-desktop/crates/ui/src/workflow_story.rs`](../../external/company-os-desktop/crates/ui/src/workflow_story.rs) provides a run catalog, live graph, sequence replay controls, replay-event/node inspector, controller/blocker presentation, provider/model/economics facts, and two-step approve/reject controls. It renders decisions only when the selected run story supplies the matching legal approval action; Company OS still rechecks authority and records the mutation.

This is intentionally the first native slice, not a claim of full `piw` parity. Revisioned live patches/reconnect state, timestamp-paced play/speed controls, branch-aware graph layout, multi-tab replay-bounded trace/conversation/receipt panes, and the full digested multi-channel human-presentation envelope remain follow-on work. Some require extending the Company OS server projection rather than inventing state in Zeron.

Accordingly:

| Upstream concept | Company OS treatment |
| --- | --- |
| `piw` terminal run viewer / replay UX | **Reuse or adapt ideas.** Project Company OS run-story/frame/evidence events into a viewer surface. |
| Managed Herdr pane integration | **Replace with thin Company OS Desktop hosting.** Launch/focus the viewer from a verified Company OS run identity and scopes. |
| Pi invocation | **Keep behind the Company OS provider broker/ACP boundary.** Pi is one governed provider, not the authority. |
| JSON workflow/control-flow engine | **Do not import as a second engine.** Compile/translate only if there is a concrete interoperability need. |
| SQLite store | **Do not make authoritative.** At most use an explicitly disposable/local replay cache keyed to Company OS run/event ids. |
| Live replay/run bundles | **Potentially valuable adapter seam.** Prefer Company OS native events; otherwise write a one-way exporter, never dual-write business truth. |

## Recommended bounded prototype

Do not fork the upstream engine into the Zeron desktop yet. Prototype only the thin, valuable seam:

1. Add revisioned run-story patches and explicit stale/reconnecting/live state so an open native graph updates without polling or causal ambiguity.
2. Add deterministic branch-aware layout and coupled semantic/fine-event cursors, followed by timestamp-paced play and bounded speed controls.
3. Expand the inspector into replay-bounded overview, trace, conversation, and receipt/policy scopes. Future-result visibility must require an explicit spoiler/full-run mode.
4. Extend the Company OS human-decision projection with canonical subject/presentation digests, revision, expiry, logical audience, typed choices, verified source, idempotency, and settlement receipt; keep Zeron a renderer and exact-choice submitter.
5. Only if terminal compatibility remains valuable after the native panel matures, prototype a one-way Company OS-run-story-to-`piw` adapter in a disposable cache. Never dual-write business truth or import upstream SQLite rows into Company OS.

Before copying upstream code, a licensing/dependency/test audit should still inspect the complete archive, all tests/CI, and whether `piw` can consume an external event source without starting the upstream engine. The credible conclusion is: **Company OS replaces the thin Herdr host seam, the Zeron desktop adapts the viewer and decision model, and Pi remains one execution adapter alongside OMP, Claude, Codex, cloud inference, local models, and future providers—never a second engine, store, or authority plane.**
