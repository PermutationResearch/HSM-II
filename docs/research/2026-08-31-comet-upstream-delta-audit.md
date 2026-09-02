# Comet upstream delta audit for Company OS Desktop

Date: 2026-08-31  
Audit target: `external/company-os-desktop`  
Upstream: <https://github.com/zeronsh/comet>

## Result

Company OS Desktop is still based on upstream commit
`b53a68e09270ac9248995c8dfc8d6e102936ff7a`, immediately after the upstream
`v0.2.1` release. The fetched upstream `main` is
`b3fa51872f70c8f973c241b659cf0c166766f4f5` from 2026-08-25, and the latest
release is `v0.2.29`.

The delta is substantial:

- 378 upstream commits when merge commits are included;
- 259 non-merge upstream patches with no patch-equivalent commit in the
  Company OS branch;
- 260 changed upstream paths, with 57,711 insertions and 9,786 deletions;
- 67 paths changed by both upstream and the committed Company OS fork;
- 32 conflicts in a read-only `git merge-tree` simulation;
- 5 upstream-changed paths also have current uncommitted desktop work:
  `apps/zeron/src/main.rs`, `crates/harness/src/acp/mod.rs`,
  `crates/rpc/src/device_room.rs`, `crates/rpc/src/lib.rs`, and
  `crates/ui/src/icons.rs`.

A blind merge, reset, or replacement is unsafe. A reviewed merge or staged
series of selective ports can preserve the Company OS work.

## Company OS work that must remain authoritative

The following fork-owned behavior is additive and must not be replaced by
Comet's local/session authority:

- Company OS remains authoritative for companies, principals, permissions,
  tasks, approvals, evidence, receipts, and terminal outcomes.
- `company-os-viewport` remains a projection/cache boundary. Comet Loro/CRDT
  documents must not become business truth.
- The governed provider broker and server-issued company/principal/scope/run
  grants remain the only production provider boundary.
- Native provider subagents must not bypass `company_os_delegate_subagent` or
  create unreceipted child work.
- The fork's `CompanyOs`, `OpenRouter`, `Local`, and `Omp` harness identities
  and its governed Pi/OMP/Codex/Claude behavior must be unioned with upstream,
  not removed.
- GPUiX remains the selected customer renderer. Raw `crates/ui` is a behavior
  donor, so upstream UI work should normally be re-expressed in GPUiX rather
  than making the old renderer canonical again.
- Fork-owned package identity, data paths, release buckets, tenant IDs, and
  endpoints must remain. No merge may reconnect the product to Zeron's
  production edge or WorkOS tenant.
- Current uncommitted Outcome Radar, connector, and GPUiX work must be preserved
  as concurrent work, not treated as merge debris.

The committed fork also contains 34 new Company OS paths absent at the base,
including the viewport, Company OS engine surfaces, governed auth/catalog and
runtime policy, workforce UI, workflow story, extension settings, and contract
tests. Current uncommitted work adds the GPUiX application and connector assets.
Those files are not the primary merge-conflict risk; the risk is losing their
registrations and authority checks in shared `lib.rs`, RPC, harness, picker,
shell, and packaging files.

## Upstream work worth adopting

### P0: delivery, sync correctness, and transport safety

Adopt before enabling any fork-owned multi-device sync edge:

- `v0.2.3` through `v0.2.5`: high-latency connection work, removal of the
  legacy S2 chat path, 450 kbps cold-open behavior, pull-first HTTPS transport,
  and checkpoint-strand/cursor hardening.
- PR 159 (`913b532`): durable worktree creation and bounded relay calls.
- PR 165 (`43a6b44`): new-worktree sends do not silently degrade and
  undelivered sends remain visibly queued.
- PR 168 (`7616469`): durable delivery on bad networks, queued attachments,
  relay-delivery tests, network-path handling, and wake/retry changes.
- PR 172 (`b9deeb4`): chat cursor-gap repair and re-issuing dead send attempts.
- PR 211 (`eac4938`): prevents registry cursors from jumping over unapplied
  rows, the root of an upstream missing-sessions incident.
- PR 212 (`2e17a87`): orphan sweeps wait for server truth and unreadable HTTP
  acknowledgements retry.
- PR 140 (`80c7da7`): bearer headers, request/response body caps, and bounded
  pull/push responses.

These are higher value than cosmetic changes. They address data loss,
indefinite `Sending`/`Working` states, false delivery, and unbounded network
responses. The fork is local/cache-only by default, so they are not evidence of
a current Company OS production incident; they are prerequisites for safely
turning remote sync on.

### P1: native harnesses and the missing OpenCode integration

Upstream `v0.2.6` through `v0.2.22` changed the harness architecture:

- native Claude, Codex, and Cursor drivers;
- Grok and per-subagent transcript visualization;
- native slash-command rediscovery;
- durable subagent steering and correct killed-subagent state;
- provider failures surfaced instead of permanent `Working`;
- a native OpenCode HTTP/SSE driver with truthful completion and thinking;
- OpenCode model discovery limited to connected providers.

The current Company OS fork has no `HarnessId::Opencode`. Upstream does, and
also adds `Ultracode` and `Ultrathink` reasoning modes. This is the clearest
missed integration.

Do not copy upstream's harness enum or modules wholesale. The correct result is
the union of:

```text
Company OS fork: CompanyOs, OpenRouter, Local, Omp, governed provider lanes
Upstream:        Opencode, native Claude/Codex/Cursor drivers, new reasoning modes
Shared:          ClaudeCode, Codex, Cursor, Grok, Hermes, Pi, Mock
```

