/* ═══════════════════════════════════════════════════════════════════════════
   SENTINEL — main.js v3 (supermemory structure, Sentinel brand)
   ═══════════════════════════════════════════════════════════════════════════ */

const REDUCED = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

/* ─── Mobile menu ─────────────────────────────────────────────────────────── */
const burger = document.getElementById("burger");
const navMobile = document.getElementById("navMobile");
burger?.addEventListener("click", () => {
  const open = navMobile.classList.toggle("open");
  burger.setAttribute("aria-expanded", open);
});
navMobile
  ?.querySelectorAll("a")
  .forEach((a) => a.addEventListener("click", () => navMobile.classList.remove("open")));

/* ─── Copy button ─────────────────────────────────────────────────────────── */
const copyBtn = document.getElementById("copyBtn");
copyBtn?.addEventListener("click", () => {
  navigator.clipboard.writeText(document.getElementById("scoreCmd").textContent).then(() => {
    copyBtn.textContent = "Copied";
    setTimeout(() => (copyBtn.textContent = "Copy"), 2000);
  });
});

/* ─── Ticker duplication ──────────────────────────────────────────────────── */
const ticker = document.getElementById("tickerInner");
if (ticker) ticker.innerHTML += ticker.innerHTML + ticker.innerHTML;

/* ─── Scroll reveal ───────────────────────────────────────────────────────── */
const rObs = new IntersectionObserver(
  (es) =>
    es.forEach((e) => {
      if (e.isIntersecting) {
        e.target.classList.add("visible");
        rObs.unobserve(e.target);
      }
    }),
  { threshold: 0.08, rootMargin: "0px 0px -30px 0px" },
);
document.querySelectorAll(".reveal").forEach((el) => rObs.observe(el));

/* ─── Hero dot field (green) ──────────────────────────────────────────────── */
(() => {
  const cv = document.getElementById("heroDots");
  if (!cv) return;
  const ctx = cv.getContext("2d");
  let W,
    H,
    dots = [],
    t = 0;
  const GAP = 26;
  function setup() {
    const r = cv.parentElement.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    W = r.width;
    H = r.height;
    cv.width = W * dpr;
    cv.height = H * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    dots = [];
    for (let x = GAP / 2; x < W; x += GAP)
      for (let y = GAP / 2; y < H; y += GAP) dots.push({ x, y, p: Math.random() * Math.PI * 2 });
  }
  function frame() {
    t += 0.016;
    ctx.clearRect(0, 0, W, H);
    const cx = W / 2,
      cy = H * 0.34;
    for (const d of dots) {
      const dist = Math.hypot(d.x - cx, d.y - cy);
      const fall = Math.max(0, 1 - dist / (W * 0.55));
      const tw = REDUCED ? 0.5 : 0.5 + 0.5 * Math.sin(t * 1.4 + d.p);
      const a = fall * fall * 0.5 * tw;
      if (a < 0.02) continue;
      ctx.fillStyle = `rgba(150, 187, 42, ${a})`;
      ctx.fillRect(d.x, d.y, 2, 2);
    }
    if (!REDUCED) requestAnimationFrame(frame);
  }
  setup();
  frame();
  window.addEventListener("resize", () => {
    setup();
    if (REDUCED) frame();
  });
})();

const CATALOG = [
  {
    n: "01",
    name: "Verified history",
    kicker: "01 · EVIDENCE",
    title: "Build history from completed work",
    body: "Connect completion receipts and human corrections to stable agent and tool identities. Pilot validation will establish which evidence improves review decisions.",
    snip: "terminal receipt → verified outcome → reputation history",
  },
  {
    n: "02",
    name: "Explainable review",
    kicker: "02 · CONTEXT",
    title: "A score is one part of the decision",
    body: "Pair the native score with confidence, evidence maturity, and reason codes. A new subject remains a review candidate even with a positive score.",
    snip: "combinedScore: 35\nconfidence: 0.50\nevidenceStatus: thin_file\nwouldRoute: review (adapter recommendation)",
  },
  {
    n: "03",
    name: "Observation first",
    kicker: "03 · EVALUATE",
    title: "Compare with your existing policy",
    body: "Record advisory recommendations, measure their value, and retain existing authorization. Enabling enforcement requires a separate deliberate choice.",
    snip: "observe → compare → validate → choose approval policy",
  },
  {
    n: "04",
    name: "Infrastructure alongside",
    kicker: "04 · FIT",
    title: "Keep your existing security stack",
    body: "Sentinel focuses on verified operational outcomes over time. Gateways, firewalls, identity, and request guardrails keep their roles. Dedicated Cloudflare interoperability has not been built or verified.",
    snip: "your infrastructure + operational evidence + your policy",
  },
];
const catList = document.getElementById("catalogList");
const catDetail = document.getElementById("catalogDetail");
function selectCat(i) {
  const c = CATALOG[i];
  [...catList.children].forEach((el, j) => {
    el.classList.toggle("active", j === i);
    el.setAttribute("aria-selected", String(j === i));
  });
  catDetail.innerHTML = `<p class="kicker">${c.kicker}</p><h3>${c.title}</h3><p>${c.body}</p><div class="snippet"><pre>${c.snip}</pre></div>`;
}
if (catList && catDetail) {
  CATALOG.forEach((c, i) => {
    const b = document.createElement("button");
    b.className = "catalog-item";
    b.setAttribute("role", "tab");
    b.innerHTML = `<span class="num">${c.n}</span>${c.name}`;
    b.addEventListener("click", () => selectCat(i));
    catList.appendChild(b);
  });
  selectCat(0);
}
const examples = [
  "EXAMPLE  tool:acme:search:v1     score 35 · confidence 0.50 · thin_file → review",
  "EXAMPLE  agent:pilot-worker     score 32 · confidence 0.72 · established → normal",
  "EXAMPLE  tool:acme:export:v2    evidence unavailable → unavailable",
  "EXAMPLE  agent:pilot-reviewer   score -30 · developing → approval",
];
const termBody = document.getElementById("termBody");
if (termBody)
  examples.forEach((line) => {
    const row = document.createElement("div");
    row.className = "term-line";
    row.textContent = line;
    termBody.appendChild(row);
  });
document.querySelectorAll(".faq-q").forEach((q) =>
  q.addEventListener("click", () => {
    const open = q.parentElement.classList.toggle("open");
    q.setAttribute("aria-expanded", String(open));
  }),
);
