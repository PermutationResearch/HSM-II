# company-os-attune

A sidecar that attaches to a local Electron renderer over the Chrome DevTools Protocol and
injects a **managed attunement** — a stylesheet plus a script — that surfaces Company OS work
inside whatever app you are already looking at (Claude Desktop, Codex, Cursor, or this repo's
own console).

Nothing is repacked. The app keeps running its original signed `app.asar`; the customisation
lives in the renderer for as long as the sidecar is attached and disappears when you detach.

```
  attunement files            sidecar (this package)             host renderer
  ────────────────            ──────────────────────             ─────────────
  style.css      ──watch──▶   apply via CDP            ──────▶   adoptedStyleSheets
  main.js        ──watch──▶   Runtime.evaluate         ──────▶   window.__attune
                              Runtime.addBinding       ◀─────    attune.read("tasks")
  HSM_* env ─▶ bearer token ─▶ Company OS HTTP API  ──▶ answer ─▶ resolved promise
```

## Why the bridge exists

The injected code runs inside a third-party app's renderer. It therefore never holds a
credential. Instead the sidecar installs a CDP binding; the page asks for a named query and the
sidecar decides whether to answer, attaching the bearer (and, where it applies, the principal
token) itself.

`src/bridge.ts` enumerates every answerable query as a fixed path template. The page supplies
values for placeholders, never a path. Two checks keep that true: a parameter that is only dot
characters is rejected, and the resolved URL's pathname is compared against the substituted
template before the request is sent. Both are needed — `encodeURIComponent` leaves `.` alone, so
before this a bare `..` normalized the template's own segments away and reached routes that were
never on the allowlist. **All queries are reads.** Company OS mutations must go through the
governed MCP surface (identify → understand → govern → simulate → authorize → execute → verify →
record), which an injected UI cannot honour on its own.

## What `--launch` costs you

Launching a host with `--remote-debugging-port` opens an **unauthenticated** endpoint. It is
bound to loopback, but loopback is not a trust boundary between processes on the same machine:
any process running as this user can attach and read or script that renderer — conversations,
storage, session material. The port is chosen at random per launch rather than from a fixed
default, but the endpoint stays open for the host app's entire remaining life. Detaching the
sidecar does **not** close it; only quitting the host app does. `overlay` mode has no such cost.

## Usage

From nothing to a board on screen:

```bash
./scripts/start.sh
```

It installs dependencies, builds, compiles the native panel, starts `hsm_console` if Company OS
is not already answering, asks which company to show, and runs. Every step is skipped when
already satisfied, so it is also the normal way to start it day to day. Set `HSM_COMPANY_ID` to
skip the prompt. Needs Node 22+, macOS with the Xcode command line tools for the floating panel
(without them it still serves the page for a browser), and a Company OS to talk to.

### Doing it by hand

```bash
npm install
npm run build            # or use `node --import tsx/esm src/index.ts` during development

# checks Node, the API, your company id, and a real read — and if no company id is set,
# lists the ones this API can serve
node dist/index.js doctor
export HSM_COMPANY_ID=<one of the ids it printed>
```

Then pick a mode.

**Its own floating window** — works over any app, including ones with no Chromium at all. This
is a separate always-on-top panel: it floats *over* whatever you are using rather than attaching
to it.

```bash
node dist/index.js overlay --attunement company-os-kanban
```

**Injected into an Electron host** — the attunement lives inside the app's own window, toggled
with Cmd+Shift+K. Read "What `--launch` costs you" below first; the host must be fully quit,
since Electron reads the debug flag only at startup.

```bash
node dist/index.js run --host claude --attunement company-os-kanban --launch
```

`scripts/attune-claude.sh` does the quit-wait-relaunch dance for Claude Desktop in one step.
Run it from a real terminal, never from inside a Claude session — quitting Claude would kill
the session issuing the command.

`scripts/attune-codex.sh` is a safe launch-only entry point for Codex Desktop. It recognizes
both the historical `Codex.app` bundle and the current `ChatGPT.app` bundle
(`com.openai.codex`). If either app is already running, the script refuses and leaves it
untouched; Electron cannot add its CDP startup flag to an existing process:

```bash
scripts/attune-codex.sh codex-thread-kanban
```

`scripts/codex-kanban-supervisor.sh` is attach-only. It watches the recorded loopback CDP
endpoint and restores a dead sidecar, but it never quits, kills, launches, or relaunches the
host app. A normally launched Codex instance without CDP remains open and unmodified.

`codex-thread-kanban` discovers the app's own thread items, keeps their board status in local
storage, and does not require Company OS. It targets the main workspace renderer explicitly so
auxiliary Codex windows such as the avatar overlay are never selected.

Both modes refuse to open a window when Company OS cannot actually serve a read, and say what
to fix; `--skip-preflight` overrides that. A panel that opens and then shows an error card
cannot tell you whether the attunement or the platform is broken, which is the whole reason
the check exists.

Edit `attunements/company-os-kanban/style.css` and save: the change is re-applied live, with no
reload of the host app. Ctrl-C detaches and removes the injected UI.

To attach to something already running in debug mode, skip `--launch` and pass `--port`.

## Environment

Read from the same variables as `services/company-os-mcp-server`, so an operator who has already
configured the MCP server needs no new setup:

| Variable | Purpose |
| --- | --- |
| `HSM_COMPANY_API_BASE` | Company OS API base (default `http://127.0.0.1:3847`) |
| `HSM_COMPANY_API_BEARER_TOKEN` | Bearer for API reads |
| `HSM_COMPANY_ID` | Default company for queries that take a company id |
| `HSM_COMPANY_PRINCIPAL_TOKEN` | Optional principal credential, scoped as in the MCP client |
| `HSM_ATTUNE_ROOT` | Override the attunements directory |

## The CSP constraint

Packaged Electron apps ship a Content-Security-Policy. Under `style-src 'self'`:

- injecting a `<style>` element **appears to work and does nothing** — the element is created
  and populated, so it looks right in DevTools, but the rules are never applied;
- `Page.setBypassCSP` does **not** lift CSP on an already-committed document, so attaching to a
  loaded window cannot rescue it without reloading the host app.

So styles are injected as a constructable `CSSStyleSheet` via `document.adoptedStyleSheets`,
which is CSSOM rather than inline content and applies under CSP. `scripts/inject-proof.mjs`
asserts the *computed* style, not the presence of an element, precisely because the element
being present proves nothing.

Script injection is unaffected: `Runtime.evaluate` is debugger-level and is not subject to
page CSP.

## Verifying

```bash
npm test                                          # unit: bridge allowlist, manifest, bootstrap
node --import tsx/esm scripts/inject-proof.mjs    # end-to-end against a real Chromium renderer
```

The end-to-end proof stands up a stub Company OS API, launches headless Chrome with a CSP'd
page, and asserts the attunement mounts, the stylesheet takes effect, no credential is reachable
from the renderer, real task data reaches the DOM, a live CSS edit re-applies, and detaching
removes every trace.

## Inspecting a host app (read-only)

```bash
node scripts/inspect-asar.mjs --app /Applications/Claude.app --search "conversation"
```

Extracts a **copy** of `app.asar` to a scratch directory to read the minified renderer bundles,
so an attunement can sit alongside the app's real components instead of guessing. It never
writes back: code signing, ASAR integrity checks and auto-update are unaffected. Bundle layout
changes with every host release, so treat anything you learn there as needing re-checking after
an update — prefer matching on stable, user-visible strings over minified class names.
