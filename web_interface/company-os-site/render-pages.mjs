// Generates the template gallery, per-template detail pages, pricing, and
// download pages from config/company-os-task-templates.v1.json,
// company-os-site/pages.json, and web_interface/downloads/manifest.json.
//
//   node web_interface/company-os-site/render-pages.mjs          # write
//   node web_interface/company-os-site/render-pages.mjs --check  # verify up to date
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const sliceDir = dirname(fileURLToPath(import.meta.url));
const webRoot = resolve(sliceDir, "..");
const repoRoot = resolve(webRoot, "..");

export const LIBRARY_PATH = resolve(repoRoot, "config/company-os-task-templates.v1.json");
export const PAGES_PATH = resolve(sliceDir, "pages.json");
export const MANIFEST_PATH = resolve(webRoot, "downloads/manifest.json");
export const CSS_VERSION = "pages-20260915d";

const library = JSON.parse(readFileSync(LIBRARY_PATH, "utf8"));
const pages = JSON.parse(readFileSync(PAGES_PATH, "utf8"));
const manifest = JSON.parse(readFileSync(MANIFEST_PATH, "utf8"));

const esc = (v) => String(v).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");

const ICONS = {
  gmail_business: { label: "Gmail", logo: "gmail_business" },
  slack: { label: "Slack", logo: "slack" },
  notion: { label: "Notion", logo: "notion" },
  github: { label: "GitHub", logo: "github" },
  stripe: { label: "Stripe", logo: "stripe" },
  google_ads: { label: "Google Ads", logo: "google_ads" },
  openapi: { label: "OpenAPI", logo: "openapi" },
  baselayer_browser: { label: "Browser", logo: "baselayer_browser" },
  task_ledger: { label: "Task ledger", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="3" width="16" height="18" rx="2"/><path d="M8 8h8M8 12h8M8 16h5"/></svg>' },
  obligations_ledger: { label: "Obligations ledger", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 3v4M16 3v4"/><path d="m10 16 2 2 4-4"/></svg>' },
  funding_radar: { label: "Funding radar", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="4"/><path d="M12 3v3M12 18v3M3 12h3M18 12h3"/></svg>' },
  document_profile: { label: "Company documents", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8z"/><path d="M14 3v5h5M9 13h6M9 17h6"/></svg>' },
  calendar: { label: "Calendar", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="5" width="18" height="16" rx="2"/><path d="M3 10h18M8 3v4M16 3v4"/></svg>' },
  document_storage: { label: "Files", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>' },
  memory: { label: "Company memory", svg: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v6c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12v6c0 1.7 3.6 3 8 3s8-1.3 8-3v-6"/></svg>' },
};
const CATEGORY_GLYPH = {
  sales: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2v20M17 6.5c0-1.9-2.2-3-5-3s-5 1.1-5 3 2.2 2.5 5 3 5 1.1 5 3-2.2 3-5 3-5-1.1-5-3"/></svg>',
  recruiting: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="8" r="3.5"/><path d="M2 20a7 7 0 0 1 14 0"/><circle cx="17" cy="9" r="3"/><path d="M15.5 14.5A6 6 0 0 1 22 20"/></svg>',
  marketing: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 11v2a1 1 0 0 0 1 1h2l5 4V6L6 10H4a1 1 0 0 0-1 1z"/><path d="M15 9a4 4 0 0 1 0 6M18 6a8 8 0 0 1 0 12"/></svg>',
  data: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M4 20V10M10 20V4M16 20v-7M22 20H2"/></svg>',
  research: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>',
  ops: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1 7 17M17 7l2.1-2.1"/></svg>',
  engineering: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m16 18 6-6-6-6M8 6l-6 6 6 6"/></svg>',
  docs: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>',
  personal: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3 6.4 20.2l1.1-6.2L3 9.6l6.2-.9z"/></svg>',
  monitoring: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12h-4l-3 8-6-16-3 8H2"/></svg>',
};
const LOGO_DIR = resolve(webRoot, "assets/logos");
const logoSrc = (name) => {
  for (const ext of ["svg", "png"]) if (existsSync(resolve(LOGO_DIR, `${name}.${ext}`))) return `assets/logos/${name}.${ext}`;
  return null;
};
const iconHtml = (key, base = "") => {
  const i = ICONS[key] ?? { label: key, svg: ICONS.document_storage.svg };
  const src = i.logo ? logoSrc(i.logo) : null;
  if (src) return `<img class="logo" src="${esc(base + src)}" alt="" title="${esc(i.label)}" loading="lazy" decoding="async" width="18" height="18">`;
  return `<span class="logo logo-line" title="${esc(i.label)}" aria-hidden="true">${i.svg}</span>`;
};
const SVG = {
  search: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>',
  repeat: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 2l4 4-4 4"/><path d="M3 11V9a4 4 0 0 1 4-4h14"/><path d="M7 22l-4-4 4-4"/><path d="M21 13v2a4 4 0 0 1-4 4H3"/></svg>',
  pencil: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>',
  back: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M19 12H5"/><path d="m12 19-7-7 7-7"/></svg>',
  chevron: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>',
  compass: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="m15.5 8.5-2 5-5 2 2-5z"/></svg>',
  person: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/></svg>',
  people: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="8" r="3.5"/><path d="M2 20a7 7 0 0 1 14 0"/><circle cx="17" cy="9" r="3"/><path d="M15.5 14.5A6 6 0 0 1 22 20"/></svg>',
};
const catLabel = (id) => library.categories.find((c) => c.id === id)?.label ?? id;
const inputLabel = (t, key) => t.inputs.find((i) => i.key === key)?.label ?? key;
const promptHtml = (t) => esc(t.prompt).replaceAll(/\{\{([a-z0-9_]+)\}\}/g, (_, k) => `<span class="ph">[${esc(inputLabel(t, k))}]</span>`);
const icos = (keys, max = 4, base = "") => {
  const labels = keys.map((k) => ICONS[k]?.label ?? k);
  const shown = keys.slice(0, max).map((k) => iconHtml(k, base)).join("");
  const more = keys.length > max ? `<span class="ico-more">+${keys.length - max}</span>` : "";
  return `<span class="icos" title="${esc(pages.templates.worksWithLabel)} ${esc(labels.join(", "))}">${shown}${more}</span>`;
};
const worksTags = (keys, base = "") => keys.map((k) => `<span class="tag tag-logo">${iconHtml(k, base)}${esc(ICONS[k]?.label ?? k)}</span>`).join("");
const searchText = (t) => [t.title, t.tagline, t.category, catLabel(t.category), t.roster_default, ...t.pack_ids.map((p) => pages.templates.packLabels[p] ?? p), ...t.works_with.map((w) => ICONS[w]?.label ?? w)].join(" ").toLowerCase();

function shell({ meta, body, base = "", current = "", bodyScript = "" }) {
  const nav = pages.nav.map((n) => `<a href="${esc(base + n.href)}"${n.href === current ? ' aria-current="page"' : ""}>${esc(n.label)}</a>`).join("");
  const cols = pages.footer.columns.map((c) => `<div><h2>${esc(c.title)}</h2><ul>${c.links.map((l) => `<li><a href="${esc(base + l.href)}">${esc(l.label)}</a></li>`).join("")}</ul></div>`).join("");
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
  <title>${esc(meta.title)}</title>
  <meta name="description" content="${esc(meta.description)}">
  <meta property="og:title" content="${esc(meta.title)}">
  <meta property="og:description" content="${esc(meta.description)}">
  <meta property="og:type" content="website">
  <meta name="theme-color" content="#f7f5f0">
  <link rel="stylesheet" href="${esc(base)}company-os-site/pages.css?v=${CSS_VERSION}">
</head>
<body>
  <!-- Generated by web_interface/company-os-site/render-pages.mjs. Do not edit by hand. -->
  <header class="pg-header">
    <nav class="wrap pg-nav" aria-label="Primary">
      <a class="pg-brand" href="${esc(base)}index.html" aria-label="${esc(pages.publicName)} home"><span class="pg-brand-mark" aria-hidden="true"></span>${esc(pages.publicName)}</a>
      <div class="pg-links">${nav}</div>
      <div class="pg-nav-end">
        <a href="${esc(base + pages.navSecondary.href)}">${esc(pages.navSecondary.label)}</a>
        <a class="pg-btn pg-btn-dark" href="${esc(base + pages.navCta.href)}">${esc(pages.navCta.label)}</a>
      </div>
    </nav>
  </header>
  <main>
${body}
  </main>
  <footer class="pg-footer">
    <div class="wrap pg-footer-grid">
      <div>
        <a class="pg-brand" href="${esc(base)}index.html"><span class="pg-brand-mark" aria-hidden="true"></span>${esc(pages.publicName)}</a>
        <p class="pg-footer-note">${esc(pages.footer.note)}</p>
      </div>
      ${cols}
    </div>
  </footer>${bodyScript}
</body>
</html>
`;
}

// ---------------------------------------------------------------- templates
function card(t, base = "") {
  return `<a class="tcard" id="${esc(t.id)}" href="${esc(base)}templates/${esc(t.id)}.html" data-category="${esc(t.category)}" data-packs="${esc(t.pack_ids.join(" "))}" data-scheduled="${t.schedule ? "true" : "false"}" data-search="${esc(searchText(t))}">
            <span class="tcard-title">${esc(t.title)}</span>
            <span class="tcard-foot">${icos(t.works_with)}${t.schedule ? `<span class="sched">${SVG.repeat}${esc(t.schedule_label)}</span>` : ""}</span>
          </a>`;
}

function renderTemplatesPage() {
  const c = pages.templates;
  const featured = library.templates.filter((t) => t.first_task_eligible).slice(0, 12);
  const chips = [`<button class="chip" type="button" data-cat="all" aria-pressed="true">All</button>`]
    .concat(library.categories.map((k) => `<button class="chip" type="button" data-cat="${esc(k.id)}" aria-pressed="false">${esc(k.label)}</button>`))
    .join("\n          ");
  const packOptions = [`<option value="all">${esc(c.forAll)}</option>`].concat(Object.entries(c.packLabels).map(([id, l]) => `<option value="${esc(id)}">${esc(l)}</option>`)).join("");
  const sections = library.categories.map((k) => {
    const items = library.templates.filter((t) => t.category === k.id);
    return `
      <section class="pg-section" data-section="${esc(k.id)}">
        <div class="pg-section-head">
          <h2><span class="cat-ico" aria-hidden="true">${CATEGORY_GLYPH[k.id] ?? ""}</span>${esc(k.label)} <span class="count">${items.length}</span></h2>
          <a href="#" data-see-all="${esc(k.id)}">${esc(c.seeAll)} →</a>
        </div>
        <div class="card-grid">
          ${items.map((t) => card(t)).join("\n          ")}
        </div>
      </section>`;
  }).join("");
  const body = `
    <div class="wrap">
      <div class="pg-intro">
        <span class="eyebrow eyebrow-dot">${esc(pages.templates.featuredLabel === "Featured" ? "Template library" : c.featuredLabel)}</span>
        <h1 class="h1">${esc(c.headline)}</h1>
        <p class="lede">${esc(c.lede)}</p>
      </div>
      <label class="pg-search">${SVG.search}<input id="q" type="search" placeholder="${esc(c.searchPlaceholder)}" aria-label="${esc(c.searchPlaceholder)}"></label>
      <div class="pg-chips" role="group" aria-label="Category">
          ${chips}
      </div>
      <div class="pg-controls">
        <label class="pg-select-wrap">${esc(c.forLabel)} <select id="pack" aria-label="Filter by pack">${packOptions}</select>${SVG.chevron.replace('viewBox', 'width="12" height="12" viewBox')}</label>
        <button class="chip" type="button" id="scheduled" aria-pressed="false">${SVG.repeat}${esc(c.scheduledLabel)}</button>
        <span class="pg-status" id="status"></span>
      </div>
      <section class="pg-section" data-section="featured" id="featured">
        <div class="pg-section-head"><h2>${esc(c.featuredLabel)}</h2></div>
        <div class="card-grid">
          ${featured.map((t) => card(t).replace(`id="${t.id}"`, `id="featured-${t.id}"`)).join("\n          ")}
        </div>
      </section>${sections}
      <p class="pg-empty" id="empty" hidden>No template matches. Try another search or category.</p>
    </div>`;
  const bodyScript = `
  <script>
  (function () {
    var st = { cat: "all", pack: "all", sched: false, q: "" };
    var cards = [].slice.call(document.querySelectorAll(".tcard"));
    var sections = [].slice.call(document.querySelectorAll(".pg-section"));
    var status = document.getElementById("status"), empty = document.getElementById("empty");
    function match(c) {
      return (st.cat === "all" || c.dataset.category === st.cat)
        && (st.pack === "all" || c.dataset.packs.split(" ").indexOf(st.pack) !== -1)
        && (!st.sched || c.dataset.scheduled === "true")
        && (!st.q || c.dataset.search.indexOf(st.q) !== -1);
    }
    function apply() {
      var total = 0;
      cards.forEach(function (c) { var ok = match(c); c.hidden = !ok; });
      sections.forEach(function (s) {
        var id = s.dataset.section;
        var visible = [].slice.call(s.querySelectorAll(".tcard")).filter(function (c) { return !c.hidden; }).length;
        var filtering = st.cat !== "all" || st.pack !== "all" || st.sched || st.q;
        if (id === "featured") { s.hidden = filtering || visible === 0; }
        else { s.hidden = visible === 0 || (st.cat !== "all" && st.cat !== id); if (!s.hidden) total += visible; }
      });
      var filtering = st.cat !== "all" || st.pack !== "all" || st.sched || st.q;
      status.textContent = filtering ? total + " template" + (total === 1 ? "" : "s") : "";
      empty.hidden = total !== 0;
    }
    function setCat(cat) {
      st.cat = cat;
      document.querySelectorAll("[data-cat]").forEach(function (b) { b.setAttribute("aria-pressed", b.dataset.cat === cat ? "true" : "false"); });
      apply();
    }
    document.querySelectorAll("[data-cat]").forEach(function (b) { b.addEventListener("click", function () { setCat(b.dataset.cat); }); });
    document.querySelectorAll("[data-see-all]").forEach(function (a) { a.addEventListener("click", function (e) { e.preventDefault(); setCat(a.dataset.seeAll); window.scrollTo({ top: 0, behavior: "smooth" }); }); });
    document.getElementById("pack").addEventListener("change", function (e) { st.pack = e.target.value; apply(); });
    document.getElementById("scheduled").addEventListener("click", function () { st.sched = !st.sched; this.setAttribute("aria-pressed", st.sched ? "true" : "false"); apply(); });
    document.getElementById("q").addEventListener("input", function (e) { st.q = e.target.value.trim().toLowerCase(); apply(); });
    var params = new URLSearchParams(location.search);
    if (params.get("category")) setCat(params.get("category"));
  })();
  </script>`;
  return shell({ meta: c.meta, body, current: "templates.html", bodyScript });
}

function renderDetailPage(t) {
  const c = pages.templates;
  const base = "../";
  const related = library.templates.filter((r) => r.id !== t.id && r.category === t.category).concat(library.templates.filter((r) => r.id !== t.id && r.category !== t.category && r.pack_ids.some((p) => t.pack_ids.includes(p)))).slice(0, 6);
  const tags = [catLabel(t.category), ...t.audience.map((a) => a.replaceAll("-", " ")), ...t.pack_ids.map((p) => c.packLabels[p] ?? p)];
  const approvals = t.required_approvals.length ? t.required_approvals.map((a) => a.replaceAll("_", " ")).join(", ") : "none";
  const body = `
    <div class="wrap detail">
      <div>
        <a class="back" href="${base}templates.html">${SVG.back}${esc(c.backLabel)}</a>
        <div class="detail-title">
          <span class="eyebrow eyebrow-dot">${esc(catLabel(t.category))}</span>
          <h1 class="h2" style="margin-top:14px">${esc(t.title)}</h1>
          <p>${esc(t.tagline)}</p>
        </div>
        <div class="tags">${tags.map((x) => `<span class="tag">${esc(x)}</span>`).join("")}${t.schedule ? `<span class="tag">${esc(t.schedule_label)}</span>` : ""}</div>
        <span class="label eyebrow eyebrow-muted">${esc(c.promptLabel)}</span>
        <div class="prompt">${promptHtml(t)}</div>
        <span class="label eyebrow eyebrow-muted">${esc(c.worksWithLabel)}</span>
        <div class="works">${worksTags(t.works_with, base)}</div>
        <div class="actions">
          <a class="pg-btn pg-btn-dark" href="${base}download.html#template=${esc(t.id)}">${SVG.pencil}${esc(c.useLabel)}</a>
          <a class="pg-btn" href="${base}download.html#template=${esc(t.id)}&amp;mode=workflow">${SVG.repeat}${esc(c.saveLabel)}</a>
        </div>
        <div class="gov">
          <div><span class="eyebrow">${esc(c.governanceLabel)}</span><p>${esc(c.effectLabels[t.effect_class] ?? t.effect_class)}</p></div>
          <div><span class="eyebrow">Run details</span><p>Agent <strong>${esc(t.roster_default)}</strong> · Approvals <strong>${esc(approvals)}</strong> · Output <strong>${esc(t.output.artifact.replaceAll("_", " "))}</strong> with a receipt${t.schedule ? ` · <strong>${esc(t.schedule_label)}</strong>` : ""}</p></div>
        </div>
      </div>
      <aside class="related">
        <span class="eyebrow eyebrow-muted">${esc(c.relatedLabel)}</span>
        <ul>${related.map((r) => `<li><a href="${esc(r.id)}.html" title="${esc(r.title)}">${esc(r.title)}</a></li>`).join("")}</ul>
      </aside>
    </div>`;
  return shell({ meta: { title: `${t.title} | ${pages.publicName}`, description: t.tagline }, body, base, current: "templates.html" });
}

// ------------------------------------------------------------------ pricing
function renderPricingPage() {
  const c = pages.pricing;
  const plans = c.tiers.map((tier) => {
    const v0 = tier.variants[0];
    const seg = tier.variants.length > 1
      ? `<div class="seg" role="group" aria-label="${esc(tier.name)} tier">${tier.variants.map((v, i) => `<button type="button" data-plan="${esc(tier.id)}" data-variant="${esc(v.id)}" data-monthly="${v.monthly}" data-unit="${esc(v.unit)}" data-credits="${esc(v.credits)}" aria-pressed="${i === 0 ? "true" : "false"}">${esc(v.label)}</button>`).join("")}</div>`
      : "";
    return `
        <article class="plan${tier.highlight ? " plan-highlight" : ""}" id="plan-${esc(tier.id)}" data-monthly="${v0.monthly}" data-unit="${esc(v0.unit)}">
          <span class="plan-ico" aria-hidden="true">${SVG[tier.icon] ?? ""}</span>
          <h2>${esc(tier.name)}</h2>
          <p class="sub">${esc(tier.subline)}</p>
          <div class="price"><span data-price>$${v0.monthly}</span><small data-unit>${esc(v0.unit)}</small></div>
          <p class="price-note" data-note></p>
          ${seg}
          <p class="includes">${esc(tier.includesLabel)}</p>
          <ul class="feat">${tier.features.map((f, i) => `<li${i === 0 && tier.variants.length > 1 ? ' data-credits-line' : ""}>${esc(i === 0 && tier.variants.length > 1 ? v0.credits : f)}</li>`).join("")}</ul>
          ${`<a class="pg-btn ${tier.highlight ? "pg-btn-dark" : "pg-btn-light"}" href="${esc(tier.cta.href)}"${tier.cta.available === false ? ' aria-disabled="true" data-state="unavailable"' : ""}>${esc(tier.cta.label)}</a>`}
        </article>`;
  }).join("");
  const faq = c.faq.map((f) => `<div><h3>${esc(f.q)}</h3><p>${esc(f.a)}</p></div>`).join("");
  const body = `
    <div class="wrap">
      <div class="pg-intro">
        <span class="eyebrow eyebrow-dot">Plans</span>
        <h1 class="h1">${esc(c.headline)}</h1>
        <p class="lede">${esc(c.lede)}</p>
        <p class="note" id="pricing-availability" data-state="${c.tiers.some((tier) => tier.cta.available === false) ? "unavailable" : "available"}">${esc(c.preview)}</p>
        <div class="billing" role="group" aria-label="Billing period">
          <button type="button" data-billing="monthly" aria-pressed="true">${esc(c.billing.monthly)}</button>
          <button type="button" data-billing="annual" aria-pressed="false">${esc(c.billing.annual)} <span class="save">${esc(c.billing.save)}</span></button>
        </div>
      </div>
      <div class="plans">${plans}
      </div>
      <div class="faq">${faq}</div>
    </div>`;
  const bodyScript = `
  <script>
  (function () {
    var annual = false;
    function paint(plan) {
      var m = Number(plan.dataset.monthly), unit = plan.dataset.unit;
      var price = annual && m > 0 ? Math.round(m * 10 / 12) : m;
      plan.querySelector("[data-price]").textContent = "$" + price;
      plan.querySelector("[data-unit]").textContent = unit;
      plan.querySelector("[data-note]").textContent = annual && m > 0 ? "billed annually" : "";
    }
    var plans = [].slice.call(document.querySelectorAll(".plan"));
    document.querySelectorAll("[data-billing]").forEach(function (b) {
      b.addEventListener("click", function () {
        annual = b.dataset.billing === "annual";
        document.querySelectorAll("[data-billing]").forEach(function (x) { x.setAttribute("aria-pressed", x === b ? "true" : "false"); });
        plans.forEach(paint);
      });
    });
    document.querySelectorAll("[data-variant]").forEach(function (b) {
      b.addEventListener("click", function () {
        var plan = document.getElementById("plan-" + b.dataset.plan);
        plan.querySelectorAll("[data-variant]").forEach(function (x) { x.setAttribute("aria-pressed", x === b ? "true" : "false"); });
        plan.dataset.monthly = b.dataset.monthly; plan.dataset.unit = b.dataset.unit;
        var line = plan.querySelector("[data-credits-line]"); if (line) line.textContent = b.dataset.credits;
        paint(plan);
      });
    });
  })();
  </script>`;
  return shell({ meta: c.meta, body, current: "pricing.html", bodyScript });
}

// ----------------------------------------------------------------- download
const FIG = {
  dmg: `<svg viewBox="0 0 260 120" xmlns="http://www.w3.org/2000/svg"><rect x="20" y="18" width="220" height="22" rx="6" fill="#fff" stroke="#ded7cb"/><rect x="214" y="22" width="20" height="14" rx="4" fill="#dfeee6"/><rect x="78" y="52" width="160" height="40" rx="8" fill="#fff" stroke="#ded7cb"/><rect x="88" y="60" width="18" height="24" rx="3" fill="#efeae1" stroke="#c9c1b3"/><rect x="114" y="62" width="70" height="7" rx="3" fill="#16211d"/><rect x="114" y="75" width="96" height="6" rx="3" fill="#c9c1b3"/></svg>`,
  install: `<svg viewBox="0 0 260 120" xmlns="http://www.w3.org/2000/svg"><rect x="24" y="24" width="72" height="72" rx="18" fill="#fff" stroke="#ded7cb"/><g transform="translate(60 60) rotate(45)"><rect x="-16" y="-3" width="32" height="6" fill="#16211d"/><rect x="-3" y="-16" width="6" height="32" fill="#16211d"/></g><path d="M104 60h44" stroke="#c9c1b3" stroke-width="2" stroke-dasharray="4 4"/><path d="M144 54l8 6-8 6" fill="none" stroke="#c9c1b3" stroke-width="2"/><rect x="160" y="24" width="72" height="72" rx="18" fill="#efeae1" stroke="#ded7cb"/><rect x="180" y="52" width="32" height="24" rx="4" fill="#fff" stroke="#c9c1b3"/><rect x="180" y="46" width="14" height="8" rx="2" fill="#c9c1b3"/></svg>`,
  spotlight: `<svg viewBox="0 0 260 120" xmlns="http://www.w3.org/2000/svg"><rect x="30" y="20" width="200" height="26" rx="8" fill="#fff" stroke="#ded7cb"/><circle cx="46" cy="33" r="5" fill="none" stroke="#7a7a7a" stroke-width="2"/><rect x="58" y="29" width="74" height="8" rx="3" fill="#16211d"/><rect x="30" y="54" width="200" height="44" rx="8" fill="#fff" stroke="#ded7cb"/><rect x="38" y="62" width="184" height="28" rx="6" fill="#1b5e3f"/><g transform="translate(52 76) rotate(45)"><rect x="-6" y="-1.2" width="12" height="2.4" fill="#fff"/><rect x="-1.2" y="-6" width="2.4" height="12" fill="#fff"/></g><rect x="66" y="72" width="60" height="8" rx="3" fill="#fff"/><rect x="180" y="73" width="34" height="6" rx="3" fill="#bfe3cf"/></svg>`,
};

function renderDownloadPage() {
  const c = pages.download;
  const published = manifest.published === true && typeof manifest.file === "string";
  const href = published ? `downloads/${manifest.file}` : "#";
  const mb = published ? `${(manifest.size_bytes / 1048576).toFixed(0)} MB` : "";
  const intro = published
    ? `<span class="eyebrow eyebrow-dot">${esc(c.badgeStarted)}</span>
        <h1 class="h1">${esc(c.headlineStarted)}</h1>
        <div class="dl-line"><span>${esc(c.didntStart)}</span><a class="pg-btn" id="dl-button" href="${esc(href)}" download data-state="published">${esc(c.manualLabel)} ${SVG.chevron}</a></div>
        <p class="dl-facts">Version ${esc(manifest.version)} · ${esc(mb)} · ${esc(c.platform)} · SHA-256 <code>${esc(String(manifest.sha256).slice(0, 12))}…</code></p>
        ${manifest.notarized ? "" : `<p class="dl-note">${esc(c.unsignedNote)}</p>`}`
    : `<span class="eyebrow eyebrow-dot eyebrow-muted">${esc(c.badgePending)}</span>
        <h1 class="h1">${esc(c.headlinePending)}</h1>
        <div class="dl-line"><a class="pg-btn pg-btn-dark pg-btn-lg" id="dl-button" href="#" aria-disabled="true" data-state="unpublished">${esc(c.pendingLabel)}</a></div>
        <p class="dl-facts">${esc(c.platform)}</p>
        <p class="dl-note">${esc(c.pendingNote)}</p>`;
  const steps = c.steps.map((s, i) => `
        <div class="step">
          <div class="fig" aria-hidden="true">${FIG[s.figure] ?? ""}</div>
          <span class="step-n">Step ${i + 1}</span>
          <h3>${esc(s.title)}</h3>
          <p>${esc(s.text)}</p>
        </div>`).join("");
  const alts = c.alternatives.map((a) => `<a class="alt" href="${esc(a.href)}"><strong>${esc(a.title)}</strong><span>${esc(a.text)}</span></a>`).join("");
  const titles = Object.fromEntries(library.templates.map((t) => [t.id, t.title]));
  const body = `
    <div class="wrap">
      <div class="dl-intro">
        ${intro}
        <div class="dl-banner" id="dl-template-banner" hidden></div>
      </div>
      ${published ? "" : `<p class="dl-note">${esc(c.stepsPendingNote)}</p>`}
      <div class="steps">${steps}
      </div>
      <div class="alts">${alts}</div>
    </div>`;
  const bodyScript = `
  <script id="template-titles" type="application/json">${JSON.stringify(titles)}</script>
  <script>
  (function () {
    var titles = JSON.parse(document.getElementById("template-titles").textContent);
    var params = new URLSearchParams(location.hash.replace(/^#/, ""));
    var tid = params.get("template"), banner = document.getElementById("dl-template-banner");
    if (tid && titles[tid]) {
      banner.textContent = "After installing, open Templates and pick \\u201c" + titles[tid] + "\\u201d to " + (params.get("mode") === "workflow" ? "save it as a scheduled workflow." : "run it once.");
      banner.hidden = false;
    }
    var b = document.getElementById("dl-button");
    function start() { if (b.dataset.state === "published" && !sessionStorage.getItem("cos-dl")) { try { sessionStorage.setItem("cos-dl", "1"); } catch (e) {} setTimeout(function () { b.click(); }, 700); } }
    fetch("downloads/manifest.json", { cache: "no-store" }).then(function (r) { return r.ok ? r.json() : null; }).then(function (m) {
      if (m && m.published === true && typeof m.file === "string" && b.dataset.state !== "published") {
        b.href = "downloads/" + m.file; b.setAttribute("download", ""); b.removeAttribute("aria-disabled"); b.dataset.state = "published";
        b.textContent = ${JSON.stringify(c.manualLabel)};
      }
      start();
    }).catch(start);
  })();
  </script>`;
  return shell({ meta: c.meta, body, current: "download.html", bodyScript });
}

export const OUTPUTS = {
  "templates.html": renderTemplatesPage,
  "pricing.html": renderPricingPage,
  "download.html": renderDownloadPage,
};
for (const t of library.templates) OUTPUTS[`templates/${t.id}.html`] = () => renderDetailPage(t);

const invokedDirectly = process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (invokedDirectly) {
  const check = process.argv.includes("--check");
  const stale = [];
  mkdirSync(resolve(webRoot, "templates"), { recursive: true });
  for (const [name, render] of Object.entries(OUTPUTS)) {
    const target = resolve(webRoot, name);
    const html = render();
    if (check) {
      let current = "";
      try { current = readFileSync(target, "utf8"); } catch { current = ""; }
      if (current !== html) stale.push(name);
    } else {
      writeFileSync(target, html);
    }
  }
  if (check && stale.length) {
    console.error(`stale generated pages (${stale.length}): ${stale.slice(0, 5).join(", ")}${stale.length > 5 ? ", …" : ""} (run node web_interface/company-os-site/render-pages.mjs)`);
    process.exit(1);
  }
  if (!check) console.log(`wrote ${Object.keys(OUTPUTS).length} pages under web_interface/`);
}
