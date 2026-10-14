# Company OS OpenUI

OpenUI visuals and local interactive answers shared by Console chat and native Zeron. The runtime
uses the real `@openuidev/react-lang` parser and renderer with a Company OS
component library. It runs offline in an opaque-origin sandbox; no tool provider, external resources, or privileged tool controls are exposed.
Console v2 adds bounded form callbacks through the authenticated host.

Supported v1 components: `Stack`, `Row`, `Text`, `Card`, `Metric`, `Table`, and
`Chart` (bar/line), plus `PricingCalculator` for local seat estimates. Charts include accessible descriptions and expandable data
tables. Content bounds cover source bytes, component count/depth, text, table
dimensions, and finite chart values. Completed malformed visuals show a source
fallback; partial streamed text can render before completion in Console.
Zeron compiles streamed fences through the authenticated Company OS endpoint and renders the returned data in its native WebView.

## Build

```sh
npm ci --prefix integrations/company-os-openui
npm --prefix integrations/company-os-openui run build
node integrations/company-os-openui/build.mjs --check
```

The pinned lockfile keeps this package independent of Console's React version.
`build.mjs` generates the runtime, schema-derived prompt, and full third-party
license notices. It copies the runtime to Console's static assets and embeds
the Console prompt as a TypeScript export. `native-prompt.txt` advertises the same compiled catalog, including forms and grounded records. With explicit `--desktop` opt-in, it copies
the runtime/prompt into the native crates' assets. Generated outputs are retained
so normal Console and native builds do not require installing this package. The server compiler is bundled as trusted code into the Rust runtime.
Regenerate from source rather than editing an output. Keep both native asset
files with the corresponding fork changes when publishing that repository.

## Reply format

Use ordinary Markdown prose and an `openui` fence for the visual:

````markdown
Here is the comparison, using illustrative data.

```openui
root = Stack([Card("Comparison", [Table(["Option", "Cost"], [["A", "$20"], ["B", "$30"]])])])
```
````

Operator chat receives instructions generated from this library except in the
existing thin prompt mode. Zeron appends the same instructions for visualization
requests. Stored transcript text keeps the visual source so existing history
readback can reconstruct it. This integration does not introduce a separate
history store or claim that live restart persistence was verified.

Set `NEXT_PUBLIC_COMPANY_OPENUI=0` at Console build time to disable both rendering
and operator prompt guidance. Set `HSM_COMPANY_OPENUI=0` for Zeron to keep fences
as source and omit the OpenUI schema prompt. The catalog v1 path is enabled by
default. General forms and actor-owned drafts are available in Console interactive
Surfaces as described below; shared visual collaboration remains governed by
the existing Surface revision contract.

## Verify

```sh
npm --prefix integrations/company-os-openui test
cd web/company-console
node --disable-warning=ExperimentalWarning --experimental-strip-types --import ./scripts/register-tsx.mjs --test scripts/openui-markdown.test.mjs scripts/untrusted-markdown-rendered.test.mjs
PLAYWRIGHT_CHROMIUM_CHANNEL=chrome node --test scripts/openui-browser.test.mjs
npx tsc --noEmit
```

The browser test serves the actual Console components at `/openui-fixture` with
controlled input. It tests real rendering, streaming, source fallback, narrow
layout, chart data, and sandbox isolation. It does not call a model or live
Company OS backend. Omit `PLAYWRIGHT_CHROMIUM_CHANNEL` when Playwright's bundled
Chromium is installed.

From the repository root, verify the exact native document module and feed its
output into the browser test:

```sh
bash external/company-os-desktop/scripts/verify-openui-document.sh integrations/company-os-openui/fixtures/revenue.openui /private/tmp/company-os-openui-native.html
cd web/company-console
PLAYWRIGHT_CHROMIUM_CHANNEL=chrome COMPANY_OS_OPENUI_NATIVE_DOCUMENT=/private/tmp/company-os-openui-native.html node --test scripts/openui-browser.test.mjs
```

The isolated Rust script uses the production document module with a theme shim;
it is not a full GPUI build or running desktop proof. The native browser test
is explicitly skipped when no document path is supplied. The fixture includes
script terminators as inert text to verify escaping.

Native compilation passed on 2026-10-08 with
`RUSTC_WRAPPER= cargo check -p zeron-rpc -p zeron-ui -p zeron-engine --offline`
in the desktop fork. Existing compiler warnings remain. An attended desktop
smoke after building the app is still pending.

