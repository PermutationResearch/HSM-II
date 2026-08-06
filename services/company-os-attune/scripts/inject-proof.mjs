#!/usr/bin/env node
/**
 * End-to-end proof that the injection path works against a real Chromium renderer.
 *
 * Stands up a stub Company OS API, launches Chrome with a loopback DevTools port, attaches
 * the sidecar with the company-os-kanban attunement, and asserts that:
 *   1. the attunement mounts,
 *   2. the credential-holding bridge answers a page-side read,
 *   3. real task data reaches the DOM,
 *   4. a live CSS edit is re-applied without a reload,
 *   5. detaching removes every trace of the injected UI.
 *
 * Run: node --import tsx/esm scripts/inject-proof.mjs
 */

import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtemp, readFile, writeFile } from "node:fs/promises";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { CdpSession, listTargets, waitForEndpoint } from "../src/cdp.js";
import { CompanyOsReadBridge } from "../src/bridge.js";
import { AttuneSession } from "../src/session.js";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ATTUNEMENT_DIR = path.resolve(HERE, "..", "attunements", "company-os-kanban");
const CHROME = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const COMPANY_ID = "11111111-1111-1111-1111-111111111111";
const CDP_PORT = 9421;

const checks = [];
function check(name, passed, detail = "") {
  checks.push({ name, passed, detail });
  console.log(`${passed ? "ok  " : "FAIL"} ${name}${detail ? ` — ${detail}` : ""}`);
}

const STUB_TASKS = {
  tasks: [
    { id: "t1", display_number: 41, title: "Wire the admission ratchet", state: "in_progress", owner_persona: "builder", priority: 7, requires_human: false, run: { status: "running" } },
    { id: "t2", display_number: 42, title: "Approve the vendor invoice", state: "waiting_admin", requires_human: true, priority: 3, run: null },
    { id: "t5", display_number: 45, title: "A task in a state the board does not know", state: "invented_state", priority: 0, run: null },
    { id: "t3", display_number: 43, title: "Draft the Q3 brief", state: "open", priority: 0, run: null },
    { id: "t4", display_number: 44, title: "Ship the retention collector", state: "done", priority: 1, run: null },
  ],
  limit: 200,
  offset: 0,
  next_offset: null,
};

const PAGE_HTML = `<!doctype html><html><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'self'; style-src 'self'; script-src 'self'">
<title>Attune host stub</title></head><body><main id="host">host app content</main></body></html>`;

function startStubApi() {
  const seen = [];
  const server = createServer((request, response) => {
    seen.push({ url: request.url, auth: request.headers.authorization ?? null });
    if (request.url === "/") {
      response.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      response.end(PAGE_HTML);
      return;
    }
    if (request.url?.startsWith(`/api/company/companies/${COMPANY_ID}/tasks`)) {
      if (request.headers.authorization !== "Bearer proof-token") {
        response.writeHead(401, { "content-type": "application/json" });
        response.end(JSON.stringify({ error: "missing bearer" }));
        return;
      }
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify(STUB_TASKS));
      return;
    }
    response.writeHead(404, { "content-type": "application/json" });
    response.end(JSON.stringify({ error: "not found" }));
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve({ server, port: server.address().port, seen }));
  });
}

async function evaluate(cdp, expression) {
  const result = await cdp.send("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (result.exceptionDetails) {
    throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
  }
  return result.result?.value;
}

