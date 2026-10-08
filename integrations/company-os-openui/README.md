# Company OS OpenUI

Read-only OpenUI visuals shared by Console chat and native Zeron. The runtime
uses the real `@openuidev/react-lang` parser and renderer with a Company OS
component library. It runs offline in an opaque-origin sandbox; no tool provider,
action callbacks, external resources, or privileged host controls are exposed.

Supported v1 components: `Stack`, `Row`, `Text`, `Card`, `Metric`, `Table`, and
`Chart` (bar/line). Charts include accessible descriptions and expandable data
tables. Content bounds cover source bytes, component count/depth, text, table
dimensions, and finite chart values. Completed malformed visuals show a source
fallback; partial streamed text can render before completion in Console.
Zeron opens settled fences through its existing native WebView.

## Build

```sh
npm ci --prefix integrations/company-os-openui
npm --prefix integrations/company-os-openui run build
node integrations/company-os-openui/build.mjs --check
```

The pinned lockfile keeps this package independent of Console's React version.
`build.mjs` generates the runtime, schema-derived prompt, and full third-party
license notices. It copies the runtime to Console's static assets and embeds
the prompt as a TypeScript export. Native publication is explicit and independent of Console builds:

```sh
node integrations/company-os-openui/build.mjs --desktop
node integrations/company-os-openui/build.mjs --desktop --check
```

`--desktop` publishes or checks only native runtime/prompt assets and fails
if the desktop checkout is missing. Default build/check commands touch only
root and Console outputs; the presence of a desktop checkout grants no write
authority.

The runtime bundles are ignored build artifacts. Normal Console build and dev
entrypoints install the exact integration lockfile, lint authored library code,
and regenerate them before Next starts. Generated prompt and license notices
remain checked in and reproducibly verified. Standalone packaging rejects
missing or stale runtime assets and copies the generated runtime into public.
Native assets live in the desktop repository and require its own release checks.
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
as source and omit the OpenUI schema prompt. The read-only v1 path is enabled by
default. Forms, governed user actions, new Surface schema nodes, and shared
durable visual revisions remain future work.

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
