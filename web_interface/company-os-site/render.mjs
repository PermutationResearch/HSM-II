import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const sliceDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(sliceDir, "..");
const contentPath = resolve(sliceDir, "content.json");
const outputPath = resolve(webRoot, "website-ii.html");

const content = JSON.parse(readFileSync(contentPath, "utf8"));

function esc(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function cls(base, tone) {
  return tone && tone !== "neutral" ? `${base} ${base}-${tone}` : base;
}

function link({ label, href }, className) {
  return `<a class="${esc(className)}" href="${esc(href)}">${esc(label)}</a>`;
}

function sectionHead(section) {
  return `
        <div class="section-head">
          <div>
            <span class="eyebrow">${esc(section.eyebrow)}</span>
            <h2>${esc(section.headline)}</h2>
          </div>
          <p class="section-intro">${esc(section.intro)}</p>
        </div>`;
}

function renderHero() {
  return `
    <section id="hero" aria-label="${esc(content.publicName)} hero">
      <div id="crt-frame" aria-hidden="true"></div>
      <div class="hero-fade" aria-hidden="true"></div>
      <div class="hero-wordmark" aria-hidden="true">${esc(content.publicName)}</div>

      <div class="hero-content container">
        <div class="hero-pre">
          <span class="hero-pre-line"></span>
          <span class="t-label"><span class="live-dot"></span>${esc(content.hero.eyebrow)}</span>
        </div>
        <h1 class="hero-headline">
          <span class="hero-hl-sans">Run company work</span>
          <span class="hero-hl-serif">through ${esc(content.publicName)}.</span>
        </h1>
        <p class="hero-sub">${esc(content.hero.lede)}</p>
        <div class="hero-actions">
          ${link(content.hero.primaryCta, "btn btn-primary")}
          ${link(content.hero.secondaryCta, "btn btn-ghost")}
        </div>
      </div>

      <div class="hero-meta-strip container" aria-label="${esc(content.publicName)} operating path">
        <div class="hero-meta-strip-item">
          <span class="hero-meta-num">CHAT</span>
          <span class="hero-meta-label">Say the outcome</span>
        </div>
        <span class="hero-meta-divider">/</span>
        <div class="hero-meta-strip-item">
          <span class="hero-meta-num">TASK</span>
          <span class="hero-meta-label">Assign the work</span>
        </div>
        <span class="hero-meta-divider">/</span>
        <div class="hero-meta-strip-item">
          <span class="hero-meta-num">RUN</span>
          <span class="hero-meta-label">Return receipts</span>
        </div>
        <span class="hero-meta-divider">/</span>
        <div class="hero-meta-strip-item">
          <span class="hero-meta-num">APPROVE</span>
          <span class="hero-meta-label">Pause risky moves</span>
        </div>
      </div>
    </section>`;
}

function renderProof() {
  return `
    <section id="proof" class="section">
      <div class="container">
        ${sectionHead(content.proof)}
        <div class="feed-grid">
          <div class="feed-list" aria-label="Verified work feed">
            ${content.proof.feed.map((item) => `
            <article class="feed-row">
              <span class="feed-icon" aria-hidden="true"></span>
              <div>
                <span class="feed-title">${esc(item.title)}</span>
                <span class="feed-desc">${esc(item.description)}</span>
              </div>
              <span class="${esc(cls("pill", item.tone))}">${esc(item.tag)}</span>
              <span class="receipt-status">${esc(item.status)}</span>
            </article>`).join("")}
          </div>
          <aside class="side-panel" aria-label="Selected proof receipt">
            <span class="side-title">Selected receipt</span>
            <div class="proof-stack">
              ${content.proof.selectedReceipt.map((item) => `
              <div class="proof-line">
                <strong>${esc(item.key)}</strong>
                <span>${esc(item.value)}</span>
              </div>`).join("")}
            </div>
          </aside>
        </div>
      </div>
    </section>`;
}

function renderTrust() {
  return `
    <section id="trust" class="section">
      <div class="container">
        ${sectionHead(content.trust)}
        <div class="trust-grid">
          ${content.trust.items.map((item) => `
          <article class="trust-panel">
            <span class="trust-num">${esc(item.index)}</span>
            <h3>${esc(item.title)}</h3>
            <p>${esc(item.text)}</p>
          </article>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderComparison() {
  return `
    <section class="section">
      <div class="container">
        ${sectionHead(content.comparison)}
        <div class="compare" aria-label="Normal AI chat compared with ${esc(content.publicName)}">
          ${content.comparison.columns.map((column) => `
          <div class="compare-col">
            <h3>${esc(column.title)}</h3>
            <ul>
              ${column.items.map((item) => `<li>${esc(item)}</li>`).join("")}
            </ul>
          </div>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderChannels() {
  return `
    <section id="channels" class="section">
      <div class="container">
        ${sectionHead(content.channels)}
        <div class="distribution-grid">
          ${content.channels.items.map((item) => `
          <div class="channel">
            <strong>${esc(item.title)}</strong>
            <span>${esc(item.text)}</span>
          </div>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderTry() {
  return `
    <section id="try" class="section">
      <div class="container">
        <div class="try-panel">
          <div>
            <h2>${esc(content.try.headline)}</h2>
          </div>
          <div>
            <p class="try-copy">${esc(content.try.copy)}</p>
            <div class="try-actions">
              ${link(content.try.primaryCta, "btn btn-primary")}
              ${link(content.try.secondaryCta, "btn btn-ghost")}
            </div>
          </div>
        </div>
      </div>
    </section>`;
}

function renderNav() {
  return `
  <header class="topbar">
    <nav class="container nav" aria-label="Primary">
      <a class="brand" href="#top" aria-label="${esc(content.publicName)} home">
        <span class="brand-mark" aria-hidden="true"></span>
        ${esc(content.publicName)}
      </a>
      <div class="nav-links">
        ${content.nav.map((item) => `<a href="${esc(item.href)}">${esc(item.label)}</a>`).join("")}
        <a class="btn btn-small btn-primary nav-try" href="#try">Try it</a>
      </div>
    </nav>
  </header>`;
}

function renderPage() {
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>${esc(content.meta.title)}</title>
  <meta name="description" content="${esc(content.meta.description)}">
  <meta property="og:title" content="${esc(content.meta.title)}">
  <meta property="og:description" content="${esc(content.meta.description)}">
  <meta property="og:type" content="website">
  <meta name="theme-color" content="${esc(content.meta.themeColor)}">
  <link rel="preconnect" href="https://cdn.jsdelivr.net" crossorigin>
  <link rel="stylesheet" href="company-os-site/site.css">
  <script type="importmap">
    {
      "imports": {
        "three": "https://cdn.jsdelivr.net/npm/three@0.169.0/build/three.module.js",
        "three/examples/jsm/": "https://cdn.jsdelivr.net/npm/three@0.169.0/examples/jsm/"
      }
    }
  </script>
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
  <footer class="footer">
    <div class="container footer-inner">
      <span>${esc(content.footer.left)}</span>
      <span>${esc(content.footer.right)}</span>
    </div>
  </footer>
  <script type="module" src="space-crt-hero.js?v=space-bg-20260621-original"></script>
  <script>
    (function () {
      var fire = function () {
        document.getElementById('crt-frame')?.classList.add('visible');
        document.querySelector('.hero-fade')?.classList.add('in');
      };
      requestAnimationFrame(function () { requestAnimationFrame(fire); });
    })();
  </script>
</body>
</html>
`;
}

const rendered = renderPage().replace(/[ \t]+$/gm, "");
if (process.argv.includes("--check")) {
  const current = readFileSync(outputPath, "utf8");
  if (current !== rendered) {
    console.error("web_interface/website-ii.html is not generated from company-os-site/content.json");
    process.exit(1);
  }
} else {
  writeFileSync(outputPath, rendered);
  console.log(`wrote ${outputPath}`);
}
