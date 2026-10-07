// Generates web_interface/website-ii.html (the Company OS product page) from
// content.json and the pricing data in pages.json, on the dark home layout in
// home.css + home.js. templates/pricing/download keep the light pages.css.
//   node web_interface/company-os-site/render.mjs          # write
//   node web_interface/company-os-site/render.mjs --check  # verify up to date
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const sliceDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(sliceDir, "..");
const contentPath = resolve(sliceDir, "content.json");
const pagesPath = resolve(sliceDir, "pages.json");
const outputPath = resolve(webRoot, "website-ii.html");
const logoPath = resolve(webRoot, "assets/brand/cos-logo.svg");
// Cache-buster follows the stylesheet and script contents, so a style change can never be served stale.
export const CSS_VERSION = createHash("sha256")
  .update(readFileSync(resolve(sliceDir, "home.css")))
  .update(readFileSync(resolve(sliceDir, "home.js")))
  .digest("hex")
  .slice(0, 10);

const content = JSON.parse(readFileSync(contentPath, "utf8"));
const pages = JSON.parse(readFileSync(pagesPath, "utf8"));

function esc(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

// Stroke icons drawn for this page (24px grid, currentColor).
const ICON_PATHS = {
  arrowRight: '<path d="M5 12h14M13 6l6 6-6 6"/>',
  arrowLeft: '<path d="M19 12H5M11 6l-6 6 6 6"/>',
  arrowDown: '<path d="M12 5v14M6 13l6 6 6-6"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  pause: '<path d="M9 6v12M15 6v12"/>',
  play: '<path d="M8 5.5v13l10.5-6.5z"/>',
  eye: '<path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12z"/><circle cx="12" cy="12" r="3"/>',
  shield: '<path d="M12 3l7.5 3v5.5c0 4.5-3.2 8-7.5 9.5-4.3-1.5-7.5-5-7.5-9.5V6z"/><path d="M9 12h6"/>',
  hand: '<rect x="5" y="5" width="14" height="14" rx="3"/><path d="M10 9.5v5M14 9.5v5"/>',
  archive: '<rect x="3.5" y="4.5" width="17" height="4.5" rx="1.5"/><path d="M5.5 9v9.5a1.5 1.5 0 0 0 1.5 1.5h10a1.5 1.5 0 0 0 1.5-1.5V9M10 13h4"/>',
  console: '<rect x="3" y="4.5" width="18" height="15" rx="2.5"/><path d="M3 9h18M7 6.8h.01M9.5 6.8h.01"/>',
  desktop: '<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8.5 20h7M12 16v4"/>',
  runtime: '<path d="M8 8l-4 4 4 4M16 8l4 4-4 4M13.5 5.5l-3 13"/>',
  approve: '<circle cx="12" cy="12" r="8.5"/><path d="M8.5 12.2l2.4 2.4 4.6-4.8"/>',
  api: '<circle cx="6" cy="12" r="2.5"/><circle cx="18" cy="6" r="2.5"/><circle cx="18" cy="18" r="2.5"/><path d="M8.3 11l7.4-3.8M8.3 13l7.4 3.8"/>',
  record: '<path d="M6 3.5h9l3.5 3.5v13.5H6z"/><path d="M14.5 3.5V7.5h4M9 12h6M9 15.5h6"/>'
};

function icon(name, className = "ico") {
  return `<svg class="${className}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${ICON_PATHS[name]}</svg>`;
}

// The COS wordmark, traced from assets/brand/cos-logo-source.webp into assets/brand/cos-logo.svg.
const logoSvg = readFileSync(logoPath, "utf8");
const LOGO_VIEWBOX = logoSvg.match(/viewBox="([^"]+)"/)[1];
const LOGO_D = logoSvg.match(/ d="([^"]+)"/)[1];
const [, , LOGO_W, LOGO_H] = LOGO_VIEWBOX.split(" ").map(Number);

function logo(className = "hm-logo") {
  return `<svg class="${className}" viewBox="${LOGO_VIEWBOX}" aria-hidden="true"><path fill="currentColor" fill-rule="evenodd" d="${LOGO_D}"/></svg>`;
}

// Favicon: white wordmark on a dark rounded tile.
const FAVICON_SCALE = 52 / LOGO_W;
const FAVICON = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#0b0b0c"/><path transform="translate(6 ${((64 - LOGO_H * FAVICON_SCALE) / 2).toFixed(2)}) scale(${FAVICON_SCALE.toFixed(5)})" fill="#fff" fill-rule="evenodd" d="${LOGO_D}"/></svg>`;