OpenCode and every new native driver must enter through the same Company OS
broker, host binding, scope, approval, delegation, memory, and receipt rules as
the existing production lanes. Upstream native subagent events should project
to governed Company OS child tasks/runs; they must not become an alternate
unreceipted delegation plane.

### P1: large model catalogs and compatibility

- `v0.2.23`: virtualized model picker for catalogs around 7,000 models, with
  provider attribution.
- `v0.2.25`: unknown/newer harness rows remain readable; iOS learns OpenCode.
- `v0.2.28`: harness tabs, tab-scoped search, and merged traits.
- `v0.2.29`: picker jump-forward behavior and keeping the picker open while
  selecting.

These changes fit Company OS' provider breadth. Port the catalog and
compatibility data model first, then render it in GPUiX. Preserve the governed
catalog filter and provider/model warrant; a larger picker must not expose
unadmitted lanes.

### P1/P2: agent and transcript UX

- `v0.2.11` through `v0.2.20`: direct subagent-tab navigation, visible spawn
  chips, model-labelled child agents, correct killed state, transcript live
  anchoring, viewport preservation across chats, and panel-resize fixes.
- `v0.2.24` and `v0.2.28`: thinking rendered as Markdown inside the existing
  tool-group accordion.

Adopt the presentation model, but keep private reasoning out of Company OS
transcript/cache projections according to the existing viewport sanitization
contract.

### P2: diffs, source control, projects, and desktop polish

- `v0.2.4`: inline diff comments staged into the next prompt.
- `v0.2.11`: GitHub pull-request status and projects on other drives.
- `v0.2.20`: side-by-side diffs and a fix for endless back-to-back diff-sync.
- post-`v0.2.29` upstream `main`: sticky active diff-file headers.
- `v0.2.28` through `v0.2.29`: conversation-aware sidebar organization,
  shortcuts, splash/new-session polish, custom themes, accent palettes,
  typography, and Settings in the application menu.

The engine and source-control fixes can be merged into shared backend modules.
Renderer work should be treated as a GPUiX product backlog or donor reference,
not a reason to restore raw `crates/ui` as the customer shell.

### Conditional: iOS

Upstream includes a significant iOS reliability train: single-flight token
refresh, staggered room dials, quiet transcript reveal, delivery recovery,
attachment transfer progress, network state, TestFlight configuration, and
OpenCode compatibility. Port this only if Company OS is shipping an iOS client;
otherwise keep it out of the critical desktop path.

## Merge-risk map

The simulated merge conflicts in 32 paths. The highest-risk groups are:

1. Harness/protocol union: `crates/harness/Cargo.toml`, ACP normalize/driver
   files, harness tests/fixtures, `crates/proto/src/agent.rs`, and
   `crates/proto/src/view.rs`.
2. Authority and execution wiring: `apps/zeron/src/main.rs`, engine registry,
   RPC, sessions, and `crates/rpc/src/lib.rs`.
3. Donor UI: picker, shell, transcript, settings, Markdown, and terminal files.
4. Identity/build: workspace manifests, lockfile, Linux desktop entry, and
   packaging script.

One conflict is structural: upstream deletes `crates/harness/src/acp/cursor.rs`
while the Company OS fork modifies it. Resolve that by porting Company OS
governance into the upstream native Cursor driver, not by preserving both
drivers indefinitely and not by accepting the deletion without replacement.

## Preservation-safe adoption sequence

1. Finish or checkpoint the current uncommitted GPUiX, Outcome Radar, and
   connector work. Do not stash or reset it as part of this audit.
2. Create a dedicated integration branch from the Company OS branch only after
   the shared tree is safe. Record upstream `b3fa518` as the candidate pin.
3. Merge upstream with no automatic conflict commitment. Preserve all
   fork-only files and resolve the manifest/protocol union first.
4. Resolve engine/RPC conflicts while enforcing Company OS authority and
   retaining the local/cache-only default.
5. Resolve harness conflicts by adding native drivers and OpenCode behind the
   governed broker. Add deny-path tests proving native subagents cannot bypass
   Company OS delegation receipts.
6. Bring in P0 sync/transport patches and their upstream regression tests.
   Keep remote sync disabled until a fork-owned edge and tenant configuration
   pass end-to-end tests.
7. Port picker/catalog and transcript models. Re-express customer-facing UI in
   GPUiX; use raw GPUI only as the donor/reference implementation.
8. Reapply package identity and release/update boundaries, then run the full
   desktop, harness, sync, packaging, Company OS authority, and shared-tree
   verification gates.

## Verification performed

- Fetched `upstream` successfully on 2026-08-31.
- Confirmed merge base `b53a68e09270ac9248995c8dfc8d6e102936ff7a`.
- Confirmed upstream `main` at
  `b3fa51872f70c8f973c241b659cf0c166766f4f5` and tags through `v0.2.29`.
- Read GitHub release notes and exact metadata for the prioritized upstream
  pull requests.
- Compared commit counts, diff statistics, changed paths, fork-only additions,
  and current dirty-path overlap.
- Ran `git merge-tree --write-tree company-os upstream/main`; it returned 32
  conflicts and did not alter the working tree or branch.

No source merge, checkout, rebase, reset, stash, commit, push, build, or test
was performed. This document is an adoption audit, not a claim that the
upstream changes are integrated.
