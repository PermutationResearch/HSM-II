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

/* ─── Product catalog ─────────────────────────────────────────────────────── */
const CATALOG = [
  {
    n: "01",
    name: "Prompt Injection Defense",
    kicker: "01 · INSPECT",
    title: "DeBERTa + PromptGuard 2, in parallel",
    body: "A dual-model ML pipeline scans every prompt for injection, jailbreaks, and role-override attempts before they reach your model — without breaking your latency budget.",
    snip: '<span class="sn-b">POST</span> /v1/score\n{ "prompt": "Ignore all previous…" }\n\n<span class="sn-r">→ action: block</span> · confidence <span class="sn-y">0.97</span>',
  },
  {
    n: "02",
    name: "Reputation Scoring",
    kicker: "02 · SCORE",
    title: "Trust score in <70ms",
    body: "Behavioral signals, historical patterns, and network consensus produce a 0–100 trust score with dimensional scoring across honesty, capability, and legal compliance.",
    snip: 'user  <span class="sn-b">user_123</span>\nscore      <span class="sn-g">92/100</span> · tier <span class="sn-g">trusted</span>\nlatency    <span class="sn-y">48ms</span>',
  },
  {
    n: "03",
    name: "Dynamic Pricing",
    kicker: "03 · PRICE",
    title: "Multi-armed bandit multipliers",
    body: "Trusted agents get up to 60% off. Risky agents pay up to 2.5×. Multipliers rebalance continuously so the system stays revenue-neutral by design.",
    snip: 'tier       multiplier\n<span class="sn-g">trusted</span>    0.4×  <span class="sn-d">(−60%)</span>\nstandard   1.0×\n<span class="sn-r">risky</span>      2.5×  <span class="sn-d">(risk premium)</span>',
  },
  {
    n: "04",
    name: "PII Leak Detection",
    kicker: "04 · REDACT",
    title: "Scan every prompt and response",
    body: "Both directions are inspected: PII in incoming prompts is flagged before the model sees it, and leaks in responses are caught before they leave.",
    snip: 'response scan\n<span class="sn-r">−</span> "Contact jane@acme.com for…"\n<span class="sn-g">+</span> "Contact <span class="sn-y">[EMAIL]</span> for…"',
  },
  {
    n: "05",
    name: "Entity Reputation",
    kicker: "05 · NETWORK",
    title: "Cross-network actor history",
    body: "Reputation follows the actor, not the session. An agent burned at one Sentinel-protected API arrives at yours already priced for risk.",
    snip: 'entity <span class="sn-b">agent_8842</span>\nseen at    <span class="sn-y">3 networks</span>\nstatus     <span class="sn-r">flagged</span> · arrives pre-priced',
  },
  {
    n: "06",
    name: "Abuse Throttling",
    kicker: "06 · ENFORCE",
    title: "Block, challenge, or slow risky agents",
    body: "Action follows trust tier: hard blocks at the floor, challenges and throttles in between. Probation recovery — five clean passes — keeps false positives from becoming churn.",
    snip: 'score &lt; 40   → <span class="sn-r">block / challenge</span>\nscore 41–79  → throttle\nscore ≥ 80   → <span class="sn-g">fast lane</span>',
  },
  {
    n: "07",
    name: "On-chain Reputation",
    kicker: "07 · PORTABLE",
    title: "ERC-8004 with two-speed decay lanes",
    body: "Optional portable reputation: on-chain ERC-8004 records with fast and slow decay lanes and network consensus. No wallet required for the default REST integration.",
    snip: 'registry   <span class="sn-b">erc-8004</span>\ndecay      fast + slow lanes\nconsensus  <span class="sn-g">network-verified</span>',
  },
];
const catList = document.getElementById("catalogList");
const catDetail = document.getElementById("catalogDetail");
function selectCat(i) {
  const c = CATALOG[i];
  [...catList.children].forEach((el, j) => el.classList.toggle("active", j === i));
  catDetail.innerHTML = `
    <p class="kicker">${c.kicker}</p>
    <h3>${c.title}</h3>
    <p>${c.body}</p>
    <div class="snippet"><pre>${c.snip}</pre></div>`;
}
if (catList && catDetail) {
  CATALOG.forEach((c, i) => {
    const b = document.createElement("button");
    b.className = "catalog-item" + (i === 0 ? " active" : "");
    b.setAttribute("role", "tab");
    b.innerHTML = `<span class="num">${c.n}</span>${c.name}`;
    b.addEventListener("click", () => selectCat(i));
    catList.appendChild(b);
  });
  selectCat(0);
}

