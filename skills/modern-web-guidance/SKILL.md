---
name: modern-web-guidance
description: >-
  Search Google Chrome's current, Baseline-aware guidance before implementing or
  modernizing HTML, CSS, client-side JavaScript, accessibility, performance,
  WebMCP, or browser-facing UI. Use before web implementation and again when
  reviewing browser evidence; do not use for backend-only, CI, or generic script work.
license: Apache-2.0
compatibility: Node.js LTS; modern-web-guidance CLI 0.0.188; Company OS skill catalog.
metadata:
  category: web-development
  source: "GoogleChrome/modern-web-guidance@0.0.188"
  upstream: "https://github.com/GoogleChrome/modern-web-guidance"
  guidance-license: "CC-BY-4.0"
  tags: "modern-web,baseline,html,css,javascript,accessibility,performance,webmcp"
---

# Modern Web Guidance

Use the official, locally searched Chrome guidance as the reasoning layer for
browser-facing work. Pair it with the `chrome_devtools` Company OS connector
when live browser evidence is required.

## Workflow

1. Search before editing with an action-oriented description of the desired
   user experience:

   ```bash
   DISABLE_TELEMETRY=1 npx -y modern-web-guidance@0.0.188 search "<query>" --skill-version 2026_09_04-7de96777
   ```

2. If the matches are weak or empty, inspect the available guide IDs:

   ```bash
   DISABLE_TELEMETRY=1 npx -y modern-web-guidance@0.0.188 list
   ```

3. Retrieve only the relevant guides; comma-separate multiple IDs:

   ```bash
   DISABLE_TELEMETRY=1 npx -y modern-web-guidance@0.0.188 retrieve "<guide-id>"
   ```

4. Apply the guidance to the repository's framework and browser-support policy.
   Do not add unrelated modern features merely because a guide mentions them.

5. Verify the result in a real browser when behavior, rendering, accessibility,
   or performance is material. Capture the relevant DOM/accessibility state,
   console or network evidence, performance/Lighthouse result, and screenshot.

6. Cross-check the final implementation against the retrieved fallbacks and
   compatibility constraints before reporting completion.

## Browser support

- Treat Baseline Widely Available features as usable without a fallback unless
  this repository defines a stricter support policy.
- For anything not Widely Available, follow the guide's feature detection and
  fallback advice. Prefer progressive enhancement and small, specific fallbacks
  over large polyfills.
- Preserve the product's accessibility, reduced-motion, security, and
  performance requirements even when the newest platform API is unavailable.

## Company OS boundary

- The CLI's search and retrieval are guidance reads, not proof that a page works.
- Chrome DevTools MCP can inspect and modify everything in its browser instance.
  Use the isolated Company OS profile and do not place personal accounts,
  connector secrets, or unrelated private browsing data in it.
- Keep upstream usage telemetry disabled. The repo-pinned MCP connector also
  disables CrUX URL lookup and redacts sensitive network headers by default.
- Discovered Chrome tools remain unvetted until promoted for the company. A
  browser receipt does not authorize company-data writes or prove an external
  business outcome.

## Provenance

Adapted for Company OS from Google Chrome's Modern Web Guidance skill at
`GoogleChrome/modern-web-guidance`, version `0.0.188`. Upstream code is
Apache-2.0; guide content is CC-BY-4.0.

