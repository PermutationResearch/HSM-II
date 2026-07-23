# Company OS Marketing Site Slice

This folder owns WEBSITE II, the newer Company OS product-slice page. Root
THE WEBSITE remains `../index.html`.

## Files

- `content.json` is the canonical product/copy contract.
- `site.css` is the visual layer.
- `render.mjs` generates `../website-ii.html`.
- `../space-crt-hero.js` is the original moving WebGL/CRT hero used by the
  generated page through the `#crt-frame` mount.
- `verify.mjs` checks that the generated page still matches the contract and
  does not regress to old prototype naming, fake install commands, or localhost
  public links.

## Commands

```bash
node web_interface/company-os-site/render.mjs
node web_interface/company-os-site/render.mjs --check
node web_interface/company-os-site/verify.mjs
```

Serve locally:

```bash
python3 -m http.server 4242 --directory web_interface
```

Open:

```text
http://127.0.0.1:4242/website-ii.html
```

## Product Contract

The page must keep this order:

1. Hero with one public name: Company OS.
2. Verified run artifact.
3. Proof feed.
4. Trust section: visibility, redaction, approval, audit.
5. Category comparison.
6. Work entry points.
7. One proof-task CTA.

Do not add public-facing `AgentChat`, `HSM-II`, fake install commands, fake
version strings, or localhost proof links to this page.
