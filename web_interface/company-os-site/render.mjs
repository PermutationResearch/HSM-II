// Generates web_interface/website-ii.html (the Company OS product page) from
// content.json, on the same light gallery layout as templates/pricing/download.
//   node web_interface/company-os-site/render.mjs          # write
//   node web_interface/company-os-site/render.mjs --check  # verify up to date
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const sliceDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(sliceDir, "..");
const contentPath = resolve(sliceDir, "content.json");
const pagesPath = resolve(sliceDir, "pages.json");
const outputPath = resolve(webRoot, "website-ii.html");
export const CSS_VERSION = "pages-20260915d";

const content = JSON.parse(readFileSync(contentPath, "utf8"));
const pages = JSON.parse(readFileSync(pagesPath, "utf8"));

function esc(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

const TONE = { green: "pv-tone-green", amber: "pv-tone-amber", blue: "pv-tone-blue", neutral: "pv-tone-neutral" };
const STATUS_TONE = { cited: "green", linked: "blue", waiting: "amber", observed: "neutral", complete: "green", assigned: "blue", review: "neutral" };

function link({ label, href }, className) {
  return `<a class="${esc(className)}" href="${esc(href)}">${esc(label)}</a>`;
}

function pill(text, tone = "neutral") {
  return `<span class="pv-pill ${TONE[tone] ?? TONE.neutral}">${esc(text)}</span>`;
}

function sectionHead(section) {
  return `
        <div class="pv-head">
          <span class="eyebrow eyebrow-dot">${esc(section.eyebrow)}</span>
          <h2 class="h2">${esc(section.headline)}</h2>
          <p>${esc(section.intro)}</p>
        </div>`;
}

function renderHero() {
  return `
    <section id="hero" class="pv-hero on-dark" aria-label="${esc(content.publicName)} hero">
      <div class="wrap pv-hero-grid">
        <div>
        <span class="eyebrow eyebrow-dot">${esc(content.hero.eyebrow)}</span>
        <h1 class="h1">${esc(content.hero.headlineTop)}<br><em>${esc(content.hero.headlineBottom)}</em></h1>
        <p class="lede">${esc(content.hero.lede)}</p>
        <div class="pv-hero-chips">
          ${content.operatingPath.map((item) => `<span class="pv-chip">${esc(item.label)}</span>`).join("")}
        </div>
        <div class="pv-actions">
          ${link(content.hero.primaryCta, "pg-btn pg-btn-dark pg-btn-lg")}
          ${link(content.hero.secondaryCta, "pg-btn pg-btn-lg")}
        </div>
        </div>
        <div class="pv-demo" aria-label="Example request and receipt">
          <div class="pv-demo-cmd">
            <span class="pv-demo-label">Request</span>
            <p>${esc(content.hero.command)}</p>
          </div>
          <div class="pv-demo-receipt">
            <span class="pv-demo-label">Receipt</span>
            ${content.hero.receipt.map((row) => `
            <div class="pv-rcpt-row">
              <strong>${esc(row.key)}</strong>
              <span>${esc(row.text)}</span>
              ${pill(row.status, STATUS_TONE[row.status] ?? "neutral")}
            </div>`).join("")}
          </div>
        </div>
      </div>
    </section>
    <div class="pv-strip">
      <div class="wrap">
        <div class="card-grid pv-path" aria-label="${esc(content.publicName)} operating path" style="border-top:0;border-bottom:0">
          ${content.operatingPath.map((item, index) => `
          <div class="pv-path-card">
            <span class="step-n">0${index + 1} · ${esc(item.code)}</span>
            <strong>${esc(item.label)}</strong>
          </div>`).join("")}
        </div>
      </div>
    </div>`;
}

function renderProof() {
  return `
    <section id="proof" class="pv-section">
      <div class="wrap">
        ${sectionHead(content.proof)}
        <div class="pv-proof">
          <div class="pv-feed" aria-label="Verified work feed">
            ${content.proof.feed.map((item) => `
            <article class="pv-feed-row">
              <div>
                <span class="pv-feed-title">${esc(item.title)}</span>
                <span class="pv-feed-desc">${esc(item.description)}</span>
              </div>
              <div class="pv-feed-meta">${pill(item.tag, item.tone)}<span class="pv-status">${esc(item.status)}</span></div>
            </article>`).join("")}
          </div>
          <aside class="pv-receipt" aria-label="Selected proof receipt">
            <span class="pv-demo-label">Selected receipt</span>
            ${content.proof.selectedReceipt.map((item) => `
            <div class="pv-rcpt-row pv-rcpt-kv">
              <strong>${esc(item.key)}</strong>
              <span>${esc(item.value)}</span>
            </div>`).join("")}
          </aside>
        </div>
      </div>
    </section>`;
}

function renderTrust() {
  return `
    <section id="trust" class="pv-section">
      <div class="wrap">
        ${sectionHead(content.trust)}
        <div class="card-grid">
          ${content.trust.items.map((item) => `
          <article class="pv-card">
            <span class="step-n">${esc(item.index)}</span>
            <h3>${esc(item.title)}</h3>
            <p>${esc(item.text)}</p>
          </article>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderComparison() {
  return `
    <section class="pv-section">
      <div class="wrap">
        ${sectionHead(content.comparison)}
        <div class="pv-compare" aria-label="Normal AI chat compared with ${esc(content.publicName)}">
          ${content.comparison.columns.map((column, index) => `
          <div class="pv-card${index === content.comparison.columns.length - 1 ? " pv-card-strong" : ""}">
            <h3>${esc(column.title)}</h3>
            <ul class="feat">
              ${column.items.map((item) => `<li>${esc(item)}</li>`).join("")}
            </ul>
          </div>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderChannels() {
  return `
    <section id="channels" class="pv-section">
      <div class="wrap">
        ${sectionHead(content.channels)}
        <div class="card-grid pv-three">
          ${content.channels.items.map((item) => `
          <div class="alt">
            <strong>${esc(item.title)}</strong>
            <span>${esc(item.text)}</span>
          </div>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderTry() {
  return `
    <section id="try" class="pv-try on-dark">
      <div class="wrap">
        <div class="pv-try-card">
          <span class="eyebrow eyebrow-dot">Start</span>
          <h2 class="h2">${esc(content.try.headline)}</h2>
          <p>${esc(content.try.copy)}</p>
          <div class="pv-actions">
            ${link(content.try.primaryCta, "pg-btn pg-btn-dark pg-btn-lg")}
            ${link(content.try.secondaryCta, "pg-btn pg-btn-lg")}
          </div>
        </div>
      </div>
    </section>`;
}

function renderNav() {
  return `
  <header class="pg-header">
    <nav class="wrap pg-nav" aria-label="Primary">
      <a class="pg-brand" href="index.html" aria-label="${esc(content.publicName)} home"><span class="pg-brand-mark" aria-hidden="true"></span>${esc(content.publicName)}</a>
      <div class="pg-links">${content.nav.map((item) => `<a href="${esc(item.href)}">${esc(item.label)}</a>`).join("")}</div>
      <div class="pg-nav-end">
        <a href="${esc(pages.navSecondary.href)}">${esc(pages.navSecondary.label)}</a>
        <a class="pg-btn pg-btn-dark" href="${esc(pages.navCta.href)}">${esc(pages.navCta.label)}</a>
      </div>
    </nav>
  </header>`;
}

function renderFooter() {
  const cols = pages.footer.columns.map((c) => `<div><h2>${esc(c.title)}</h2><ul>${c.links.map((l) => `<li><a href="${esc(l.href)}">${esc(l.label)}</a></li>`).join("")}</ul></div>`).join("");
  return `
  <footer class="pg-footer">
    <div class="wrap pg-footer-grid">
      <div>
        <a class="pg-brand" href="index.html"><span class="pg-brand-mark" aria-hidden="true"></span>${esc(content.publicName)}</a>
        <p class="pg-footer-note">${esc(content.footer.left)}</p>
        <p class="pg-footer-note">${esc(content.footer.right)}</p>
      </div>
      ${cols}
    </div>
  </footer>`;
}

function renderPage() {
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <title>${esc(content.meta.title)}</title>
  <meta name="description" content="${esc(content.meta.description)}">
  <meta property="og:title" content="${esc(content.meta.title)}">
  <meta property="og:description" content="${esc(content.meta.description)}">
  <meta property="og:type" content="website">
  <meta name="theme-color" content="#0d1613">
  <link rel="stylesheet" href="company-os-site/pages.css?v=${CSS_VERSION}">
</head>
<body>
  <!-- Generated by web_interface/company-os-site/render.mjs from content.json. -->
${renderNav()}
  <main id="top">
${renderHero()}
${renderProof()}
${renderTrust()}
${renderComparison()}
${renderChannels()}
${renderTry()}
  </main>
${renderFooter()}
</body>
</html>
`;
}

const html = renderPage();
if (process.argv.includes("--check")) {
  const current = readFileSync(outputPath, "utf8");
  if (current !== html) {
    console.error("web_interface/website-ii.html is not generated from company-os-site/content.json");
    process.exit(1);
  }
  console.log("website-ii.html is current");
} else {
  writeFileSync(outputPath, html);
  console.log(`wrote ${outputPath}`);
}