An earlier check reported missing `READ_COMPANY_RUN_SURFACES` and
`ACTIVATE_COMPANY_SURFACE_WORKSPACE_REQUEST` constants even though both
declarations were present. Cargo reused stale RPC metadata from the shared
repository target directory. Refreshing only `crates/rpc/src/lib.rs` with
`touch` caused Cargo to recheck RPC and resolved the errors; no shared cache
cleanup or unrelated source replacement was needed.

## Local pricing estimates

```openui
root = Stack([PricingCalculator("Team estimate", 8, 1, 100, 29, "USD", "Illustrative monthly price per seat; excludes tax")])
```

The arguments are title, initial seats, minimum seats, maximum seats, unit price,
currency (USD/CAD/EUR/GBP), and source/billing caption. The native slider updates
the estimate locally, without a model or host action. Seats are whole numbers
from 1 to 100,000; initial seats must be within the supplied bounds. Prices must
be finite and nonnegative. Model-written code, state declarations, queries, and
mutations remain disallowed. Local selection survives compatible renderer
updates but is not persisted across reloads. Prices are supplied data, not
independently verified company records.

## Interactive answers (v3)

The shared catalog also accepts three bounded interactive components. The
[interactive fixture](fixtures/interactive.openui) demonstrates all three in one
answer. Console and Zeron package the same renderer and compile through the
authenticated Company OS path. Adding them moved the library
to `company-os-openui.v3`; compiled v2 documents, such as stored Surfaces,
still validate and render because v3 only adds components.

- `RouteExplorer` shows up to 20 sourced coordinate stops, category filters,
  selected-stop details, and local add/remove controls. Its coordinate diagram
  has no basemap, photos, or external requests. Straight lines are explicitly
  labeled as illustrative connections, not travel directions.
- `FormulaTool` exposes up to eight numeric sliders and eight calculated outputs.
  Formulas are bounded postfix arithmetic tokens such as
  `["@total", "@people", "/"]`; they never execute model-written code. Results
  update locally and show an unavailable state for undefined arithmetic.
- `SpatialExplorer` displays a rotatable, labeled 3D wireframe with yaw, pitch,
  and reset controls. It accepts up to 40 points and 100 valid edges, not
  arbitrary model-generated scripts or asset files.

These interactions remain local to the displayed answer. They do not persist
across reloads or send state to the agent. Use a published `Form` for governed
agent follow-up. The component schemas reject invalid coordinates, references,
and formulas before rendering. A running native desktop session and a live
provider-generated answer still require an attended smoke check; browser
fixtures exercise the actual packaged native document offline.

Zeron now offers the catalog for common planning, comparison, calculation, and
spatial requests even when the person does not explicitly ask for a visual.
The native prompt prefers OpenUI for supported components and retains the
existing isolated `t3-html` path for other custom visuals.

## Pipeline run view (v3)

`Pipeline` draws a run of a pipeline or DAG as one row per step instead of a
free-form graph. Steps are ordered so every edge points down the list; a step's
depth is its longest chain of predecessors, so parallel branches sit on adjacent
rows. Edges are drawn in a left gutter: an edge between adjacent rows is a
straight drop, and an edge that skips rows takes a lane to the left. The gutter
widens with the lane count. Each row shows the step, its optional branch
condition (such as `ok` or `mismatch`), state, progress, a bar on a shared time
axis, and duration.

```openui
root = Stack([Pipeline("nightly_orders", [{id: "pull", label: "Pull orders", state: "ok", startSeconds: 0, durationSeconds: 8}, {id: "load", label: "Load regions", state: "running", detail: "0/3", progress: 0}], [{from: "pull", to: "load"}], "Simulated run; synthetic data")])
```

Admission refuses duplicate step IDs, edges naming an unknown step, self-edges,
and cycles, and bounds steps (60), edges (120), and numbers. The view is
read-only: it has no controls and makes no calls. Like `Chart`, a streamed
`Pipeline` stays pending until its required arguments arrive. It was added
within `company-os-openui.v3`, because the desktop engine accepts exactly v3
documents; a renderer must ship with these components before a compiler emits
them. Layout logic lives in `pipeline-layout.mjs` and is tested in
`test/pipeline.test.mjs`.

