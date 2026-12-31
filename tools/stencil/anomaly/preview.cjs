// Run with a fresh test-only HOME, offline browser and a synthetic preview.
const assert = require("node:assert/strict");
const { pathToFileURL } = require("node:url");
const { resolve } = require("node:path");
const { performance } = require("node:perf_hooks");
const { chromium } = require(process.env.PLAYWRIGHT);
(async () => {
  const browser = await chromium.launch({
    executablePath: process.env.CHROME,
    headless: true,
    args: [
      "--disable-background-networking",
      "--disable-sync",
      "--disable-component-update",
      "--disable-default-apps",
      "--disable-extensions",
      "--no-first-run",
      "--disable-breakpad",
    ],
  });
  try {
    const context = await browser.newContext({
      offline: true,
      javaScriptEnabled: false,
      serviceWorkers: "block",
    });
    const page = await context.newPage();
    const url = pathToFileURL(resolve(process.env.PREVIEW_OUT, "index.html")).href;
    const requests = [],
      errors = [];
    page.on("request", (r) => requests.push(r.url()));
    page.on("console", (m) => {
      if (m.type() === "error") errors.push(m.text());
    });
    const measurements = [];
    for (let i = 0; i < 12; i++) {
      const start = performance.now();
      if (i) await page.reload();
      else await page.goto(url);
      await page.locator("h1").waitFor();
      measurements.push(performance.now() - start);
    }
    assert.equal(await page.locator("h1").textContent(), "Conversation");
    assert.equal(await page.locator("script,iframe,img,object,form").count(), 0);
    assert.ok((await page.locator("main").textContent()).includes("First <script>"));
    assert.equal(
      await page.locator("header").evaluate((el) => getComputedStyle(el).display),
      "flex",
      errors.join("\n"),
    );
    for (const width of [375, 1000]) {
      await page.setViewportSize({ width, height: 800 });
      assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
      await page.screenshot({
        path: resolve(process.env.PREVIEW_OUT, "../view-" + width + ".png"),
      });
    }
    assert.ok(
      requests.every(
        (u) => u === url || (u.startsWith(url.slice(0, -10) + "reader-") && u.endsWith(".css")),
      ),
    );
    assert.deepEqual(errors, []);
    const [cold, ...warm] = measurements;
    const median = warm.sort((a, b) => a - b)[Math.floor(warm.length / 2)];
    console.log({
      coldMs: cold.toFixed(1),
      medianReloadMs: median.toFixed(1),
      visits: measurements.length,
      external: 0,
    });
  } finally {
    await browser.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
