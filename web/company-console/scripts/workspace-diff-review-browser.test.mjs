import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const TWO_FILE_PATCH = `diff --git a/app/first.ts b/app/first.ts
--- a/app/first.ts
+++ b/app/first.ts
@@ -1 +1 @@
-export const state = "draft";
+export const state = "reviewed";
diff --git a/app/second.ts b/app/second.ts
--- a/app/second.ts
+++ b/app/second.ts
@@ -1 +1 @@
-export const ready = false;
+export const ready = true;
`;

test("browser smoke: local diff review supports bounded states, keyboard file navigation, and reduced motion", {
  skip: !baseUrl || !chromeExecutable,
  timeout: 30_000,
}, async () => {
  const browser = await chromium.launch({ headless: true, executablePath: chromeExecutable });
  const context = await browser.newContext({
    viewport: { width: 390, height: 900 },
    reducedMotion: "reduce",
  });
  const page = await context.newPage();
  const logs = [];
  const externalRequests = [];
  const origin = new URL(baseUrl).origin;

  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type())) logs.push(`${message.type()}: ${message.text()}`);
  });
  page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
  });

  try {
    await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/review`, {
      waitUntil: "domcontentloaded",
      timeout: 15_000,
    });

    const textarea = page.getByLabel("Local unified patch input");
    await textarea.waitFor();
    assert.equal(await textarea.inputValue(), "");
    assert.ok(await page.getByText("Paste a bounded local unified patch").count());

    await textarea.fill("not a patch");
    assert.ok(await page.getByText("This text is not a complete unified patch.").count());

    await textarea.fill(TWO_FILE_PATCH);
    const firstFile = page.getByRole("button", { name: "app/first.ts" });
    const secondFile = page.getByRole("button", { name: "app/second.ts" });
    await secondFile.waitFor();
    assert.equal(await firstFile.getAttribute("aria-current"), "page");

    // The @pierre/diffs renderer paints into a <diffs-container> shadow root and
    // resolves highlighting through a bundled-theme loader. A misconfigured theme
    // (e.g. a bare "dark" name with no loader) rejects silently and leaves the
    // body blank while every surrounding control still renders — so assert the
    // diff body actually paints highlighted content, not just that the shell exists.
    const painted = await page
      .waitForFunction(() => {
        const pre = document
          .querySelector('[aria-label="Unified local patch preview"] diffs-container')
          ?.shadowRoot?.querySelector("pre");
        if (!pre) return null;
        const text = pre.textContent ?? "";
        return /draft|reviewed/.test(text) && pre.querySelectorAll("span[style]").length > 0
          ? { textLength: text.trim().length, highlighted: pre.querySelectorAll("span[style]").length }
          : null;
      }, { timeout: 10_000 })
      .then((handle) => handle.jsonValue());
    assert.ok(painted.textLength > 0, "unified diff body must paint the patch content");
    assert.ok(painted.highlighted > 0, "unified diff body must be syntax highlighted");

    await secondFile.focus();
    assert.equal(await page.evaluate(() => document.activeElement?.textContent), "app/second.ts");
    await page.keyboard.press("Enter");
    assert.equal(await secondFile.getAttribute("aria-current"), "page");

    await page.getByRole("tab", { name: "Split" }).click();
    assert.ok(await page.getByLabel("Split local patch preview").count());
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
      0,
    );
    assert.deepEqual(externalRequests, []);
    assert.deepEqual(logs, []);
  } finally {
    await browser.close();
  }
});