function button({ label, href }, variant, extra = "") {
  return `<a class="hm-btn hm-btn-${variant}" href="${esc(href)}">${extra}${esc(label)}</a>`;
}

// Alpha seat counter: shown only when content.json carries real numbers.
function alphaSeats() {
  const { total, taken } = content.alphaSeats ?? {};
  if (!Number.isInteger(total) || !Number.isInteger(taken)) return null;
  const left = Math.max(0, total - taken);
  return { total, left, short: left ? `${left} seats left` : "Alpha seats full", long: left ? `${left} of ${total} alpha seats left` : "Alpha seats full" };
}

const STATUS_TONE = { cited: "green", linked: "blue", waiting: "amber", observed: "neutral", complete: "green", assigned: "blue", review: "neutral" };

function status(text) {
  const tone = STATUS_TONE[text] ?? "neutral";
  return `<span class="hm-status hm-tone-${tone}"><i></i>${esc(text)}</span>`;
}

function renderNav() {
  return `
  <header class="hm-header" data-nav>
    <nav class="hm-nav" aria-label="Primary">
      <a class="hm-brand" href="#top" aria-label="${esc(content.publicName)} home">${logo()}<span class="hm-sr">${esc(content.publicName)}</span></a>
      <div class="hm-links">${content.nav.map((item) => `<a href="${esc(item.href)}"${item.keep ? ' class="hm-link-keep"' : ""}>${esc(item.label)}</a>`).join("")}</div>
      <a class="hm-btn hm-btn-light hm-btn-sm" href="${esc(pages.navCta.href)}">${icon("download")}${esc(pages.navCta.label)}</a>
    </nav>
  </header>`;
}

