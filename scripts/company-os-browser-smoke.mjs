#!/usr/bin/env node
import { mkdir, writeFile } from "node:fs/promises";
import path from "node:path";
import { createRequire } from "node:module";

const requireFromConsole = createRequire(new URL("../web/company-console/package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

function argValue(name, fallback = "") {
  const index = process.argv.indexOf(name);
  if (index === -1) return fallback;
  return process.argv[index + 1] ?? fallback;
}

const baseUrl = argValue("--base", process.env.HSM_COMPANY_CONSOLE_URL ?? "http://127.0.0.1:3050").replace(/\/$/, "");
const reportPath = argValue("--report", "");
const width = Number.parseInt(argValue("--width", "390"), 10);
const height = Number.parseInt(argValue("--height", "900"), 10);
const paths = (argValue("--paths", "/workspace/start,/workspace/dashboard,/workspace/beads,/workspace/approvals,/workspace/runs")
  .split(",")
  .map((entry) => entry.trim())
  .filter(Boolean));

function trimText(value, limit = 240) {
  return String(value ?? "").replace(/\s+/g, " ").trim().slice(0, limit);
}

const chromiumChannel = process.env.PLAYWRIGHT_CHROMIUM_CHANNEL?.trim();
const browser = await chromium.launch({
  headless: true,
  ...(chromiumChannel ? { channel: chromiumChannel } : {}),
});
const context = await browser.newContext({
  viewport: { width, height },
  deviceScaleFactor: 1,
  isMobile: true,
});

const results = [];

try {
  for (const routePath of paths) {
    const page = await context.newPage();
    const logs = [];
    page.on("console", (message) => {
      if (["error", "warning"].includes(message.type())) {
        logs.push({ type: message.type(), text: trimText(message.text()) });
      }
    });
    page.on("pageerror", (error) => {
      logs.push({ type: "pageerror", text: trimText(error?.message ?? error) });
    });

    const url = `${baseUrl}${routePath.startsWith("/") ? routePath : `/${routePath}`}`;
    try {
      await page.goto(url, { waitUntil: "networkidle", timeout: 30_000 });
    } catch (error) {
      logs.push({ type: "goto", text: trimText(error?.message ?? error) });
    }

    await page.waitForTimeout(500);
    const metrics = await page.evaluate(() => {
      const viewportWidth = document.documentElement.clientWidth;
      const scrollWidth = document.documentElement.scrollWidth;
      const offenders = [...document.querySelectorAll("body *")]
        .map((element) => {
          const rect = element.getBoundingClientRect();
          return {
            tag: element.tagName.toLowerCase(),
            className: String(element.className ?? "").slice(0, 120),
            text: String(element.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 90),
            left: Math.round(rect.left),
            right: Math.round(rect.right),
            width: Math.round(rect.width),
          };
        })
        .filter((entry) => entry.right > viewportWidth + 2 || entry.left < -2)
        .sort((a, b) => (b.right - viewportWidth) - (a.right - viewportWidth))
        .slice(0, 8);
      return {
        viewportWidth,
        scrollWidth,
        overflow: Math.max(0, scrollWidth - viewportWidth),
        offenders,
      };
    });

    const pass = metrics.overflow === 0 && logs.length === 0;
    results.push({ path: routePath, url, pass, logs, ...metrics });
    await page.close();
  }
} finally {
  await browser.close();
}

const summary = {
  schema: "company_os.browser_smoke.v1",
  generated_at: new Date().toISOString(),
  baseUrl,
  viewport: { width, height },
  pass: results.every((result) => result.pass),
  results,
};

if (reportPath) {
  await mkdir(path.dirname(reportPath), { recursive: true });
  await writeFile(reportPath, `${JSON.stringify(summary, null, 2)}\n`);
}

console.log(JSON.stringify(summary, null, 2));
if (!summary.pass) process.exit(1);