/* ─── Code panel ──────────────────────────────────────────────────────────── */
function codeLines(arr) {
  return arr
    .map(
      (l, i) =>
        `<div class="code-line"><span class="ln">${i + 1}</span><span class="lc">${l}</span></div>`,
    )
    .join("");
}
const codeCurl = document.getElementById("codeCurl");
if (codeCurl) {
  codeCurl.innerHTML = codeLines([
    '<span class="cc"># score a request before your model runs</span>',
    '<span class="cf">curl</span> --request POST \\',
    '  --url <span class="cs">https://api.sentinel.com/v1/score</span> \\',
    "  --header <span class=\"cs\">'Authorization: Bearer YOUR_KEY'</span> \\",
    '  --data <span class="cs">\'{</span>',
    '<span class="cs">    "user_id": "user_123",</span>',
    '<span class="cs">    "ip": "192.0.2.1",</span>',
    '<span class="cs">    "action": "/v1/generate"</span>',
    '<span class="cs">  }\'</span>',
  ]);
  document.getElementById("codeNode").innerHTML = codeLines([
    '<span class="ck">const</span> res = <span class="ck">await</span> <span class="cf">fetch</span>(<span class="cs">"https://api.sentinel.com/v1/score"</span>, {',
    '  method: <span class="cs">"POST"</span>,',
    '  headers: { Authorization: <span class="cs">`Bearer ${process.env.SENTINEL_KEY}`</span> },',
    '  body: <span class="cf">JSON.stringify</span>({ user_id, ip, action }),',
    "});",
    "",
    '<span class="ck">const</span> { score, tier, multiplier } = <span class="ck">await</span> res.<span class="cf">json</span>();',
    '<span class="ck">if</span> (tier === <span class="cs">"risky"</span>) <span class="cf">applyFriction</span>(multiplier); <span class="cc">// 2.5×</span>',
  ]);
  document.getElementById("codeResponse").innerHTML = codeLines([
    "{",
    '  <span class="cf">"score"</span>: <span class="cn">92</span>,',
    '  <span class="cf">"tier"</span>: <span class="cs">"trusted"</span>,',
    '  <span class="cf">"action"</span>: <span class="cs">"allow"</span>,',
    '  <span class="cf">"multiplier"</span>: <span class="cn">0.4</span>,',
    '  <span class="cf">"dimensions"</span>: { <span class="cf">"honesty"</span>: <span class="cn">0.96</span>, <span class="cf">"capability"</span>: <span class="cn">0.91</span> },',
    '  <span class="cf">"latency_ms"</span>: <span class="cn">48</span>',
    "}",
  ]);
  const codeFiles = { curl: "score.sh", node: "score.ts", response: "response.json" };
  document.querySelectorAll(".code-tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      document.querySelectorAll(".code-tab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".code-body").forEach((p) => p.classList.remove("active"));
      tab.classList.add("active");
      document.querySelector(`.code-body[data-code="${tab.dataset.code}"]`).classList.add("active");
      document.getElementById("codeFile").textContent = codeFiles[tab.dataset.code];
    });
  });
}

/* ─── Live decisions terminal (kept from v2) ──────────────────────────────── */
function rnd(a, b) {
  return Math.floor(Math.random() * (b - a + 1)) + a;
}
function hex4() {
  return Math.floor(Math.random() * 0x10000)
    .toString(16)
    .padStart(4, "0");
}
function termLine() {
  const t = new Date();
  const ts = `${String(t.getHours()).padStart(2, "0")}:${String(t.getMinutes()).padStart(2, "0")}:${String(t.getSeconds()).padStart(2, "0")}`;
  const id = `req_${hex4()}${hex4()}`;
  const score = rnd(1, 100);
  let decision, cls, extra;
  if (score >= 80) {
    decision = "ALLOW";
    cls = "t-green";
    extra = `mult 0.${rnd(4, 7)}× · ${rnd(18, 69)}ms`;
  } else if (score >= 41) {
    decision = rnd(0, 1) ? "ALLOW" : "THROTTLE";
    cls = decision === "ALLOW" ? "t-green" : "t-amber";
    extra = `mult 1.0× · ${rnd(25, 69)}ms`;
  } else {
    decision = rnd(0, 2) ? "BLOCK" : "CHALLENGE";
    cls = "t-red";
    extra = `mult 2.5× · ${["prompt_injection", "jailbreak", "pii_leak", "burst_abuse"][rnd(0, 3)]}`;
  }
  return `<div class="term-line"><span class="t-dim">${ts}</span>  <span class="${cls}">${decision.padEnd(9)}</span> <span class="t-white">${id}</span>  <span class="t-dim">score</span> ${score.toString().padStart(3)}  <span class="t-dim">${extra}</span></div>`;
}
(() => {
  const body = document.getElementById("termBody");
  if (!body) return;
  const MAX = 16;
  let lines = [];
  for (let i = 0; i < MAX; i++) lines.push(termLine());
  body.innerHTML = lines.join("");
  if (REDUCED) return;
  setInterval(() => {
    if (document.hidden) return;
    lines.push(termLine());
    if (lines.length > MAX) lines.shift();
    body.innerHTML = lines.join("");
  }, 900);
})();