`MemoryTree` (also added within v3) draws a conversation's summary-tree memory: one row per
view line with the messages it covers, its tree level, whether it is summarized,
its size, and a summary excerpt, plus the view budget and a coverage strip in
which each line's width is proportional to the messages it covers. The data comes
from the durable chat service's `GET /memory/tree`, whose `openui` field is
generated by `services/companyos-durable/memory-tree-visual.mjs`; the catalog
tells models never to write one from recollection. Admission requires the lines
to tile the log with aligned tree nodes, so a fabricated or garbled tree is
refused. `test/memory-tree.test.mjs` renders a real memory snapshot end to end.

## Figures, checklists, and readable charts (v3)

`Chart` now draws short bar series as labeled rows with printed values and
long or line series over a labeled axis. `Figure` adds richer kinds over one
data shape, `Figure(title, kind, labels, series, caption, reference?, links?,
min?, max?, bands?)`. Optional arguments are positional; pass `null` for any
skipped before one you use.

| kind | use it for | data |
|---|---|---|
| `columns` | one measure across categories | one or more series; optional `reference` line (e.g. average) |
| `lollipop` | a ranked list of values | one series |
| `waterfall` | how changes move a total | values `[start, ...changes]`; labels add the end label |
| `treemap`, `waffle` | parts of a whole | one non-negative series |
| `heatmap` | a grid such as day by week | series are rows, labels are columns |
| `gauge` | one value in a range | one value; `min`, `max`, ascending `bands` |
| `radar` | profiles over 3+ axes | series over the axis labels |
| `bump` | rank changes over rounds | ranks 1..N per round |
| `stacked` | how each item splits 100% | labels are rows, series are segments |
| `sankey` | flows between groups | labels are nodes, `links` are flows |
| `ridgeline` | several distributions | series over shared x labels |
| `rose` | cyclical values such as months | one non-negative series |
| `lines` | series over time | series over labels |
| `area` | how shares shift over time | non-negative series, drawn as 100% |
| `donut` | a whole split into a few parts | one non-negative series |
| `paired` | before and after per item | exactly two series, before then after |
| `diverging` | signed changes around zero | one series |
| `scatter` | two measures per item | exactly two series, x then y; labels name points |
| `change` | ratio vs a baseline across mixed units | two positive series, before then after; log scale |
| `multiples` | several metrics with different units | two or more series, one small chart each |
| `progress` | scores out of a maximum | one series no greater than `max` (default 100) |

```openui
root = Stack([Figure("Turns by change", "waterfall", ["start", "fine", "hmm", "end"], [{name: "turns", values: [132, -35, 9.7]}], "Illustrative data")])
```

Admission rejects data a kind cannot draw honestly: mismatched lengths,
negative shares, invalid ranks, out-of-order gauge bands, sankey links to
missing nodes, a wrong series count for two-series kinds, non-positive
`change` values, and `progress` scores above `max`. Layout math (treemap squarify, waffle apportioning, waterfall
steps, sankey bands, smooth curves) lives in `figure-layout.mjs` and is tested
in `test/figure.test.mjs`. `Checklist(title, groups)` draws grouped tasks with
done, active, and todo states and per-group progress.

## Server-compiled interactive Surfaces (v2)

Console now sends streamed source to authenticated `POST /api/openui`. The server
uses the pinned OpenUI parser and catalog to compile a bounded JSON component
tree with stable path keys and separate resolved bindings. The sandbox renders
that tree using catalog components; it does not evaluate generated JavaScript.
The legacy source entry point remains for compatibility fixtures; the desktop transcript uses compiled documents.

```openui
root = Stack([Form("team", "Plan the team", [{name:"owner",label:"Owner",type:"text",required:true},{name:"seats",label:"Seats",type:"number",initialValue:8,min:1,max:100},{name:"tier",label:"Tier",type:"select",options:["Standard","Premium"]},{name:"confirmed",label:"Ready for agent review",type:"checkbox"}], "Send for agent review")])
```

Forms support text, textarea, number, select, and checkbox fields. Field names
and form IDs are stable identifiers; IDs are limited to 48 characters. Values
are validated independently on the server and bounded to 4096 UTF-8 bytes per
form. Local edits make no model or network calls. Inline chat forms are previews;
submission is enabled only on accepted, run-linked interactive Surfaces.

`GroundedRecord("task:UUID")` and `GroundedRecord("memory:UUID")` bind records
through company-scoped authenticated readback. Only allowlisted text fields
enter the visual; arbitrary endpoints and model-supplied record values are
refused. Grounded records refresh on server compilation/read. These are
record snapshots, not independently verified business facts.

The API operations are:

