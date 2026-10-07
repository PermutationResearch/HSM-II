# Company OS Marketing Site Slice

This folder generates the Company OS homepage, `../index.html`, and a
`../website-ii.html` redirect to it (the page's previous address).

## Files

- `content.json` is the canonical product/copy contract.
- `home.css` and `home.js` are the WEBSITE II visual and interaction layer
  (dark layout modelled on getone.one's structure; all visuals are CSS-drawn,
  no third-party images, fonts, or copy). `pages.css` stays the light layer for
  templates, pricing, and download. `site.css` is the retired dark theme.
- `render.mjs` generates `../index.html` (and the `../website-ii.html` redirect) from `content.json` plus the
  pricing tiers and FAQ in `pages.json`.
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
http://127.0.0.1:4242/
```

## Demo film

`../assets/video/tern-agents*.mp4` are rendered from the video-studio take
`src/takes/tern-agents/` (`/Users/cno/video-studio`). Re-render both cuts and the
posters after a change, then update `content.json` chapter starts if the
schedule moved (`TERN_AGENTS_CHAPTERS` in the take):

```bash
cd /Users/cno/video-studio
npx remotion render src/index.ts tern-agents out/tern-agents/tern-agents.mp4 --codec h264 --crf 21
npx remotion render src/index.ts tern-agents-portrait out/tern-agents/tern-agents-portrait.mp4 --codec h264 --crf 21
ffmpeg -ss 9.6 -i out/tern-agents/tern-agents.mp4 -frames:v 1 -q:v 4 tern-agents-poster.jpg
```

Chapter seeking needs a server that honours HTTP Range requests. Static hosts
do; `python3 -m http.server` does not, so tab seeking will not work there.

## Product Contract

The page must keep this order:

1. Hero with one public name: Company OS.
2. Run demo film: Claude Code, Codex and OMP governed by Company OS in Tern;
   two actions pause, the operator decides from the terminal, the run ends on
   its receipt. Chapter tabs seek the film.
3. Operating path (meaning, work, proof, learning).
4. Work entry points (front-door carousel).
5. Trust section: visibility, redaction, approval, audit.
6. Proof feed with a selected receipt.
7. Category comparison.
8. Preview pricing from `pages.json`, with its not-yet-purchasable note.
9. Questions.
10. One proof-task CTA.

New copy must restate existing product statements; pricing keeps the preview
disclaimer, and third-party agent runtimes appear as text only.

Do not add public-facing `AgentChat`, `HSM-II`, fake install commands, fake
version strings, or localhost proof links to this page.
