---
name: web-clone
license: MIT
description: Source-first website cloning and reconstruction workflow. Use when the user asks to clone, reproduce, mirror, reverse-engineer, or adapt a website or web effect, including requests like "clone this site", "reproduce this webpage", "复刻网站", "仿站", "抄个站", "把这个站搬下来改成我的", "reverse-engineer this WebGL/Canvas/Three.js effect", or "make a local/offline copy". Provides a decision tree for static sites, React/Vue/Next content sites, multi-page sites, SPA/API-backed sites, and WebGL/Canvas-heavy interactive sites, with browser probes, route crawling, asset harvest, visual comparison, and source-evidence discipline.
---

# Web Clone

Use this skill to turn "clone this website" into a repeatable, evidence-first workflow. The core rule is simple: get real source or real runtime evidence before writing clone code. AI-written analysis can help frame questions, but executable code from a secondary analysis must be treated as a guess until verified against source, sourcemaps, captured runtime behavior, or browser evidence.

## Default Setup

Work in the current workspace unless the user specifies another location.

```bash
if [ -f "$PWD/skills/web-clone/SKILL.md" ]; then
  SKILL_DIR="$PWD/skills/web-clone"
else
  SKILL_DIR="${CODEX_HOME:-$HOME/.codex}/skills/web-clone"
fi
WEB_CLONE_ROOT="${HSM_WEB_CLONE_ROOT:-$PWD/website-clones}"
```

Initialize a clone project:

```bash
node "$SKILL_DIR/scripts/init-clone.mjs" <site-slug> --url <original-url> --root "$WEB_CLONE_ROOT"
```

The initializer creates `<root>/<site-slug>-clone/`, `NOTES.md`, and `RECON/screenshots/`. Keep raw source, screenshots, route maps, network captures, and comparison reports under that project so the audit trail stays together.

If Playwright scripts fail with "Playwright not found", install Playwright in the clone project (`npm install -D playwright`) or set `PLAYWRIGHT_MODULE_PATH` to an installed Playwright package.

## Source-First Rules

1. Search for real source before scraping or rebuilding. Look for GitHub repos by product name, URL slug, deployment host, author, package name, and visible asset names.
2. Check license before copying or redeploying. MIT/Apache/BSD/Unlicense are usually workable with attribution; no license means all rights reserved by default.
3. Treat AI analyses and blog posts as conceptual hints, not source. Do not copy executable code from them unless each behavior is verified.
4. Preserve an evidence trail. In `NOTES.md` and `TEARDOWN.md`, label conclusions as `SOURCE`, `SOURCEMAP`, `RUNTIME`, `FRAME`, `PARTIAL`, or `GUESS`.
5. Verify in a real browser before claiming success: run the clone locally, capture console errors, take screenshots at desktop/tablet/mobile widths, and compare against the original.

## Workflow

### 1. Find Source

Search GitHub first. For public GitHub Pages, Vercel, Netlify, and `github.io` sites, the URL slug often points to the repo or author. If source exists and the license permits the intended use, clone the repo, preserve a clean baseline, then proceed to cleanup, verification, and content replacement.

For single-file pages, also check raw `index.html` and deployed JS/CSS bundles. For bundled frontends, check sourcemaps before reconstructing behavior manually.

### 2. Recon The Live Site

If source is not available or is incomplete, capture browser evidence:

```bash
PROJECT="$WEB_CLONE_ROOT/<site-slug>-clone"
node "$SKILL_DIR/scripts/recon-site.mjs" --url <original-url> --out "$PROJECT/RECON" --label original
node "$SKILL_DIR/scripts/asset-harvest.mjs" --recon "$PROJECT/RECON/original-recon.json" --out "$PROJECT/assets/original" --manifest "$PROJECT/RECON/asset-manifest.json"
node "$SKILL_DIR/scripts/network-capture.mjs" --url <original-url> --out "$PROJECT/RECON/network" --label original
node "$SKILL_DIR/scripts/route-crawl.mjs" --url <original-url> --out "$PROJECT/RECON/routes" --label original --max-pages 25 --max-depth 2
node "$SKILL_DIR/scripts/interaction-probe.mjs" --url <original-url> --out "$PROJECT/RECON/interactions" --label original
node "$SKILL_DIR/scripts/sourcemap-hunt.mjs" --recon "$PROJECT/RECON/original-recon.json" --out "$PROJECT/RECON/sourcemaps"
```

Use the captures to identify framework, resource graph, routes, typography, colors, scroll height, canvas/WebGL presence, network APIs, hover/click/scroll states, and responsive breakpoints.

### 3. Choose The Clone Path

Use the evidence to pick a path:

| Evidence | Path |
|---|---|
| Static HTML/CSS and no app framework | Mirror or copy source, remove tracking, rewrite content |
| React/Vue/Next content site | Rebuild in the existing project stack or a simple Vite/Next template, then transplant structure and assets |
| SPA/SaaS/data-driven page | Capture network fixtures and replace APIs with local JSON or a mock server |
| Multi-page marketing/product site | Route-crawl first, define page templates, then clone one representative of each route type |
| Complex interaction site | Probe interaction states before implementing; reproduce hover/click/scroll/canvas-drag behavior, not only the hero screenshot |
| WebGL/Canvas/Three.js-heavy site | Reverse-engineer real source/sourcemaps/runtime frames; use `SOURCE/PARTIAL/GUESS` evidence grading and build a baseline replay before polishing |
| Static-built site with heavy assets | Consider `mirror-site.mjs` for a deployed-bundle mirror; read `references/static-mirror.md` first |

