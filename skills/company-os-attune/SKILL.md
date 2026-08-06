---
name: company-os-attune
description: >-
  Author and apply Attune attunements — managed CSS + JS injected at runtime into a local Electron
  renderer (Claude Desktop, Codex, Cursor, or this repo's company console) over a loopback CDP port,
  to surface Company OS work inside the app the operator is already using. Use when asked to restyle
  or extend a desktop app's UI, build a Kanban / multi-chat / model-switcher surface on top of one,
  inject CSS or JS into Electron, attach over --remote-debugging-port, or inspect an app.asar to
  reuse its components. Enforces loopback-only CDP, a read-only credential-holding bridge, and
  runtime-only customisation (never repack a signed bundle).
---

# Company OS Attune (attunement authoring)

Load this when the operator wants a host desktop app to show Company OS state, or wants an
existing Electron UI restyled or extended without forking it.

The sidecar lives at `services/company-os-attune`. Read its
[README](../../services/company-os-attune/README.md) for the architecture diagram, and
[references/ATTUNEMENT_API.md](references/ATTUNEMENT_API.md) for the full page-side API and the
bridge query list.

## The three hard rules

| Rule | Why |
| --- | --- |
| CDP stays on loopback | The DevTools endpoint is **unauthenticated**. Anything reachable on it can drive the renderer and read its memory. `assertLoopback` enforces this. |
| Never repack `app.asar` | Repacking breaks code signing, ASAR integrity checks and auto-update, and redistributing a patched bundle violates the app's licence. Extraction is inspection-only, to a scratch copy. |
| The renderer never holds a credential | Injected code runs inside a third-party app. The sidecar holds the token and answers a fixed allowlist of **read** queries. Mutations go through the governed MCP surface. |

## Default workflow

### 1. Preflight

```bash
cd services/company-os-attune
node --import tsx/esm src/index.ts hosts             # is the app installed, which port
node --import tsx/esm src/index.ts doctor --host claude
```

`doctor` tells you three separable things: whether the host binary exists, whether a CDP endpoint
is live, and whether Company OS answers with the configured bearer. Fix them in that order — a
missing bearer produces an attunement that mounts and then shows a read error, which is easy to
misread as an injection failure.

### 2. Attach

The host must be **fully quit** before `--launch`: Electron reads `--remote-debugging-port` at
startup, so `open -a` against a running instance silently gives you no endpoint.

```bash
node --import tsx/esm src/index.ts run --host claude --attunement company-os-kanban --launch
```

Already running in debug mode? Drop `--launch` and pass `--port`.

### 3. Author

An attunement is a directory under `attunements/` holding `attunement.json`, plus the CSS and JS
it names. Copy `company-os-kanban` as the starting point.

```json
{
  "name": "my-attunement",
  "description": "one line, shown by `list`",
  "match": { "titleIncludes": ["Claude"] },
  "styles": ["style.css"],
  "scripts": ["main.js"],
  "bypassCsp": true
}
```

An empty `match` attaches to every page target; narrow it with `urlIncludes` / `titleIncludes`
when the host has more than one window.

Save any of those files and the sidecar re-applies immediately — dispose the old instance, then
mount the new one. Iterate on CSS with the app open; do not restart the sidecar for a style edit.

### 4. Verify with evidence

| Claim | How to show it |
| --- | --- |
| It mounts | `document.querySelector('[data-attune-root="<name>"]')` is non-null |
| The CSS **applies** | assert a *computed* style (`getComputedStyle(...).position === 'fixed'`), never the presence of a `<style>` element |
| Data arrives | count the rendered cards, and confirm the sidecar logged the API call |
| It detaches clean | after Ctrl-C, both the root and the stylesheet are gone |

`node --import tsx/esm scripts/inject-proof.mjs` runs all of these against a real headless
Chromium with a CSP'd page. Extend it when you add an attunement; it is the only check that
exercises the whole path.

## The CSP trap (read before debugging "my CSS does nothing")

Packaged Electron apps ship a Content-Security-Policy. Under `style-src 'self'`:

- An injected `<style>` element is created and populated but **never applied**. It looks correct
  in DevTools. This is the single most confusing failure mode in this codebase's history with
  CDP injection.
- `Page.setBypassCSP` does **not** lift CSP on an already-committed document — only from the next
  navigation. Attaching to a loaded window cannot rescue it without reloading the host app.

The runtime therefore injects styles as a constructable `CSSStyleSheet` through
`document.adoptedStyleSheets`, which is CSSOM rather than inline content. Do not "fix" a styling
problem by going back to a `<style>` tag.

Script injection is unaffected — `Runtime.evaluate` is debugger-level and bypasses page CSP.

## Reusing the host app's own components

Rebuilding a chat surface (streaming, approvals, tool calls) is a losing trade. To mount the
app's real components instead:

```bash
node scripts/inspect-asar.mjs --app /Applications/Claude.app --search "conversation"
```

This extracts a copy to a scratch directory. Renderer bundles are typically under `.vite/renderer/`
or `assets/`; the main/preload processes under `.vite/build/`. The code is minified, so search for
things minification preserves: user-visible strings, `data-*` attributes, ARIA labels, prop names
like `threadId` / `conversationId`. Single-letter identifiers are not stable and neither are
generated class names.

Then, from injected JS, walk the React fiber from a known DOM node
(`element[Object.keys(element).find(k => k.startsWith('__reactFiber$'))]`) to reach the component
and its props, and mount additional instances with different ids.

Two caveats worth stating to the operator up front: bundle structure changes with **every** host
release, so anything built this way needs re-checking after an update; and this is personal
runtime customisation on their own machine — it is not a distributable modification.

## Governance boundary

The bridge is read-only by construction (`src/bridge.ts`), and every query is a fixed path
template under `/api/company/`. When a request needs a mutation — approve a task, record a
decision, dispatch a run — do **not** add a write query. Route it through the Company OS MCP
tools so it inherits the operating contract (govern → simulate → authorize → execute → verify →
record). An injected panel is a viewport, not an authority.

If the operator asks for in-panel approvals, say plainly that the panel can surface what needs a
decision and deep-link to it, and that the decision itself is taken through the governed surface.

## Invocation

`/company-os-attune`

Agent: load when the request involves injecting CSS/JS into a desktop app, CDP/`--remote-debugging-port`
attachment, `app.asar` inspection, or putting Company OS state inside Claude/Codex/Cursor.
