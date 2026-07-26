# Company Console dependency audit

Date: 2026-07-25

Scope: `web/company-console/package.json` runtime dependencies only. This is a
separate product-surface audit; it is not evidence about the Rust canonical
runtime dependency graph.

## Method

The baseline manifest contained exactly 50 runtime dependencies. The audit:

1. searched application, `ui/`, scripts, styles, and configuration for static,
   dynamic, type-only, CSS, and configuration references while excluding
   `node_modules`, `.next`, the manifest, and the lockfile;
2. inspected `tsconfig.json` includes and the installed packages' declaration
   metadata;
3. used `npm explain` to distinguish direct root declarations from transitive
   dependencies; and
4. changed one declaration at a time, requiring `npm ls --depth=0 --omit=dev`,
   TypeScript, the complete Console test command, and the production build
   before continuing.

Static absence was treated as a candidate signal, not proof by itself.

## Disposition

| Package | Decision | Evidence |
| --- | --- | --- |
| `@radix-ui/react-toggle` | Removed | Direct root install; no source, dynamic-import, style, config, or test reference. |
| `recharts` | Removed | Direct root install; no source, dynamic-import, style, config, or test reference. |
| `@types/react-grid-layout` | Removed | `ui/src/pages/Dashboard.tsx` is compiled and still uses `react-grid-layout`, but installed `react-grid-layout` 2.2.3 owns declarations for all exported entry points. The DefinitelyTyped package targets the historical 1.x API. |
| `@types/d3` | Moved to `devDependencies` | `app/components/workspace/BeadsD3Graph.tsx` imports `d3`; `d3` 7.9.0 ships no declarations, so the type package is required for builds but not at runtime. |

All other baseline runtime dependencies had an explicit application, dynamic,
style, or configuration reference and were retained. That evidence proves
reachability, not necessity; further removal requires a separate caller or
product-surface migration rather than a manifest-only edit.

Result: 50 runtime declarations became 46 runtime declarations plus one
required build-time type declaration. No Console feature was intentionally
removed.

## Verification

Each of the four changes above independently passed:

- `npm --prefix web/company-console ls --depth=0 --omit=dev`
- `web/company-console/node_modules/.bin/tsc --noEmit --project web/company-console/tsconfig.json`
- `npm --prefix web/company-console test`
- `npm --prefix web/company-console run build`

The commands were rerun after every individual manifest change, not only after
the combined result.

## Separate security finding

`npm --prefix web/company-console audit --omit=dev` is not green. It reports
three high-severity dependency chains rooted in Next.js, PostCSS, and Sharp,
with published advisories for request handling, source-map path traversal, and
libvips. No automatic or forced upgrade was applied in this unused-dependency
slice; framework and transitive security upgrades require their own diff and
runtime verification.
