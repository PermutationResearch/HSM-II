# HSM-II marketing site (static)

Served locally on **port 4242** (for example `python3 -m http.server 4242` from this directory). Open **http://127.0.0.1:4242/**.

## THE WEBSITE

`index.html` is the original THE WEBSITE page. Do not regenerate it from the
Company OS product-slice generator.

## WEBSITE II

`website-ii.html` is the newer Company OS product-slice page.

Its source lives in **`company-os-site/`**:

- `company-os-site/content.json` — canonical copy/product contract
- `company-os-site/site.css` — visual layer
- `company-os-site/render.mjs` — generates `website-ii.html`
- `company-os-site/verify.mjs` — contract/smoke check

Use:

```bash
node web_interface/company-os-site/render.mjs
node web_interface/company-os-site/render.mjs --check
node web_interface/company-os-site/verify.mjs
```

This generator must not write `index.html`; root THE WEBSITE stays the original
static page.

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
