# OpenUI visuals for Company OS chat and Zeron

**Status:** read-only chat integration implemented on 2026-10-08 in Console
and Zeron source; shared renderer and native document fixtures verified.
Full native compilation passed; attended desktop proof remains pending.
See [build and verification instructions](../../integrations/company-os-openui/README.md).

Console v2 now adds server compilation to bounded component trees, validated
generic forms, authenticated task/memory binding readback, actor-owned drafts,
and submission into the existing governed Surface/AgentChat path. Draft
persistence passed an isolated PostgreSQL restart/RLS proof. Browser checks use
the real compiler and renderer with a mocked durable API. Native interactive
submission and authenticated live-agent effect verification remain unverified.
Apply the new input-state migration through deployment before enabling the
interactive cohort.

## Outcome

Use [Thesys OpenUI](https://github.com/thesysdev/openui) as the shared
generation and rendering foundation for richer Company OS visuals: charts,
comparisons, tables, cards, explanatory layouts, and eventually forms.
Cover assistant replies in Company OS chat, the browser Console, and the
canonical native Zeron desktop. Preserve readable text and source data with
each visual. Use visuals when they make the user's result easier to understand;
ordinary prose remains appropriate for simple answers.

Keep Company OS identity, transport, history, artifacts, Surface revisions,
approvals, and receipts authoritative. Adopt OpenUI's component and language
layer inside the existing product paths. Zeron remains the canonical shell
under [ADR 0004](../adr/0004-zeron-desktop-is-canonical.md).

## Evidence inspected

Upstream documentation inspected on 2026-10-08:

- [Repository README](https://github.com/thesysdev/openui): component-driven
  prompts, streamed structured UI, and MIT licensing.
- [React runtime](https://github.com/thesysdev/openui/tree/main/packages/react-lang):
  `defineComponent`, `createLibrary`, `Renderer`, and streaming/parser APIs.
- [React UI](https://github.com/thesysdev/openui/tree/main/packages/react-ui):
  reusable visual components and theme integration.
- [Language core](https://github.com/thesysdev/openui/tree/main/packages/lang-core):
  parser and schema-driven prompt generation independent of React.
- [Browser bundle](https://github.com/thesysdev/openui/tree/main/packages/browser-bundle):
  a prebuilt renderer for embedded browser contexts. Its README reports about
  2.2 MB of JavaScript and 150 KB of styles; these are upstream estimates,
  not measurements of a pinned Company OS build.

Local integration seams inspected:

| Surface | Existing seam | Integration responsibility |
| --- | --- | --- |
| Console chat | `web/company-console/app/components/console/WorkspaceAgentTranscript.tsx`, `WorkspaceMarkdownBody.tsx`, `MarkdownWithSourceFootnotes.tsx` | Render assistant visual blocks alongside prose, including replies with notebook citations. |
| Console run views | `web/company-console/app/components/console/RunSurfacesPanel.tsx` | Project accepted visual documents with the existing provenance and revision chrome. |
| Zeron chat | `external/company-os-desktop/crates/ui/src/markdown/render.rs`, `transcript.rs`, `html_visualization.rs` | Host a packaged OpenUI renderer in the existing isolated WebView infrastructure. |
| Zeron generation | `external/company-os-desktop/crates/engine/src/sessions.rs` | Negotiate visual support and supply instructions matching the actual component library. |
| Durable contract | `crates/hsm-api-contract/src/surface.rs`, `web/company-console/app/lib/company-surface.ts` | Validate and version accepted content; retain company/run ownership and event authority. |

The Console currently renders chat through React Markdown. Zeron already has
native chart and Mermaid paths and `t3-html` sandboxed previews. Its HTML source
limit is 256 KiB and its final document limit is 1536 KiB. The stock upstream
bundle therefore cannot simply be pasted into an existing `t3-html` reply.
Trusted renderer assets need a separate packaged path and measured limits.

## Integration design

1. Define one versioned Company OS component library and export its schema and
   generated instructions. Start with read-only text, layout, card, table,
   metric, and chart components. Scope colors and typography to the host theme.
   Include accessible labels and a text/table equivalent of plotted data.
2. Use OpenUI's actual parser and runtime. Pin compatible package versions and
   retain their license notices. Generate prompt instructions from the same
   library the clients use; do not maintain a handwritten approximation of
   OpenUI syntax. The existing Company OS provider and harness transport carries
   the response; rendering must not make another provider call.
3. Deliver a distinct visual block alongside normal assistant prose. Include
   component-library version and streaming/completion state. Negotiate support
   per client and persist enough content to reopen the same visual after a
   restart. An `openui` fence is a possible compatibility adapter, not an
   already supported protocol. Advertise it only after both render paths work.
4. In the Console, use the React runtime with the approved library and load its
   assets lazily. Apply the existing untrusted Markdown URL/image rules inside
   visual content too. Do not expose the unrestricted stock component library
   with remote image or action capabilities by default.
5. In Zeron, build and package an offline browser renderer from the same
   library. Separate trusted renderer code from model-authored data. Pass data
   through a bounded, escaped bridge into an opaque-origin child; preserve
   network, navigation, storage, and host-access restrictions. Measure asset
   size and memory before choosing a separate host document limit. Leave the
   model source limit bounded. Do not enable CDN access or expand the generic
   HTML sandbox merely to load OpenUI.
6. For durable run/workspace visuals, extend the existing Surface contract
   through an explicit versioned payload and validation path. Do not insert an
   unknown node into v0 or equate a permissive OpenUI parse with host admission.
   Preserve provenance, tenant checks, quotas, expected revisions, idempotency,
   and recovery described in [Company Surface Runtime](../company-os/COMPANY_SURFACE_RUNTIME.md).

Transient streaming previews are disposable agent content. Only completed,
validated content may become an accepted durable Surface revision. Check parser
errors and unresolved references on completion: upstream documents that the
parser can render partial output despite validation errors. Show an explicit
fallback for unsupported components, malformed/oversized content, or runtime
failure, while preserving the readable answer and source.

## Interaction boundary

First delivery is read-only. Later forms emit typed user input through the
existing Surface/AgentChat seam with revision and idempotency checks. Bind
record references using independent company-scoped server readback. Model
labels, buttons, and action callbacks cannot approve requests, run commands,
invoke privileged tools, or manufacture a receipt. Trusted approval controls
stay in host chrome. Show the accepted revision and provenance outside the
generated view so the visual cannot impersonate verification.

## Delivery and acceptance

| Slice | Required evidence before claiming completion |
| --- | --- |
| Shared library | Pinned dependencies; real parser fixtures for table, card, and chart; schema-derived prompt; bounded input and explicit error handling. |
| Console chat | Real streamed reply in the workspace; prose and citation preservation; malformed content fallback; blocked remote images/links; keyboard and narrow-window checks. |
| Zeron chat | The same fixtures in the native app; offline startup; theme and height behavior; denied network/navigation/host access; measured bundle size; renderer failure fallback. |
| Durable visuals | Accepted content reopens after runtime and client restart; tenant denial; stale-revision conflict; replay consistency; unsupported-version fallback in both clients. |
| Forms and actions | User input delivered once; stale input rejected; existing policy/approval/receipt path demonstrated; generated approval impersonation cannot execute an effect. |

Capability-gate the integration until the Console and Zeron slices pass. Route
visual instructions only to clients advertising the matching library version.
For CLI and other clients without a visual renderer, return text and tables or
an authorized artifact link. Keep existing native charts and Mermaid available
while the OpenUI rollout is verified. Roll back exposure by disabling the
capability and retain accepted documents and their fallback text.

Delivered v1 uses a pinned isolated OpenUI runtime and shared schema-derived
prompt with Stack, Row, Text, Card, Metric, Table, and bar/line Chart components.
Console streams `openui` fences alongside Markdown and notebook citations;
Zeron renders settled fences through its sandboxed native WebView. Packaged
renderer assets carry license notices and avoid a Console React upgrade.

Verification: seven shared-library behavior tests, Console Markdown/security
tests, Console and native-document Chrome fixture tests, isolated production
Rust document tests, Console typecheck, and scoped UI lint. Native fixtures
exercise source escaping, host access denial, and blocked network calls.
The full desktop check initially reported missing Surface RPC constants despite
their declarations being present. Refreshing the RPC source timestamp forced
stale metadata to recompile. On 2026-10-08,
`RUSTC_WRAPPER= cargo check -p zeron-rpc -p zeron-ui -p zeron-engine --offline`
passed with existing warnings. No running desktop smoke or live model reply is
claimed. This read-only evidence predates the Console v2 extension described
above. Authenticated end-to-end live runtime restart/replay, governed agent
effect verification remain outstanding. Native interactive controls now use a compiled host, engine credential bridge, durable Surface drafts, and governed thread resumption; the integrated desktop check and running desktop smoke must be recorded separately.

Native v2 integration now includes streamed server compilation, tenant-grounded records, stable opaque sandbox hosts, saved run-surface forms, actor draft restoration, conflict/retry handling, and governed AgentChat obtain with visible reply. Agent authoring uses `company_os_openui` compile/read/publish and remains subject to confirmation and bound approvals.

Verified in this session: shared OpenUI 21 tests; Console Markdown/security 16 tests; host/storage 11 tests; MCP public contract 7 tests; native document 3 Rust tests; the actual native compiled document in Chrome (draft restoration, edit preservation, queued form events, no network requests); native Rust 1.97 UI check and Rust 2024 formatting. Regression tests caught and fixed host bridge insertion inside encoded child JSON and the form authority bypass. Native app interaction, live provider effects, production migration, and installed-app release are not claimed. Accepted queue state is durable; native pending retry identity is memory-only and does not automatically resume after app restart.

Final root runtime integration gate passed: `RUSTC_WRAPPER= bash scripts/cargo-reliable.sh check --lib`. Root scoped hooks passed merge/case/large-file/JSON/shellcheck/secrets/rustfmt/Console lint; YAML/TOML/Python checks skipped because no applicable scoped files. Native Rust 2024 formatting passed separately: the existing staged-file wrapper misdetects inherited `edition.workspace` as 2021 and rejects valid native let chains; recorded a secret-free papercut without changing hook policy. Final drift guard passed TypeScript safety (780 files, 11 strict configurations) with existing unrelated generated-file/onboarding warnings. Shared-tree doctor reported zero fatal issues and one untracked migration warning; no shared database migration was applied.

Final native engine RPC tests rebuilt restored production bytes and passed 3/3 (authenticated company-scoped compile, company override refusal, conflict/retry identity). Combined focused suites above cover 62 passing tests. The separate native guard red-proof rebuild timed out after 300 seconds before tests ran; this is not red evidence. Production source was restored exactly, no compiler remained orphaned, and final green tests passed. The queued-state timing regression was demonstrated red against the old native document (`Saved` replaced `Edited`), then green against the fixed actual document. Final native check after that fix passed.
