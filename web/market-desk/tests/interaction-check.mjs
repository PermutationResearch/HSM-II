import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright";

const PORT = 8124;
const BASE = `http://127.0.0.1:${PORT}`;
// Issuer identity comes only from Robinhood's official asset directory
// (official-stocks.mjs); the legacy issuers.json file is candidate evidence.
// The test supplies its own current directory snapshot holding exactly one
// deployment, the real IBM, so the fixture's IBM (a different contract) must
// be flagged from that snapshot alone: with RPC disabled the server never
// refreshes the directory, so `runtime/official-stocks.json` and its age are
// irrelevant and `proven_issuers` is exactly 1.
const REAL_IBM = "0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619";
const fixtureDir = mkdtempSync(join(tmpdir(), "issuers-"));
const issuerRegistryPath = join(fixtureDir, "issuers.json");
writeFileSync(issuerRegistryPath, JSON.stringify({ schema: "issuers/v1", issuers: [{ address: REAL_IBM, symbol: "IBM", name: "IBM • Robinhood Token", decimals: 18, block: 55_000_000, proved_at: 1_700_000_000 }] }));
const officialCatalogPath = join(fixtureDir, "official-stocks.json");
writeFileSync(officialCatalogPath, JSON.stringify({
  schema: "official-stocks/v1", source: "https://api.robinhood.com/rhj/assets", fetched_at: Math.floor(Date.now() / 1000),
  data: { assets: [{ id: "0x00000000000000000000000000000000c0d3fe37e35240d1a0f311a07e2b9fc4", tokenSymbol: "IBM", tokenName: "IBM • Robinhood Token", tokenDecimals: 18, status: "ASSET_STATUS_ACTIVE", isin: "US4592001014", currentMultiplier: "1.000000000000000000", pendingMultiplier: "", deployments: [{ contractAddress: REAL_IBM, chainId: 4663, networkName: "Robinhood Chain" }] }] },
}));
const server = spawn("node", ["server.mjs"], {
  cwd: new URL("..", import.meta.url).pathname,
  env: { ...process.env, PORT: String(PORT), RPC_DISABLED: "1", VERIFY_RATE_PER_MIN: "24", ISSUER_REGISTRY_PATH: issuerRegistryPath,
    OFFICIAL_STOCK_CACHE_PATH: officialCatalogPath, OFFICIAL_STOCK_SEED_PATH: "" },
  stdio: ["ignore", "pipe", "pipe"],
});

let serverErrors = "";
server.stderr.on("data", (chunk) => { serverErrors += chunk; });