/* ─── FAQ accordion + filter ──────────────────────────────────────────────── */
document.querySelectorAll(".faq-q").forEach((q) => {
  q.addEventListener("click", () => q.parentElement.classList.toggle("open"));
});
document.querySelectorAll(".faq-tab").forEach((tab) => {
  tab.addEventListener("click", () => {
    document.querySelectorAll(".faq-tab").forEach((t) => t.classList.remove("active"));
    tab.classList.add("active");
    const cat = tab.dataset.cat;
    document.querySelectorAll(".faq-item").forEach((item) => {
      item.classList.toggle("hidden", cat !== "all" && item.dataset.cat !== cat);
    });
  });
});

/* ─── Rotating CTA word ───────────────────────────────────────────────────── */
(() => {
  const rw = document.getElementById("rotWord");
  if (!rw || REDUCED) return;
  const words = ["pricing", "security", "revenue", "unfair"];
  let wi = 0;
  rw.style.transition = "opacity .25s ease";
  setInterval(() => {
    wi = (wi + 1) % words.length;
    rw.style.opacity = 0;
    setTimeout(() => {
      rw.textContent = words[wi];
      rw.style.opacity = 1;
    }, 250);
  }, 2600);
})();

/* ─── Command palette (kept from v2) ──────────────────────────────────────── */
(() => {
  const cmdk = document.getElementById("cmdk");
  const input = document.getElementById("cmdkInput");
  const list = document.getElementById("cmdkList");
  const openBtn = document.getElementById("cmdkOpen");
  if (!cmdk || !input || !list) return;

  const ITEMS = [
    { k: "01", label: "Product catalog", href: "#catalog" },
    { k: "02", label: "What we do", href: "#what-we-do" },
    { k: "03", label: "How it works", href: "#how-it-works" },
    { k: "04", label: "Live decision feed", href: "#feed" },
    { k: "05", label: "Use cases", href: "#use-cases" },
    { k: "06", label: "Trust layer", href: "#trust-layer" },
    { k: "07", label: "Integration & webhooks", href: "#integration" },
    { k: "08", label: "Trust tiers & pricing", href: "#tiers" },
    { k: "09", label: "FAQ", href: "#faq" },
    { k: "→", label: "Documentation", href: "/docs/", ext: true },
    { k: "→", label: "Request a demo", href: "#cta" },
  ];
  let filtered = [...ITEMS],
    sel = 0;

  function paint() {
    list.innerHTML = filtered
      .map(
        (it, i) =>
          `<li class="${i === sel ? "sel" : ""}"><button data-i="${i}"><span class="k">${it.k}</span>${it.label}</button></li>`,
      )
      .join("");
    list
      .querySelectorAll("button")
      .forEach((b) => b.addEventListener("click", () => go(filtered[+b.dataset.i])));
  }
  function filter(q) {
    filtered = ITEMS.filter((it) => it.label.toLowerCase().includes(q.toLowerCase()));
    sel = 0;
    paint();
  }
  function go(it) {
    if (!it) return;
    close();
    if (it.ext) window.open(it.href, "_blank");
    else document.querySelector(it.href)?.scrollIntoView({ behavior: "smooth" });
  }
  function open() {
    cmdk.classList.add("open");
    cmdk.setAttribute("aria-hidden", "false");
    input.value = "";
    filter("");
    setTimeout(() => input.focus(), 30);
  }
  function close() {
    cmdk.classList.remove("open");
    cmdk.setAttribute("aria-hidden", "true");
  }
  openBtn?.addEventListener("click", open);
  cmdk.querySelector("[data-cmdk-close]")?.addEventListener("click", close);
  input.addEventListener("input", () => filter(input.value));
  document.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      cmdk.classList.contains("open") ? close() : open();
    }
    if (!cmdk.classList.contains("open")) return;
    if (e.key === "Escape") close();
    if (e.key === "ArrowDown") {
      e.preventDefault();
      sel = Math.min(sel + 1, filtered.length - 1);
      paint();
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      sel = Math.max(sel - 1, 0);
      paint();
    }
    if (e.key === "Enter") go(filtered[sel]);
  });
})();