| Operation | Inputs and behavior |
| --- | --- |
| `compile` | `source`, optional `isStreaming`, optional `companyId`; company session required for bindings. |
| `publish` | `companyId`, `source`, `title`, `runId`, optional `taskId`/`state`, `idempotencyKey`; existing runtime/registered-agent publication admission applies. |
| `read` | `companyId`, `surfaceId`; reconstructs stored source, recompiles bindings, and restores the authenticated actor's draft. |
| `save` | `companyId`, `surfaceId`, `formId`, `values`, `expectedRevision`, `idempotencyKey`; persists through `surface.change`. |
| `submit` | Same as save; queues `surface.submit` into the linked AgentChat thread, then requests existing chat processing. |

Publication stores an inert versioned snapshot in bounded v0 Surface code
nodes plus declared input nodes. It does not add an unknown v0 node type.
Draft state uses migration
`migrations/20261005020000__company_surface_input_state.sql`: company/surface/
actor/node scoped values saved atomically with existing governed change/submit
events. The host's **Save draft** control persists edits explicitly. Reads expose
only the current actor's saved input. Other actors still share the document's
revision, so concurrent changes produce explicit conflicts. On a confirmed
conflict, Console refreshes the revision and keeps local edits; review the
updated view before retrying. Ambiguous failures retain the original operation
key so retries cannot enqueue a duplicate.

Submission checks the stored form declaration, types, bounds, tenant, revision,
and idempotency. The existing Surface queue records the event and receipt;
consequential agent effects continue through Company OS policy and approvals.
A generated submit button cannot approve an action or call a tool directly.
Retries preserve the original idempotency key/revision; queue delivery remains
idempotent if chat resume fails after the event succeeds.

Interactive run views remain behind `NEXT_PUBLIC_COMPANY_SURFACES=1`. Apply the
migration through the normal deployment workflow before enabling them. No shared
or production database migration is applied by the implementation tests. Native interactive submission and draft readback use the engine `CompanyOpenUI` RPC and the authenticated Rust `/companies/:company_id/openui` endpoint. Credentials and the selected company stay in the engine. Saved run surfaces hydrate actor drafts; transcript previews remain local until published as an admitted Surface. Submit resumes the admitted thread through `ObtainCompanyChat`. The runtime compiler requires Node.js 18 or newer; absence produces an explicit unavailable response. Generic Surface event calls also validate stored form definitions before state or queue mutation.

Verification commands:

```sh
npm --prefix web/company-console run test:openui
cd web/company-console
node --disable-warning=ExperimentalWarning --experimental-strip-types --import ./scripts/register-tsconfig-paths.mjs --test scripts/openui-server.test.mjs scripts/openui-surface-storage.test.mjs
PLAYWRIGHT_CHROMIUM_CHANNEL=chrome npm run test:openui:browser
cd ../..
bash scripts/company-os-openui-input-state-e2e.sh
RUSTC_WRAPPER= bash scripts/cargo-reliable.sh check --lib
```

The browser fixture uses the real compiler, catalog, renderer and Console host;
its durable API is mocked. The isolated PostgreSQL harness tests the real
migrations, signed tenant RLS, input bounds, actor-filtered queries and database
restart persistence. It does not prove authenticated HTTP endpoints or a live
agent's policy/approval/receipt outcome end-to-end.

Agent authoring uses the MCP `company_os_openui` tool for compile, read, or publish. Publication requires the current live operator-chat run, a stable idempotency key, confirmation, and the existing bound-approval gate. The tool accepts source; the server creates the bounded inert Surface snapshot. Never invent run or binding identities.

Native compiled document/browser verification:

```sh
bash external/company-os-desktop/scripts/verify-openui-document.sh integrations/company-os-openui/fixtures/revenue.openui /private/tmp/company-os-openui-native.html
cd web/company-console
PLAYWRIGHT_CHROMIUM_CHANNEL=chrome COMPANY_OS_OPENUI_COMPILED_DOCUMENT=/private/tmp/company-os-openui-native.html.compiled.html node --test scripts/openui-native-compiled-browser.test.mjs
```

This browser test exercises the actual generated native document and packaged renderer, with compiled fixture data supplied by the trusted test host. It does not establish a running GPUI application or a live provider effect.

Local-main integration preserves the existing package lint step, desktop asset opt-in, and newer world-tool and policy changes. Regenerate web assets with `node integrations/company-os-openui/build.mjs`; publish native assets separately with `node integrations/company-os-openui/build.mjs --desktop`.
