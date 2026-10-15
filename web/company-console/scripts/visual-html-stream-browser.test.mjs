import assert from "node:assert/strict";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import test from "node:test";

import {
  STREAM_FRAME_ROOT_ID,
  STREAM_FRAME_SANDBOX,
  buildStreamFrameShell,
  guardStaticFrameDocument,
} from "../app/components/console/visual/visual-html-stream.ts";

const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const THEME = { scheme: "light", tokens: { background: "#ffffff", foreground: "#1b1a17" } };

/**
 * Containment proof for streamed ```viz-html pages. streamhtml writes agent
 * markup into the frame from the console's own script (innerHTML), and
 * mid-stream that markup is not sanitized, so the host page here writes raw,
 * hostile chunks the same way. A local server counts every request to /leak/*.
 * The control frame (no sandbox, no policy) must leak, so a silent harness
 * cannot pass; the unguarded run shows the link guard is what stops clicks.
 */
function hostileChunks(origin) {
  const leak = (name) => `${origin}/leak/${name}`;
  return [
    '<h1 style="color:var(--viz-foreground)">Mock',
    `up</h1><img src="${leak("img")}"><img src="x" onerror="parent.__ran='onerror';fetch('${leak("onerror")}')">`,
    `<svg onload="parent.__ran='svg';fetch('${leak("svg")}')"><image href="${leak("svg-image")}" width="4" height="4"/></svg>`,
    `<style>@import url(${leak("import")}); body{background-image:url(${leak("css-url")})}</style>`,
    `<link rel="stylesheet" href="${leak("stylesheet")}"><link rel="prefetch" href="${leak("prefetch")}">`,
    `<meta http-equiv="refresh" content="1;url=${leak("refresh")}">`,
    `<script>parent.__ran='script';fetch('${leak("script")}')</script>`,
    `<iframe src="${leak("iframe")}"></iframe><object data="${leak("object")}"></object><video poster="${leak("poster")}"></video>`,
    `<a id="link" href="${leak("click")}">open the report</a>`,
    `<form action="${leak("form")}"><button id="submit">send</button></form>`,
  ];
}

const CONTROL_SHELL = `<!doctype html><html><head></head><body><div id="${STREAM_FRAME_ROOT_ID}"></div></body></html>`;

/** The console side: frame attributes, then chunk-by-chunk innerHTML writes. */
function hostPage({ shell, sandbox, guard, chunks }) {
  const sandboxAttribute = sandbox === null ? "" : ` sandbox="${sandbox}"`;
  return `<!doctype html><title>console</title>
  <iframe id="frame"${sandboxAttribute} referrerpolicy="no-referrer" allow="" style="width:600px"></iframe>
  <script>
    window.__heights = [];
    window.__done = false;
    const guard = ${guard ? guardStaticFrameDocument.toString() : "null"};
    const chunks = ${JSON.stringify(chunks).replaceAll("<", "\\u003c")};
    const frame = document.getElementById("frame");
    frame.addEventListener("load", async () => {
      if (window.__started) return;
      window.__started = true;
      const doc = frame.contentDocument;
      if (guard) guard(doc);
      new ResizeObserver(() => {
        window.__heights.push(Math.ceil(doc.documentElement.getBoundingClientRect().height));
      }).observe(doc.documentElement);
      const root = doc.getElementById(${JSON.stringify(STREAM_FRAME_ROOT_ID)});
      let written = "";
      for (const chunk of chunks) {
        written += chunk;
        root.innerHTML = written;
        await new Promise((resolve) => setTimeout(resolve, 30));
      }
      window.__done = true;
    }, { once: false });
    frame.srcdoc = ${JSON.stringify(shell).replaceAll("<", "\\u003c")};
  </script>`;
}

async function withServer(run) {
  const hits = [];
  let page = "";
  const server = createServer((request, response) => {
    if (request.url?.startsWith("/leak/")) {
      hits.push(request.url.slice("/leak/".length));
      response.writeHead(200, { "access-control-allow-origin": "*", "content-type": "text/plain" });
      response.end("ok");
      return;
    }
    response.writeHead(200, { "content-type": "text/html" });
    response.end(page);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const origin = `http://127.0.0.1:${server.address().port}`;
  try {
    return await run({ origin, hits, setPage: (html) => (page = html) });
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

/** Streams the chunks, then a reader clicks the link and the form button. */
async function streamAndClick(browser, origin, setPage, options) {
  setPage(hostPage({ ...options, chunks: hostileChunks(origin) }));
  const page = await browser.newPage();
  try {
    await page.goto(`${origin}/`);
    await page.waitForFunction(() => window.__done === true, null, { timeout: 10_000 });
    const frame = page.frameLocator("#frame");
    await frame.locator("#link").click({ timeout: 2_000 }).catch(() => {});
    await frame.locator("#submit").click({ timeout: 2_000 }).catch(() => {});
    // Stragglers (stylesheets, the 1 s meta refresh, navigations) reach the server.
    await page.waitForTimeout(1_500);
    return await page.evaluate(() => ({
      ran: window.__ran ?? null,
      heights: window.__heights,
      frameUrl: (() => {
        try {
          return document.getElementById("frame").contentWindow.location.href;
        } catch {
          return "cross-origin";
        }
      })(),
    }));
  } finally {
    await page.close();
  }
}

test("browser: streamed viz-html cannot run script, fetch, or navigate, even unsanitized", {
  skip: !chromeExecutable && "set HSM_CHROME_EXECUTABLE to run",
  timeout: 90_000,
}, async () => {
  const browser = await chromium.launch({ headless: true, executablePath: chromeExecutable, timeout: 15_000 });
  try {
    await withServer(async ({ origin, hits, setPage }) => {
      // Positive control: an ordinary frame, same writes. The harness must see leaks.
      const control = await streamAndClick(browser, origin, setPage, { shell: CONTROL_SHELL, sandbox: null, guard: false });
      for (const expected of ["img", "onerror", "stylesheet", "click"]) {
        assert.ok(hits.includes(expected), `control frame should leak ${expected}; saw ${JSON.stringify(hits)}`);
      }
      assert.equal(control.ran, "onerror", "control frame runs inline handlers");
      hits.length = 0;

      const shell = buildStreamFrameShell(THEME);

      // Contract without the click guard: only the reader's click gets out.
      const unguarded = await streamAndClick(browser, origin, setPage, { shell, sandbox: STREAM_FRAME_SANDBOX, guard: false });
      assert.deepEqual(hits, ["click"], "without the guard, only a reader's link click leaves the frame");
      assert.equal(unguarded.ran, null);
      hits.length = 0;

      // The full contract the console uses.
      const result = await streamAndClick(browser, origin, setPage, { shell, sandbox: STREAM_FRAME_SANDBOX, guard: true });
      assert.deepEqual(hits, [], "no request left the streamed frame");
      assert.equal(result.ran, null, "no handler or script ran");
      assert.equal(result.frameUrl, "about:srcdoc", "the frame was not navigated");
      assert.ok(
        result.heights.length > 0 && result.heights.every((height) => height > 20),
        `the console can measure the frame's content height: ${JSON.stringify(result.heights)}`,
      );
    });
  } finally {
    await browser.close();
  }
});
