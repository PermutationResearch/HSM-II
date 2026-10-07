# HSM-II marketing site (static)

Served locally on **port 4242** (for example `python3 -m http.server 4242` from this directory). Open **http://127.0.0.1:4242/**.

## THE WEBSITE (homepage)

`index.html` is the Company OS homepage, served at `/` locally and on
`www.companyhsm.com`. It is generated: edit `company-os-site/` and run the
renderer. `website-ii.html` is a generated redirect to the homepage so older
links keep working. The previous hand-built page is in git history.

Its source lives in **`company-os-site/`**:

- `company-os-site/content.json` — canonical copy/product contract
- `company-os-site/home.css` + `home.js` — homepage visual and interaction layer
- `company-os-site/pages.css` — light visual layer for the templates, pricing, and download pages (`site.css` is the retired dark theme)
- `company-os-site/render.mjs` — generates `index.html` and the `website-ii.html` redirect
- `company-os-site/verify.mjs` — contract/smoke check

Use:

```bash
node web_interface/company-os-site/render.mjs
node web_interface/company-os-site/render.mjs --check
node web_interface/company-os-site/verify.mjs
```

Deploy (Vercel project `hsm-website`, not git-connected; uploads this folder):

```bash
cd web_interface && vercel deploy --prod --yes
```

## PhysicHeroMaker

`physicheromaker/` is a reusable workbench for creating new THE WEBSITE-style
moving heroes without editing the original hero script.

Open:

```text
http://127.0.0.1:4242/physicheromaker/demo.html
```

Verify:

```bash
node web_interface/physicheromaker/verify.mjs
```

## Documentation under `/docs/`

The VitePress site in **`docs-site/`** can be built with base path **`/docs/`** and copied here so the same origin serves the handbook and reference:

```bash
cd docs-site && npm install && npm run build:web
cd ../web_interface && python3 -m http.server 4242
```

Then open **http://127.0.0.1:4242/docs/** (nav **Documentation** and hero **Read the Docs** point there).

The **`docs/`** folder is gitignored; run **`npm run build:web`** in `docs-site` whenever you want an updated bundle on the marketing server.

## Templates, Pricing, Download

`templates.html`, `templates/<id>.html` (one detail page per template), `pricing.html`, and `download.html` are generated. Do not edit them by hand. They use a light gallery layout with the site's DM Sans type.

- `config/company-os-task-templates.v1.json` — the canonical task-template library (40 templates, 8 per industry pack, 10 categories)
- `company-os-site/pages.json` — copy for the three pages, pricing tiers, download steps
- `company-os-site/pages.css` — styles layered on `site.css`
- `company-os-site/render-pages.mjs` — generator (`--check` verifies the pages are current)
- `downloads/manifest.json` — the published desktop build; `downloads/*.dmg` is gitignored

```bash
node web_interface/company-os-site/render-pages.mjs
node web_interface/company-os-site/render-pages.mjs --check
node --test scripts/company-os-task-templates.test.mjs
```

Publish a desktop build to the download button (builds `external/company-os-desktop` with
`scripts/package-macos.sh`, copies the dmg here, writes the manifest, re-renders):

```bash
bash scripts/company-os-desktop-download-artifact.sh
```

Until a build is published the download page renders a fail-closed "not yet published" state; it never links to a missing file.