// Runtime marks (see assets/brand/vendors/PROVENANCE.md); a runtime without a mark gets a text badge.
const vendorDir = resolve(webRoot, "assets/brand/vendors");
const MARKS = Object.fromEntries(["claude", "openai", "opencode", "pi"].map((name) => {
  const svg = readFileSync(resolve(vendorDir, `${name}-mark.svg`), "utf8");
  return [name, svg.replace(/\s(?:width|height)="[^"]*"/g, "").replace("<svg ", '<svg class="hm-vmark" aria-hidden="true" ')];
}));

function runtimeTile(runtime, className = "hm-vtile") {
  const inner = runtime.mark ? MARKS[runtime.mark] : `<span class="hm-vtext">${esc(runtime.name.toLowerCase())}</span>`;
  return `<span class="${className} hm-vtone-${esc(runtime.tone)}" aria-hidden="true">${inner}</span>`;
}

function renderHero() {
  const h = content.hero;
  return `
    <section id="hero" class="hm-hero" aria-label="${esc(content.publicName)} hero">
      <div class="hm-hero-inner">
        <h1 class="hm-h1">${esc(h.headlineTop)}<br>${esc(h.headlineBottom)}</h1>
        <p class="hm-lede">${esc(h.lede)}</p>
        <div class="hm-hero-actions">
          ${button(h.primaryCta, "light hm-btn-lg")}
          <span class="hm-offer">
            <span class="hm-offer-badge"><i></i>${esc(h.badge)}${alphaSeats() ? ` · ${esc(alphaSeats().short)}` : ""}</span>
            ${button(h.secondaryCta, "glass hm-btn-lg", "")}
          </span>
        </div>
        <p class="hm-also">${esc(h.alsoNote)}</p>
      </div>
      <div class="hm-hero-foot">
        <div class="hm-works">
          <span class="hm-works-label">${esc(h.worksWithLabel)}</span>
          ${h.worksWith.map((runtime) => `<span class="hm-works-item">${runtimeTile(runtime)}${esc(runtime.name)}</span>`).join("")}
        </div>
        <a class="hm-pill-link" href="#artifact">See how it works ${icon("arrowDown")}</a>
      </div>
    </section>`;
}

// Asset URL with a content-hash cache-buster, so a re-rendered film is never served stale.
function versioned(path) {
  return `${path}?v=${createHash("sha256").update(readFileSync(resolve(webRoot, path))).digest("hex").slice(0, 10)}`;
}

// url() inside a CSS custom property resolves against the stylesheet that uses it (company-os-site/home.css),
// so frame posters use site-root paths; web_interface/ is the root locally (:4242) and on Vercel.
function renderArtifact() {
  const a = content.artifact;
  const v = a.video;
  return `
    <section id="artifact" class="hm-section hm-artifact" aria-label="Verified run artifact">
      <div class="hm-wrap-wide">
        <div class="hm-frame" data-demo style="--poster: url('/${esc(versioned(v.poster))}'); --poster-portrait: url('/${esc(versioned(v.portraitPoster))}')">
          <video class="hm-frame-video" data-demo-video muted playsinline loop autoplay preload="metadata" poster="${esc(versioned(v.poster))}" data-poster-portrait="${esc(versioned(v.portraitPoster))}" aria-label="${esc(v.label)}">
            <source media="(max-width: 900px) and (orientation: portrait)" src="${esc(versioned(v.portraitSrc))}" type="video/mp4">
            <source src="${esc(versioned(v.src))}" type="video/mp4">
          </video>
        </div>
        <div class="hm-demo-tabs">
          <button type="button" class="hm-round" data-demo-toggle aria-label="Pause the film">${icon("pause", "ico ico-pause")}${icon("play", "ico ico-play")}</button>
          <div class="hm-tabbar" role="tablist" aria-label="Film chapters">
            ${a.chapters.map((ch, i) => `<button type="button" role="tab" data-demo-tab="${i}" data-start="${ch.start}" aria-selected="${i === 0}"><span class="hm-tab-fill"></span>${esc(ch.label)}</button>`).join("")}
          </div>
        </div>
      </div>
    </section>`;
}

const STEP_ART = {
  MEANING: () => `
            <div class="hm-art-nodes">
              <span class="hm-node">Policy</span><span class="hm-node">Files</span>
              <span class="hm-node hm-node-core">${logo()}</span>
              <span class="hm-node">Definitions</span><span class="hm-node">Knowledge</span>
            </div>`,
  WORK: () => `
            <div class="hm-glass hm-art-task">
              <span class="hm-art-kicker">Task</span>
              <strong>${esc(content.proof.feed[2].title)}</strong>
              <div class="hm-art-row"><span>Owner</span><b>Finance</b></div>
              <div class="hm-art-row"><span>Status</span>${status("assigned")}</div>
            </div>`,
  PROOF: () => `
            <div class="hm-glass hm-art-list">
              ${content.hero.receipt.slice(0, 3).map((row) => `<div class="hm-art-item"><span>${esc(row.key)}</span>${status(row.status)}</div>`).join("")}
            </div>`,
  LEARNING: () => `
            <div class="hm-art-switch"><span class="is-on">Proposal</span><span>Memory</span></div>
            <div class="hm-glass hm-art-task">
              <span class="hm-art-kicker">Improvement proposal</span>
              <strong>Recurring escalation friction</strong>
              <div class="hm-art-choices"><span><i>1</i>Approve</span><span><i>2</i>Revise</span><span><i>3</i>Reject</span></div>
            </div>`
};

function renderPath() {
  const p = content.path;
  return `
    <section id="how" class="hm-section">
      <div class="hm-wrap">
        <div class="hm-center-head">
          <h2 class="hm-h2">${esc(p.headlineTop)}<br><span class="hm-muted">${esc(p.headlineMuted)}</span></h2>
          <p class="hm-sub">${esc(p.intro)}</p>
        </div>
        <div class="hm-steps" aria-label="${esc(content.publicName)} operating path">
          ${content.operatingPath.map((item, i) => `
          <article class="hm-step hm-reveal">
            <div class="hm-step-art hm-art-${i}">${STEP_ART[item.code]()}</div>
            <div class="hm-step-copy">
              <h3><span class="hm-step-n${i === 0 ? " is-first" : ""}">${i + 1}</span>${esc(item.label)}</h3>
              <p class="hm-step-code">${esc(item.code)}</p>
              <p>${esc(item.text)}</p>
            </div>
          </article>`).join("")}
        </div>
        <div class="hm-center-cta">
          ${button(content.hero.primaryCta, "light hm-btn-lg")}
          <p class="hm-fine">${[pages.pricing.tiers[0].name, pages.pricing.tiers[0].features[0], pages.pricing.tiers[0].features.at(-1)].map(esc).join(" · ")}</p>
        </div>
      </div>
    </section>`;
}

const CHANNEL_THEMES = ["blue", "violet", "rose", "amber", "teal", "green"];
const CHANNEL_ICONS = ["console", "desktop", "runtime", "approve", "api", "record"];

const CHANNEL_ART = [
  () => `
              <div class="hm-glass hm-mini-card">
                <div class="hm-mini-head"><span>${esc(content.proof.feed[0].tag)}</span><i class="hm-dot-green"></i></div>
                <strong>${esc(content.proof.feed[0].title)}</strong>
                ${content.proof.feed.slice(0, 3).map((f, i) => `<div class="hm-mini-opt"><i>${i + 1}</i>${esc(f.tag)}${i === 0 ? '<em>complete</em>' : ""}</div>`).join("")}
              </div>`,
  () => `
              <div class="hm-rail"><span class="hm-rail-top">${logo()}</span><i class="d-amber"></i><i class="d-blue"></i><i class="d-green"></i><i class="d-blue"></i></div>
              <span class="hm-chip-float"><i></i>Working</span>`,
  () => `
              <div class="hm-runtime-grid">
                ${["Codex", "Claude Code", "OMP"].map((name) => { const runtime = content.hero.worksWith.find((r) => r.name === name); return `<span class="hm-glass hm-runtime">${runtimeTile(runtime, "hm-vtile hm-vtile-lg")}${esc(name)}</span>`; }).join("")}
              </div>
              <span class="hm-glass hm-prompt">Draft replies, ask before sending</span>`,
  () => `
              <div class="hm-glass hm-notice">
                <span class="hm-art-kicker">Approval needed</span>
                <strong>${esc(content.proof.feed[1].title)}</strong>
                <div class="hm-art-choices"><span><i>✓</i>Approve</span><span><i>–</i>Hold</span></div>
              </div>`,
  () => `
              <div class="hm-flow"><span class="hm-glass">Request</span><i></i><span class="hm-glass">Workflow</span><i></i><span class="hm-glass">Record</span></div>`,
  () => `
              <div class="hm-glass hm-mini-card">
                <div class="hm-mini-head"><span>Receipt</span><i class="hm-dot-green"></i></div>
                ${content.proof.selectedReceipt.slice(0, 3).map((r) => `<div class="hm-mini-kv"><span>${esc(r.key)}</span></div>`).join("")}
              </div>`
];

function renderChannels() {
  const c = content.channels;
  return `
    <section id="channels" class="hm-section hm-channels">
      <div class="hm-wrap hm-inset">
        <div class="hm-row-head">
          <h2 class="hm-h2 hm-h2-left">${esc(c.headline)}</h2>
          <div class="hm-arrows">
            <button type="button" class="hm-round" data-carousel-prev aria-label="Previous">${icon("arrowLeft")}</button>
            <button type="button" class="hm-round" data-carousel-next aria-label="Next">${icon("arrowRight")}</button>
          </div>
        </div>
        <p class="hm-sub hm-sub-left">${esc(c.intro)}</p>
      </div>
      <div class="hm-carousel" data-carousel tabindex="0" aria-label="${esc(c.eyebrow)}">
        ${c.items.map((item, i) => `
        <article class="hm-feature hm-theme-${CHANNEL_THEMES[i % CHANNEL_THEMES.length]}">
          <div class="hm-feature-art" aria-hidden="true"><span class="hm-blob b1"></span><span class="hm-blob b2"></span><span class="hm-blob b3"></span>${CHANNEL_ART[i % CHANNEL_ART.length]()}</div>
          <div class="hm-feature-copy">
            <h3><span class="hm-feature-ico">${icon(CHANNEL_ICONS[i % CHANNEL_ICONS.length])}</span>${esc(item.title)}</h3>
            <p>${esc(item.text)}</p>
          </div>
        </article>`).join("")}
      </div>
    </section>`;
}

function renderTrust() {
  const t = content.trust;
  const icons = ["eye", "shield", "hand", "archive"];
  return `
    <section id="trust" class="hm-section hm-section-tight">
      <div class="hm-wrap hm-inset">
        <div class="hm-trust-head">
          <h3 class="hm-h3">${esc(t.headline)}</h3>
          <p>${esc(t.intro)}</p>
        </div>
        <div class="hm-mini-grid">
          ${t.items.map((item, i) => `
          <article class="hm-mini hm-reveal">
            <span class="hm-mini-ico">${icon(icons[i])}</span>
            <h4>${esc(item.title)}</h4>
            <span class="hm-mini-index">${esc(item.index)}</span>
            <p>${esc(item.text)}</p>
          </article>`).join("")}
        </div>
      </div>
    </section>`;
}

function renderProof() {
  const p = content.proof;
  return `
    <section id="proof" class="hm-section">
      <div class="hm-wrap">
        <div class="hm-center-head">
          <h2 class="hm-h2">${esc(p.headline)}</h2>
          <p class="hm-sub">${esc(p.intro)}</p>
        </div>
        <div class="hm-panel hm-reveal">
          <div class="hm-feed" aria-label="Verified work feed">
            ${p.feed.map((item) => `
            <article class="hm-feed-row">
              <span class="hm-feed-dot hm-tone-${esc(item.tone)}"></span>
              <div>
                <strong>${esc(item.title)}</strong>
                <span>${esc(item.description)}</span>
              </div>
              <div class="hm-feed-meta"><span class="hm-tag">${esc(item.tag)}</span>${status(item.status)}</div>
            </article>`).join("")}
          </div>
          <aside class="hm-receipt" aria-label="Selected proof receipt">
            <span class="hm-art-kicker">Selected receipt</span>
            ${p.selectedReceipt.map((item) => `
            <div class="hm-kv">
              <span>${esc(item.key)}</span>
              <strong>${esc(item.value)}</strong>
            </div>`).join("")}
          </aside>
        </div>
      </div>
    </section>`;
}

function renderComparison() {
  const c = content.comparison;
  return `
    <section id="compare" class="hm-section">
      <div class="hm-wrap">
        <div class="hm-center-head">
          <h2 class="hm-h2">${esc(c.headline)}</h2>
          <p class="hm-sub">${esc(c.intro)}</p>
        </div>
        <div class="hm-compare" aria-label="Normal AI chat compared with ${esc(content.publicName)}">
          ${c.columns.map((column, index) => {
            const strong = index === c.columns.length - 1;
            return `
          <div class="hm-plan${strong ? " hm-plan-hi" : ""} hm-reveal">
            ${strong ? '<div class="hm-plan-sky" aria-hidden="true"></div>' : ""}
            <div class="hm-plan-top"><h3>${esc(column.title)}</h3></div>
            <ul class="hm-checks">
              ${column.items.map((item) => `<li>${icon(strong ? "check" : "plus", strong ? "ico" : "ico ico-x")}${esc(item)}</li>`).join("")}
            </ul>
          </div>`;
          }).join("")}
        </div>
      </div>
    </section>`;
}

function money(n) {
  return Number.isInteger(n) ? String(n) : n.toFixed(2);
}

function renderPricing() {
  const pr = pages.pricing;
  return `
    <section id="pricing" class="hm-section">
      <div class="hm-wrap">
        <div class="hm-center-head">
          <h2 class="hm-h2">${esc(pr.headline)}</h2>
          <p class="hm-sub">${esc(pr.lede)}</p>
        </div>
        <div class="hm-plans">
          ${pr.tiers.map((tier) => {
            const v0 = tier.variants[0];
            const paid = tier.variants.some((v) => v.monthly > 0);
            const available = tier.cta.available !== false;
            return `
          <article class="hm-plan${tier.highlight ? " hm-plan-hi" : ""} hm-reveal" data-plan>
            ${tier.highlight ? `<div class="hm-plan-sky" aria-hidden="true"></div><span class="hm-plan-flag${alphaSeats()?.left === 0 ? " is-full" : ""}"><i></i>${esc(alphaSeats()?.long ?? "Private alpha")}</span>` : ""}
            <div class="hm-plan-top">
              <h3>${esc(tier.name)}</h3>
              ${paid ? `<span class="hm-badge">${esc(pr.billing.save)} ${esc(pr.billing.annual.toLowerCase())}</span>` : ""}
            </div>
            <div class="hm-price"><sup>$</sup><span data-price>${money(v0.monthly)}</span><small data-unit>${esc(v0.unit)}</small></div>
            <p class="hm-plan-sub">${esc(tier.subline)}</p>
            ${tier.variants.length > 1
              ? `<div class="hm-ladder" role="group" aria-label="${esc(tier.name)} tier">${tier.variants.map((v, i) => `${i ? `<span class="hm-ladder-sep" aria-hidden="true">›</span>` : ""}<button type="button" data-variant data-monthly="${v.monthly}" data-unit="${esc(v.unit)}" data-credits="${esc(v.credits)}" aria-pressed="${i === 0}"><span class="hm-ladder-price"><i></i>$${money(v.monthly)}</span><span class="hm-ladder-label">${esc(v.label)}</span></button>`).join("")}</div>`
              : `<p class="hm-plan-note">${esc(tier.features.at(-1))}</p>`}
            <div class="hm-plan-rule"></div>
            <p class="hm-includes">${esc(tier.includesLabel)}</p>
            <ul class="hm-checks">
              ${tier.features.map((f, i) => `<li${i === 0 && tier.variants.length > 1 ? " data-credits-line" : ""}>${icon("check")}<span>${esc(i === 0 && tier.variants.length > 1 ? v0.credits : f)}</span></li>`).join("")}
            </ul>
            ${available
              ? `<a class="hm-btn hm-btn-light hm-btn-block" href="${esc(tier.cta.href)}">${esc(tier.cta.label)}</a>`
              : `<button type="button" class="hm-btn hm-btn-glass hm-btn-block" disabled>${esc(tier.cta.label)}</button>`}
            <p class="hm-plan-foot">${available ? "Free to start. No purchase needed." : "Purchasable after the private alpha."}</p>
          </article>`;
          }).join("")}
        </div>
        <p class="hm-fine hm-fine-center">${esc(pr.preview)}</p>
      </div>
    </section>`;
}

function renderFaq() {
  const f = content.faq;
  const items = [...f.items, ...pages.pricing.faq];
  return `
    <section id="faq" class="hm-section">
      <div class="hm-wrap hm-faq-grid">
        <div>
          <h2 class="hm-h2 hm-h2-left">${esc(f.headline)}</h2>
          <div class="hm-faq">
            ${items.map((item) => `
            <details>
              <summary>${esc(item.q)}${icon("plus")}</summary>
              <p>${esc(item.a)}</p>
            </details>`).join("")}
          </div>
        </div>
        <aside class="hm-faq-aside">
          <p>${esc(f.asideCopy)}</p>
          ${button(f.asideCta, "chip")}
        </aside>
      </div>
    </section>`;
}

function renderTry() {
  const t = content.try;
  return `
    <section id="try" class="hm-section hm-try">
      <div class="hm-wrap">
        <div class="hm-try-card">
          <div class="hm-sky" aria-hidden="true"><span class="hm-sky-haze"></span><span class="hm-sky-band"></span><span class="hm-grain"></span></div>
          <div class="hm-try-inner">
            <h2 class="hm-h1 hm-h1-cta">${esc(t.headline)}</h2>
            <p class="hm-lede">${esc(t.copy)}</p>
            <div class="hm-hero-actions">
              ${button(t.primaryCta, "light hm-btn-lg")}
              ${button(t.secondaryCta, "glass hm-btn-lg")}
            </div>
          </div>
        </div>
      </div>
    </section>`;
}

function renderFooter() {
  // Pricing lives on this page, so its footer link scrolls instead of leaving.
  const links = pages.footer.columns
    .flatMap((c) => c.links)
    // This page is the homepage (vercel.json rewrites / to it), so drop links to itself and to the old index.
    .filter((l, i, all) => !l.href.startsWith("website-ii.html") && l.href !== "index.html" && all.findIndex((x) => x.href === l.href) === i)
    .map((l) => (l.href === "pricing.html" ? { ...l, href: "#pricing" } : l));
  return `
  <footer class="hm-footer">
    <div class="hm-footer-row">
      <p><span>© 2026 ${esc(content.publicName)}</span><span>${esc(content.footer.left.replace(`${content.publicName} - `, ""))}</span></p>
      <nav aria-label="Footer">${links.map((l) => `<a href="${esc(l.href)}">${esc(l.label)}</a>`).join("")}</nav>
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
  <meta name="theme-color" content="#09090a">
  <link rel="icon" href="data:image/svg+xml,${encodeURIComponent(FAVICON)}">
  <script>document.documentElement.classList.add("js");</script>
  <link rel="stylesheet" href="company-os-site/home.css?v=${CSS_VERSION}">
</head>
<body class="hm">
  <!-- Generated by web_interface/company-os-site/render.mjs from content.json. -->
${renderNav()}
  <main id="top">
    <div class="hm-stage">
      <div class="hm-stage-sky" aria-hidden="true">
        <div class="hm-sky"><span class="hm-sky-haze"></span><span class="hm-sky-band"></span><span class="hm-grain"></span></div>
        <canvas class="hm-sky-canvas" data-sky></canvas>
      </div>
${renderHero()}
${renderArtifact()}
    </div>
${renderPath()}
${renderChannels()}
${renderTrust()}
${renderProof()}
${renderComparison()}
${renderPricing()}
${renderFaq()}
${renderTry()}
  </main>
${renderFooter()}
  <script src="company-os-site/home.js?v=${CSS_VERSION}" defer></script>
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