async function waitForServer() {
  for (let attempt = 0; attempt < 50; attempt += 1) {
    try {
      const response = await fetch(BASE);
      if (response.ok) return;
    } catch {
      // Server is still starting.
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`server did not start: ${serverErrors}`);
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

let browser;
try {
  await waitForServer();
  const status = await fetch(`${BASE}/api/status`).then((response) => response.json());
  assert(status.chain_id === 4663, "API returned the wrong chain id");
  assert(status.datasets.chain_head === "unavailable", "disabled RPC should report an unavailable chain head");
  assert(status.datasets.tape === "snapshot", "disabled RPC should serve a snapshot-only tape");
  assert(status.sampling.exhaustive === false, "status must never claim exhaustive block coverage");
  assert(status.sampling.coverage === null, "coverage must be null before any head is observed");
  assert(status.sampling.blocks_indexed === 0, "disabled RPC must not report indexed blocks");
  const tape = await fetch(`${BASE}/api/tape`).then((response) => response.json());
  assert(tape.length >= 100, "API did not serve the snapshot fallback tape");

  // Guard: the policy is the enforced boundary for attacker-controlled chain
  // strings, so it must be present on every response and must actually be
  // restrictive. Directives are asserted individually: a policy that merely
  // exists but allows 'unsafe-inline' would pass a presence check.
  for (const path of ["/", "/app.js", "/style.css", "/api/status", "/missing"]) {
    const headers = (await fetch(`${BASE}${path}`)).headers;
    const policy = headers.get("content-security-policy");
    assert(policy, `no CSP on ${path}`);
    assert(headers.get("x-content-type-options") === "nosniff", `no nosniff on ${path}`);
  }
  const policy = (await fetch(BASE)).headers.get("content-security-policy");
  for (const directive of [
    "default-src 'none'",
    "script-src 'self'",
    "object-src 'none'",
    "base-uri 'none'",
    "frame-ancestors 'none'",
    "connect-src 'self'",
  ]) {
    assert(policy.includes(directive), `CSP is missing "${directive}": ${policy}`);
  }
  assert(!/unsafe-inline|unsafe-eval/.test(policy), `CSP must not allow unsafe-inline/eval: ${policy}`);
  assert(!/\bscript-src[^;]*\*/.test(policy), `CSP must not wildcard script-src: ${policy}`);

  // --- /verify human pages (before the API block below exhausts the shared per-client limit) ---
  // Guard: a ticker claimed by a proven issuer flags every other claimant,
  // even one this process has never seen trade, and survives restarts.
  const fakeIbm = await fetch(`${BASE}/api/verify/0xade76ad1f5249e7d90a04837568ebf386f0ac201`).then((response) => response.json());
  assert(fakeIbm.verdict === "impersonation-risk" && fakeIbm.ticker.shared_by === 2 && typeof fakeIbm.ticker.dominant === "boolean",
    `fixture IBM beside a remembered issuer must be impersonation-risk, got ${JSON.stringify({ verdict: fakeIbm.verdict, ticker: fakeIbm.ticker })}`);
  const status0 = await fetch(`${BASE}/api/status`).then((response) => response.json());
  assert(status0.verify.proven_issuers === 1 && status0.verify.official_catalog.state === "current" && status0.verify.issuer_registry === "file",
    `status must report the one-issuer official directory and the file registry, got ${JSON.stringify({ proven_issuers: status0.verify.proven_issuers, catalog: status0.verify.official_catalog.state, registry: status0.verify.issuer_registry })}`);

  const verifyPage = await fetch(`${BASE}/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619`);
  assert(verifyPage.status === 200 && /text\/html/.test(verifyPage.headers.get("content-type")), "verify page must be HTML");
  const verifyHtml = await verifyPage.text();
  assert(/<h1 hidden>(Verified equity|Verified stablecoin|Impersonation risk|Unverified)<\/h1>/.test(verifyHtml) && /class="hero-badge/.test(verifyHtml), "page must show a verdict heading and badge");
  assert(!/<script(?![^>]*\ssrc="\/shell\.js")/i.test(verifyHtml) && !/\sstyle=|\son[a-z]+=/i.test(verifyHtml), "verify page must carry no inline script, style, or handler; only the shared shell");
  assert(/<link rel="stylesheet" href="\/verify.css">/.test(verifyHtml), "page must use the external stylesheet");
  assert(/class="taskbar"/.test(verifyHtml) && /class="desktop-icons"/.test(verifyHtml), "verify page must carry the shared desktop + taskbar");
  const css = await fetch(`${BASE}/verify.css`); assert(css.status === 200 && /text\/css/.test(css.headers.get("content-type")), "verify.css must be served");
  const lookup = await fetch(`${BASE}/verify`); assert(lookup.status === 200 && /<form class="lookup"/.test(await lookup.text()), "lookup page must render a form");
  const redirect = await fetch(`${BASE}/verify?address=0x980DCF6766FA79F5CF0C4AADB3AB477FF15A9619`, { redirect: "manual" });
  assert(redirect.status === 302 && redirect.headers.get("location") === "/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619", "form submit must redirect to the canonical lowercase page");
  const badForm = await fetch(`${BASE}/verify?address=nope`); assert(badForm.status === 400, "bad form input must be 400");
  assert(/form-action 'self'/.test(policy), "CSP must allow the same-origin lookup form and nothing else");
  assert(!/form-action '\*'|form-action http/.test(policy), "form-action must stay same-origin");

  // --- /api/verify: contract, batch, badge, CORS, limits (offline: no probes) ---
  const v = await fetch(`${BASE}/api/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619`);
  assert(v.status === 200, `verify single returned ${v.status}`);
  assert(v.headers.get("access-control-allow-origin") === "*", "verify must be callable cross-origin");
  const verdict = await v.json();
  // Deliberate extensions to the route payload, in order: `pools` (2026-09-05,
  // per-pool trade distribution beside the verdict; additive, the composer's
  // own key set is frozen separately in verify.test.mjs).
  const ROUTE_KEYS = ["schema","token","symbol","name","decimals","verdict","identity","ticker","price","canonicality_of_last_trade","seen_trading","trust_note","generated_at","cache_ttl_seconds","probe","pools","snapshot","oracle_snapshot"].sort();
  assert(JSON.stringify(Object.keys(verdict).sort()) === JSON.stringify(ROUTE_KEYS), `verify/v1 route keys drifted: ${Object.keys(verdict).sort()}`);
  assert(verdict.schema === "verify/v1" && ["disabled", "cached"].includes(verdict.probe), `offline verdict must be disabled or cached, got ${verdict.probe}`);
  assert(typeof verdict.pools?.count === "number" && Array.isArray(verdict.pools.listed), "verdict must carry the per-pool distribution (empty offline)");
  const treasury = await fetch(`${BASE}/api/treasury`).then((r) => r.json());
  assert(treasury.schema === "treasury/v1" && treasury.configured === false && treasury.probe === "disabled" && Array.isArray(treasury.config_errors), "treasury endpoint must report unconfigured offline");
  const verifyStatus = (await fetch(`${BASE}/api/status`).then((r) => r.json())).verify;
  assert(verifyStatus.live_probes === 0, `offline server must never probe the chain, but live_probes=${verifyStatus.live_probes}`);
  assert(["verified-equity","verified-stablecoin","impersonation-risk","unverified"].includes(verdict.verdict), "unknown verdict vocabulary");
  const bad = await fetch(`${BASE}/api/verify/0x1234`);
  assert(bad.status === 400, "malformed address must be 400");
  const batch = await fetch(`${BASE}/api/verify?addresses=0x${"a".repeat(40)},0x${"b".repeat(40)},0x${"a".repeat(40)}`).then((r) => r.json());
  assert(batch.schema === "verify/v1-batch" && Object.keys(batch.results).length === 2, "batch must dedupe and return one verdict per address");
  const tooMany = await fetch(`${BASE}/api/verify?addresses=${Array.from({ length: 26 }, (_, i) => "0x" + String(i).padStart(40, "0")).join(",")}`);
  assert(tooMany.status === 400, "batch above the cap must be refused");
  const badge = await fetch(`${BASE}/api/verify/0x980dcf6766fa79f5cf0c4aadb3ab477ff15a9619/badge.svg`);
  assert(badge.status === 200 && /image\/svg\+xml/.test(badge.headers.get("content-type")), "badge must be SVG");
  assert(/max-age=60/.test(badge.headers.get("cache-control")), "badge must be cacheable");
  const svg = await badge.text();
  assert(svg.startsWith("<svg") && svg.endsWith("</svg>") && !/<script/i.test(svg), "badge must be a plain SVG");

  // Guard: responses must be compressed when the client accepts it. Measured at
  // 378,503 -> 59,433 bytes on /api/tape, so this is not a micro-optimisation.
  const plain = await fetch(`${BASE}/api/tape`, { headers: { "accept-encoding": "identity" } });
  const plainBytes = (await plain.arrayBuffer()).byteLength;
  const packed = await fetch(`${BASE}/api/tape`, { headers: { "accept-encoding": "gzip" } });
  assert(packed.headers.get("content-encoding") === "gzip",
    `tape response was not gzipped (content-encoding: ${packed.headers.get("content-encoding")})`);
  const packedBytes = Number(packed.headers.get("content-length"));
  assert(packedBytes > 0 && packedBytes < plainBytes / 2,
    `gzip saved too little: ${plainBytes} -> ${packedBytes} bytes`);
  assert((packed.headers.get("vary") || "").toLowerCase().includes("accept-encoding"),
    "compressed response must vary on accept-encoding");

  const hello = await new Promise((resolve, reject) => {
    const socket = new WebSocket(`ws://127.0.0.1:${PORT}/ws`);
    const timeout = setTimeout(() => reject(new Error("local websocket hello timed out")), 3_000);
    socket.addEventListener("message", (event) => {
      clearTimeout(timeout);
      socket.close();
      resolve(JSON.parse(String(event.data)));
    }, { once: true });
    socket.addEventListener("error", () => reject(new Error("local websocket failed")), { once: true });
  });
  assert(hello.type === "hello", "local websocket did not send its hello envelope");

  browser = await chromium.launch({ headless: true });

  const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
  const errors = [];
  page.on("console", (message) => { if (message.type() === "error") errors.push(message.text()); });
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto(BASE, { waitUntil: "networkidle" });
  await page.waitForSelector("#tape-body tr");
  await page.locator("#readout", { hasText: "offline snapshot" }).waitFor();

  assert(await page.locator("#tape-body tr").count() >= 100, "desktop tape did not render the captured depth");
  assert((await page.locator("#readout").innerText()).includes("offline snapshot"), "offline status was not rendered");

  // Guard: a capped table must state what it is not showing.
  const capped = await page.locator("#tape-count").innerText();
  const shown = await page.locator("#tape-body tr").count();
  const match = capped.match(/showing ([\d,]+) of ([\d,]+)/);
  assert(match, `tape count did not report "showing X of Y": ${JSON.stringify(capped)}`);
  const [, shownText, totalText] = match;
  const reportedShown = Number(shownText.replace(/,/g, ""));
  const reportedTotal = Number(totalText.replace(/,/g, ""));
  assert(reportedShown === shown, `count says ${reportedShown} rows, table rendered ${shown}`);
  assert(reportedTotal > reportedShown,
    `capped view must report a larger total than it shows (${reportedTotal} vs ${reportedShown})`);

  // --- Windows 98 shell: window chrome, taskbar clock, Start menu, minimize ---
  assert(await page.locator("#tape-window.window .title-bar").count() === 1, "tape must sit inside a Win98 window with a title bar");
  assert(await page.locator("#tape-window .window-body.console #tape-body").count() === 1, "tape body must be inside the console window body");
  assert(await page.locator(".taskbar .tray #clock").count() === 1, "clock must live in the taskbar tray");
  assert(await page.locator("#start-menu").isHidden(), "Start menu closed by default");
  await page.locator("#start-button").click();
  assert(await page.locator("#start-menu").isVisible(), "Start menu opens");
  await page.keyboard.press("Escape");
  assert(await page.locator("#start-menu").isHidden(), "Start menu closes on Escape");
  await page.locator('#tape-window [data-win="min"]').click();
  assert(await page.locator("#tape-window .window-body").isHidden(), "minimize hides the window body");
  await page.locator('#tape-window [data-win="min"]').click();
  assert(await page.locator("#tape-window .window-body").isVisible(), "minimize again restores it");
  const shellCss = await fetch(`${BASE}/win98.css`); assert(shellCss.status === 200 && /text\/css/.test(shellCss.headers.get("content-type")), "win98.css must be served");
  const shellJs = await fetch(`${BASE}/shell.js`); assert(shellJs.status === 200 && /javascript/.test(shellJs.headers.get("content-type")), "shell.js must be served");
  for (const needle of ['<main class="window-body">', '<meta name="description"', 'id="start-button"', 'id="start-menu"', '<script src="/shell.js">', 'data-win="min"']) {
    assert(verifyHtml.includes(needle), `verify page is missing ${needle}`);
  }

  // Guard: /api/status reports dollar anchors as contract identities; the
  // readout must name them, never stringify the object.
  assert(await page.evaluate(() => anchorNames([{ address: "0x5fc5", symbol: "USDG", decimals: 6 }, "USDC"])) === "USDG/USDC", "anchor names must render from contract identities");
  assert(!(await page.locator("body").innerText()).includes("[object Object]"), "page rendered an object as text");

  // Accessibility floor: WCAG AA contrast on the dimmest console text and
  // 24px targets on the window controls.
  const contrast = await page.evaluate(() => {
    const lum = (css) => { const [r, g, b] = css.match(/\d+/g).map(Number).map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
    const ratio = (el, bgEl) => { const fg = lum(getComputedStyle(el).color), bg = lum(getComputedStyle(bgEl).backgroundColor); return (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05); };
    const console98 = document.querySelector(".window-body.console");
    // Tabs paint their own surface, so measure text against the tab's own
    // background (walking up past transparent layers), not the console behind it.
    const surface = (el) => { for (let n = el; n; n = n.parentElement) { const c = getComputedStyle(n).backgroundColor; if (!/rgba\(.*,\s*0\)$|transparent/.test(c)) return n; } return document.body; };
    const tabRatios = {};
    for (const [state, sel] of [["idle", ".tab:not(.is-active)"], ["active", ".tab.is-active"]]) {
      const tab = document.querySelector(sel);
      for (const [part, partSel] of [["title", ".tab-copy strong"], ["index", ".tab-index"], ["hint", ".tab-copy small"]]) tabRatios[`tab ${state} ${part}`] = ratio(tab.querySelector(partSel), surface(tab));
    }
    return { subhead: ratio(document.querySelector("#tape-subhead"), console98), ...tabRatios, feed: ratio(document.querySelector("#feed-note"), document.querySelector(".statusbar")) };
  });
  for (const [name, ratio] of Object.entries(contrast)) assert(ratio >= 4.5, `${name} contrast ${ratio.toFixed(2)} < 4.5`);
  const minBox = await page.locator('#tape-window [data-win="min"]').boundingBox();
  assert(minBox.width >= 24 && minBox.height >= 24, `title button target ${minBox.width}x${minBox.height} < 24`);

  // Start menu is keyboard-operable: opening moves focus in, arrows move, Escape returns focus.
  await page.locator("#start-button").click();
  assert(await page.evaluate(() => document.activeElement?.closest("#start-menu") !== null), "opening the Start menu must move focus into it");
  await page.keyboard.press("ArrowDown");
  const focusedIndex = await page.evaluate(() => [...document.querySelectorAll("#start-menu a")].indexOf(document.activeElement));
  assert(focusedIndex === 1, `ArrowDown should focus the second item, focused index ${focusedIndex}`);
  await page.keyboard.press("Escape");
  assert(await page.evaluate(() => document.activeElement?.id) === "start-button", "Escape must return focus to Start");

  // The verify pages share the shell: the Start menu must start closed there
  // too (verify.css has no rule of its own, so the shell CSS has to hide it).
  await page.goto(`${BASE}/verify`, { waitUntil: "networkidle" });
  assert(await page.locator("#start-menu").isHidden(), "Start menu must be closed on the verify page");
  assert(/^\d\d:\d\d:\d\d NYC$/.test(await page.locator("#clock").innerText()), "verify page tray must show the clock");
  await page.locator("#start-button").click();
  assert(await page.locator("#start-menu").isVisible(), "Start menu opens on the verify page");
  await page.keyboard.press("Escape");
  await page.goto(BASE, { waitUntil: "networkidle" });
  await page.waitForSelector("#tape-body tr");

  const robots = await fetch(`${BASE}/robots.txt`);
  assert(robots.status === 200 && /text\/plain/.test(robots.headers.get("content-type")) && /User-agent/.test(await robots.text()), "robots.txt must be served as text");
  const llms = await fetch(`${BASE}/llms.txt`);
  assert(llms.status === 200 && /^# /.test(await llms.text()), "llms.txt must be served");

  await page.locator("#tape-filter").fill("stigstigstig_");
  assert(await page.locator("#tape-body tr").count() > 0, "filter removed every matching row");
  const filteredText = (await page.locator("#tape-body").innerText()).toLowerCase();
  assert(filteredText.includes("stigstigstig_"), "filter results do not include the query");
  await page.locator("#tape-filter").fill("");

  // Guard: the ticker itself opens the pair. A ticker claimed by several
  // contracts must link to the specific contract in that row, not the symbol.
  const tickers = page.locator("#tape-body .symbol-link");
  assert(await tickers.count() === await page.locator("#tape-body tr").count(),
    "not every tape row has a clickable ticker");
  const firstTicker = tickers.first();
  const href = await firstTicker.getAttribute("href");
  // Either the token contract (40 hex) or, when the row knows it, the specific
  // pool/pair id (64 hex), which is the more precise destination.
  assert(/^https:\/\/dexscreener\.com\/robinhood\/0x[0-9a-f]{40}([0-9a-f]{24})?$/i.test(href || ""),
    `ticker does not link to a dexscreener pair: ${href}`);
  assert(await firstTicker.getAttribute("target") === "_blank", "ticker link should open in a new tab");
  const rel = (await firstTicker.getAttribute("rel")) || "";
  assert(rel.includes("noopener") && rel.includes("noreferrer"),
    `ticker link needs rel=noopener noreferrer, got "${rel}"`);

  // The link must point at the row's OWN contract, which is what makes a
  // duplicated ticker safe to click.
  const firstRow = (await fetch(`${BASE}/api/tape`).then((response) => response.json()))[0];
  const expected = firstRow.pair_url || `https://dexscreener.com/robinhood/${firstRow.token}`;
  assert(href.toLowerCase() === expected.toLowerCase(),
    `ticker links to ${href} but the row's token is ${firstRow.token}`);

  await page.getByRole("tab", { name: "WHO FOLLOWED WHO" }).click();
  assert((await page.locator("#tab-panel thead").innerText()).includes("ORDER THEY BOUGHT"), "flow tab did not render");
  await page.getByRole("tab", { name: "RECENTLY OBSERVED" }).click();
  assert((await page.locator("#tab-panel thead").innerText()).includes("POOL AGE WHEN BOUGHT"), "radar tab did not render");
  await page.getByRole("tab", { name: "TREASURY" }).click();
  assert((await page.locator("#tab-panel").innerText()).includes("No platform contracts configured"), "treasury tab did not render");

  await page.keyboard.press("1");
  assert(await page.locator("[data-window='1h']").evaluate((node) => node.classList.contains("is-on")), "keyboard window shortcut failed");
  assert(await page.locator("#tape-body tr").count() <= 45, "1h window did not reduce fixture rows");

  await page.locator("#traders-body .clickable").first().click();
  assert(await page.locator("#trader-modal").isVisible(), "trader modal did not open");
  await page.keyboard.press("Escape");
  assert(await page.locator("#trader-modal").isHidden(), "trader modal did not close on Escape");

  // A time window must filter timestamps, not merely change the row cap.
  // Frozen captures use their evidence time; live data uses the current time.
  const windowPage = await browser.newPage();
  await windowPage.routeWebSocket(/\/ws$/, () => {});
  const captureTime = Math.floor(Date.now() / 1000) - 3 * 86400;
  let windowStatus = { ...status, snapshot_ts: captureTime };
  let windowTape = [60, 3600, 3601, 86401].map((age, index) => ({
    ...tape[0], id: `window-${index}`, ts: captureTime - age,
    handle: `window_${age}`, is_stock: 0,
  }));
  await windowPage.route("**/api/status", (route) => route.fulfill({ json: windowStatus }));
  await windowPage.route("**/api/tape", (route) => route.fulfill({ json: windowTape }));
  await windowPage.goto(BASE, { waitUntil: "networkidle" });
  await windowPage.locator("[data-window='1h']").click();
  assert(await windowPage.locator("#tape-body .symbol-link").count() === 2,
    "1h snapshot must include the boundary and exclude trades older than one hour");
  assert((await windowPage.locator("#tape-count").innerText()).includes("capture"),
    "snapshot window must disclose that it ends at capture time");
  await windowPage.locator("[data-window='24h']").click();
  assert(await windowPage.locator("#tape-body .symbol-link").count() === 3, "24h must exclude the older trade");
  await windowPage.locator("[data-window='all']").click();
  assert(await windowPage.locator("#tape-body .symbol-link").count() === 4, "all must include all retained rows");
  assert((await windowPage.locator("#readout").innerText()).includes("24H SNAPSHOT"),
    "changing tape windows must not relabel fixed 24h overview totals");
  await windowPage.locator("#traders-body .clickable").first().click();
  assert((await windowPage.locator("#modal-content").innerText()).includes("P/L ON SELLS · 24H SNAPSHOT"),
    "trader P/L must retain its captured window");
  windowStatus = { ...windowStatus, datasets: { ...status.datasets, tape: "live-rpc" } };
  windowTape = [{ ...windowTape[0], ts: Math.floor(Date.now() / 1000) - 60 }, ...windowTape];
  await windowPage.reload({ waitUntil: "networkidle" });
  await windowPage.locator("[data-window='1h']").click();
  assert(await windowPage.locator("#tape-body .symbol-link").count() === 1,
    "live windows must exclude old snapshot rows using the current clock");
  await windowPage.close();

  const mobile = await browser.newPage({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  await mobile.goto(BASE, { waitUntil: "networkidle" });
  await mobile.waitForSelector("#tape-body tr");
  assert(await mobile.locator("#tape-table .mobile-hide").first().isHidden(), "mobile columns were not hidden");
  assert(await mobile.locator(".key-control kbd").first().isHidden(), "mobile keyboard hints were not hidden");
  assert(await mobile.locator(".short-link").first().isVisible(), "mobile short links were not shown");
  // Touch pointers get 24px row targets; the desktop tape stays dense.
  const touchBox = await mobile.locator("#tape-body .symbol-link").first().boundingBox();
  assert(touchBox && touchBox.height >= 24, `touch target for a row link is ${touchBox?.height}px tall, need 24`);

  // Per-client limit: VERIFY_RATE_PER_MIN is pinned to 24 in the spawn env; the
  // Runs last: it drains the per-client bucket, and every browser step above
  // that touches /verify would otherwise see a 429 as a console error.
  let limited = null;
  for (let i = 0; i < 40; i += 1) { const r = await fetch(`${BASE}/api/verify/0x${"c".repeat(40)}`); if (r.status === 429) { limited = r; break; } }
  assert(limited, "per-client rate limit never engaged");
  assert(Number(limited.headers.get("retry-after")) >= 1, "429 must carry retry-after");

  // Prove the policy is enforced by the browser rather than merely advertised:
  // an injected inline script must not run, and an off-origin fetch must fail.
  const enforcement = await page.evaluate(async () => {
    window.__inlineRan = false;
    const node = document.createElement("script");
    node.textContent = "window.__inlineRan = true";
    document.body.appendChild(node);
    let offOrigin = "allowed";
    try { await fetch("https://example.com/probe"); } catch { offOrigin = "blocked"; }
    return { inlineRan: window.__inlineRan, offOrigin };
  });
  assert(enforcement.inlineRan === false, "CSP did not block an injected inline script");
  assert(enforcement.offOrigin === "blocked", "CSP did not block an off-origin fetch");

  // CSP violations surface as console errors; ignore those raised by the probes
  // above, which are the policy working.
  const unexpected = errors.filter((text) => !/Content Security Policy|example\.com/i.test(text));
  assert(unexpected.length === 0, `browser console errors: ${unexpected.join(" | ")}`);
  console.log("interaction-check: API, WebSocket, desktop, and mobile controls passed; console errors: 0");
} finally {
  if (browser) await browser.close();
  server.kill("SIGTERM");
  await new Promise((resolve) => {
    if (server.exitCode !== null || server.signalCode !== null) resolve();
    else server.once("close", resolve);
  });
}