For pre-work complexity scoring and scope promises, read `references/assessment.md`.

### 4. Implement

Keep the original artifacts intact. Build the clone in the project folder, remove analytics/pixels/heatmaps precisely, and write the implementation notes as you go.

For visual remix or rebrand work, generate design DNA after recon:

```bash
node "$SKILL_DIR/scripts/dna-scaffold.mjs" --recon "$PROJECT/RECON/original-recon.json" --out "$PROJECT/RECON/design-dna.json" --name "<site-name>"
```

Read `references/design-dna.md` before relying on the DNA file. Do not use design DNA for a strict source-faithful clone; source is the authority there.

### 5. Verify And Compare

Run the clone locally, then capture clone evidence:

```bash
node "$SKILL_DIR/scripts/recon-site.mjs" --url http://127.0.0.1:<port>/ --out "$PROJECT/RECON" --label clone
node "$SKILL_DIR/scripts/route-crawl.mjs" --url http://127.0.0.1:<port>/ --out "$PROJECT/RECON/routes-clone" --label clone --max-pages 25 --max-depth 2
node "$SKILL_DIR/scripts/interaction-probe.mjs" --url http://127.0.0.1:<port>/ --out "$PROJECT/RECON/interactions-clone" --label clone
node "$SKILL_DIR/scripts/visual-diff.mjs" --original "$PROJECT/RECON/screenshots/original-1440.png" --clone "$PROJECT/RECON/screenshots/clone-1440.png" --out "$PROJECT/RECON/visual-diff-1440.json" --diff "$PROJECT/RECON/screenshots/visual-diff-1440.png"
node "$SKILL_DIR/scripts/compare-recon.mjs" --original "$PROJECT/RECON/original-recon.json" --clone "$PROJECT/RECON/clone-recon.json" --visual-diff "$PROJECT/RECON/visual-diff-1440.json" --original-routes "$PROJECT/RECON/routes/original-route-map.json" --clone-routes "$PROJECT/RECON/routes-clone/clone-route-map.json" --original-interactions "$PROJECT/RECON/interactions/original-interactions.json" --clone-interactions "$PROJECT/RECON/interactions-clone/clone-interactions.json" --out "$PROJECT/CLONE_REPORT.md"
node "$SKILL_DIR/scripts/audit-clone.mjs" --project "$PROJECT" --brand --out "$PROJECT/CLONE_AUDIT.md"
```

Record honest gaps. If browser automation cannot trigger a trusted drag, autoplay, payment flow, auth-gated route, or hardware-dependent interaction, say so and preserve the evidence you do have.

## Company OS delivery boundary

When this skill is selected by a Company OS task, the task ledger and its
workspace attachment path are the authority for delivery. Keep the clone and
all recon evidence under the task-scoped `website-clones/<site-slug>-clone/`
path (or the explicit path already attached to the task); do not create a
second task, hidden artifact store, or untracked project root.

Treat cloning as human-gated work whenever it copies third-party source or
assets, captures a live site, or could become customer-visible. Before copying
or redeploying anything, record the source URL, source/repository, license or
permission status, and the intended replacement map in `NOTES.md`. Strip
analytics, pixels, heatmaps, credentials, and other trackers precisely. Never
publish, deploy, contact the source site, or make external changes without an
explicit human gate; a local clone and its evidence are the default outcome.

Company OS completion means leaving the evidence trail and a runnable local
project in the task workspace, then reporting the exact run command, browser
verification performed, visual/route/interaction gaps, and any rights or
publication review still required. Use `SOURCE`, `SOURCEMAP`, `RUNTIME`,
`FRAME`, `PARTIAL`, and `GUESS` evidence labels consistently.

## Reference Files

Read these only when needed:

- `references/assessment.md`: complexity levels, clone modes, and scoring.
- `references/deliverables.md`: `NOTES.md`, `TEARDOWN.md`, `CLONE_REPORT.md`, and audit templates.
- `references/reverse-engineering.md`: WebGL/Canvas/Three.js source dissection checklist.
- `references/effect-extraction.md`: runtime/frame-capture evidence discipline and baseline-first replay gate.
- `references/static-mirror.md`: 1:1 mirror path for static-built sites and deployed bundles.
- `references/design-dna.md`: design identity schema for visual clone and rebrand modes.
- `references/complex-playbooks.md`: playbooks for especially complex interactive sites.
- `references/marbles-case.md`: example of real architecture vs hallucinated AI analysis.

## Deliverables

At minimum, leave the clone project with:

- `NOTES.md` containing source info, license, stack, scope, replacement map, run command, verification, and scores.
- `RECON/` evidence: screenshots, recon JSON, route map, network/interactions when relevant.
- `TEARDOWN.md` for complex interactive or WebGL/Canvas-heavy sites, with source line references where possible.
- `CLONE_REPORT.md` and `CLONE_AUDIT.md` when reporting quality or preparing to publish.

Before public deployment, remove source-site branding the user does not own, strip trackers, verify asset rights, and preserve required attribution.