async function waitFor(cdp, expression, timeoutMs = 8000) {
  const deadline = Date.now() + timeoutMs;
  let last;
  while (Date.now() < deadline) {
    last = await evaluate(cdp, expression);
    if (last) return last;
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
  return last;
}

async function main() {
  const { server, port: apiPort, seen } = await startStubApi();
  const profile = await mkdtemp(path.join(tmpdir(), "attune-proof-chrome-"));
  const stylePath = path.join(ATTUNEMENT_DIR, "style.css");
  const originalStyle = await readFile(stylePath, "utf8");

  const chrome = spawn(
    CHROME,
    [
      `--remote-debugging-port=${CDP_PORT}`,
      "--remote-allow-origins=*",
      `--user-data-dir=${profile}`,
      "--headless=new",
      "--no-first-run",
      "--no-default-browser-check",
      `http://127.0.0.1:${apiPort}/`,
    ],
    { stdio: "ignore" },
  );

  let session;
  let cdp;
  try {
    await waitForEndpoint(CDP_PORT, "127.0.0.1", 20_000);
    const bridge = new CompanyOsReadBridge({
      apiBase: `http://127.0.0.1:${apiPort}`,
      bearerToken: "proof-token",
      defaultCompanyId: COMPANY_ID,
    });
    session = new AttuneSession({
      port: CDP_PORT,
      attunementDirectory: ATTUNEMENT_DIR,
      bridge,
      watchFiles: true,
      logger: (message) => console.log(`     [attune] ${message}`),
    });
    await session.start();

    // A second, observer-only CDP connection so assertions do not ride on the sidecar's socket.
    const target = (await listTargets(CDP_PORT)).find((entry) => entry.type === "page" && entry.url.includes(String(apiPort)));
    cdp = await CdpSession.connect(target.webSocketDebuggerUrl);
    await cdp.send("Runtime.enable");

    check(
      "attunement mounts a scoped root into the host page",
      Boolean(await waitFor(cdp, `!!document.querySelector('[data-attune-root="company-os-kanban"]')`)),
    );

    // Asserts the CSS actually *applies*. An injected <style> element under `style-src 'self'`
    // is created and populated but never applied, so checking for the element would pass while
    // the attunement rendered unstyled.
    check(
      "stylesheet takes effect despite the page CSP",
      (await waitFor(
        cdp,
        `getComputedStyle(document.querySelector('[data-attune-root="company-os-kanban"] .cos-toggle')).position === 'fixed'`,
      )) === true,
    );

    check(
      "no credential is reachable from the renderer",
      (await evaluate(cdp, `JSON.stringify(window.__attune).includes('proof-token')`)) === false,
    );

    await evaluate(cdp, `document.querySelector('[data-attune-root="company-os-kanban"] .cos-toggle').click()`);

    const cardCount = await waitFor(
      cdp,
      `document.querySelectorAll('[data-attune-root="company-os-kanban"] .cos-card').length`,
    );
    check(
      "bridge read reached the renderer and rendered cards",
      cardCount === STUB_TASKS.tasks.length,
      `${cardCount} cards, expected ${STUB_TASKS.tasks.length}`,
    );

    const authSeen = seen.some((entry) => entry.url.includes("/tasks") && entry.auth === "Bearer proof-token");
    check("sidecar attached the bearer token on the API call", authSeen);

    const columnCounts = await evaluate(
      cdp,
      `Array.from(document.querySelectorAll('[data-attune-root="company-os-kanban"] .cos-column-head')).map(el => el.textContent)`,
    );
    // Columns mirror src/company_os/board.rs. The trailing "Other" column is the point: a state
    // the board does not know must stay VISIBLE, because the previous behaviour — folding it into
    // an anonymous "in other states" count — silently hid waiting_admin, the state that means a
    // task is waiting on a human.
    check(
      "tasks land in the right Kanban columns, unknown states stay visible",
      JSON.stringify(columnCounts) ===
        JSON.stringify([
          "Backlog1",
          "In progress1",
          "Awaiting review1",
          "Blocked0",
          "Done1",
          "Other · invented_state1",
        ]),
      JSON.stringify(columnCounts),
    );

    // A long board used to render its cards OUTSIDE the column boxes: the grid's implicit row
    // was stretched to the scroll container, so column backgrounds and separators stopped at the
    // fold and the rest scrolled over bare panel, headers included. These two computed values
    // are what keep that fixed; assert them rather than the symptom, which needs a tall board.
    const scrollLayout = await evaluate(
      cdp,
      `JSON.stringify({
         rows: getComputedStyle(document.querySelector('[data-attune-root="company-os-kanban"] .cos-columns')).gridAutoRows,
         head: getComputedStyle(document.querySelector('[data-attune-root="company-os-kanban"] .cos-column-head')).position,
       })`,
    );
    const layout = JSON.parse(scrollLayout);
    check(
      "columns size to content and headers stay pinned when scrolled",
      layout.rows === "max-content" && layout.head === "sticky",
      scrollLayout,
    );

    const humanBadge = await evaluate(
      cdp,
      `!!document.querySelector('[data-attune-root="company-os-kanban"] .cos-badge.cos-human')`,
    );
    check("requires_human is surfaced as a badge", humanBadge === true);

    // Live edit: change the CSS on disk and confirm the watcher re-applies without a reload.
    await writeFile(stylePath, `${originalStyle}\n[data-attune-root="company-os-kanban"] .cos-toggle { outline: 3px solid rgb(1, 2, 3); }\n`);
    const outline = await waitFor(
      cdp,
      `getComputedStyle(document.querySelector('[data-attune-root="company-os-kanban"] .cos-toggle')).outlineColor === 'rgb(1, 2, 3)'`,
    );
    check("saving the CSS re-applies live without a page reload", outline === true);

    await session.stop();
    session = undefined;
    const removed = await waitFor(
      cdp,
      `!document.querySelector('[data-attune-root="company-os-kanban"]') && !document.getElementById('attune-style-company-os-kanban')`,
    );
    check("detaching removes the injected DOM and stylesheet", removed === true);
  } finally {
    await writeFile(stylePath, originalStyle);
    if (session) await session.stop().catch(() => {});
    cdp?.close();
    chrome.kill("SIGTERM");
    server.close();
    await rm(profile, { recursive: true, force: true }).catch(() => {});
  }

  const failed = checks.filter((entry) => !entry.passed);
  console.log(`\n${checks.length - failed.length}/${checks.length} checks passed`);
  if (failed.length > 0) process.exitCode = 1;
}

main().catch((error) => {
  console.error(`inject-proof failed: ${error?.stack ?? error}`);
  process.exitCode = 1;
});
