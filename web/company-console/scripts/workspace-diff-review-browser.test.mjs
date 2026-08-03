import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const IDS = {
  company: "11111111-1111-4111-8111-111111111111",
  task: "22222222-2222-4222-8222-222222222222",
  run: "33333333-3333-4333-8333-333333333333",
  artifact: "44444444-4444-4444-8444-444444444444",
};

const PATCH = `diff --git a/app/example.ts b/app/example.ts
--- a/app/example.ts
+++ b/app/example.ts
@@ -1 +1 @@
-export const state = "draft";
+export const state = "reviewed";
`;

const artifact = {
  id: IDS.artifact,
  company_id: IDS.company,
  publication_request_id: "55555555-5555-4555-8555-555555555555",
  repository_id: "66666666-6666-4666-8666-666666666666",
  repository_generation: 1,
  task_id: IDS.task,
  run_id: IDS.run,
  agent_id: "review-agent",
  workspace_generation: 7,
  workspace_slug: "review-workspace",
  backend: "git",
  root_content_digest: "f".repeat(64),
  vcs_commit_id: "c".repeat(40),
  vcs_change_id: null,
  patch: PATCH,
  patch_digest: "a".repeat(64),
  changed_file_proof: {},
  changed_file_proof_key: "b".repeat(64),
  workspace_capability_fingerprint: "9".repeat(64),
  files: [{
    path: "app/example.ts",
    file_lease_agent_id: "worker-1",
    disposition: "text",
    file_digest: "d".repeat(64),
    file_lease_generation: 3,
    file_lease_fence_digest: "e".repeat(64),
    anchor_len: 64,
    line_anchors: ["1".repeat(64)],
  }],
};

test("browser smoke: governed review loads proof, refuses unsupported selection, and retries one idempotent annotation", {
  skip: !baseUrl || !chromeExecutable,
  timeout: 60_000,
}, async () => {
  const browser = await chromium.launch({ headless: true, executablePath: chromeExecutable });
  const context = await browser.newContext({ viewport: { width: 390, height: 900 }, reducedMotion: "reduce" });
  const page = await context.newPage();
  const logs = [];
  const externalRequests = [];
  const annotationBodies = [];
  let serverAnnotations = [];
  const origin = new URL(baseUrl).origin;

  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type())) logs.push(`${message.type()}: ${message.text()}`);
  });
  page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
  });
  await page.route((url) => url.pathname === "/api/company/companies", async (route) => {
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ companies: [] }) });
  });
  await page.route((url) => url.pathname.includes(`/review-artifacts/${IDS.artifact}`), async (route) => {
    if (route.request().method() === "GET") {
      if (new URL(route.request().url()).pathname.endsWith("/annotations")) {
        await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ annotations: serverAnnotations, authority: "annotation_only" }) });
      } else {
        await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify({ artifact }) });
      }
      return;
    }
    const body = route.request().postDataJSON();
    annotationBodies.push(body);
    if (annotationBodies.length === 1) {
      await route.fulfill({ status: 503, contentType: "application/json", body: JSON.stringify({ error: "transient broker readback failure" }) });
      return;
    }
    serverAnnotations = [{
      id: "77777777-7777-4777-8777-777777777777",
      review_artifact_id: IDS.artifact,
      author_idempotency_key: body.author_idempotency_key,
      principal: "reviewer",
      lifecycle: "submitted",
      path: "app/example.ts",
      file_digest: "d".repeat(64),
      start_line: 1,
      end_line: 1,
      comment: "Rotate [redacted] before merging.",
      delivery: { state: "not_delivered" },
      authority: "annotation_only",
    }];
    await route.fulfill({
      status: 201,
      contentType: "application/json",
      body: JSON.stringify({
        annotation: { id: "77777777-7777-4777-8777-777777777777", review_artifact_id: IDS.artifact, lifecycle: "submitted", path: "app/example.ts", file_digest: "d".repeat(64), start_line: 1, end_line: 1, created: true, transitioned: true, authority: "annotation_only" },
        governance: { scope: "company_os:tasks", principal: "reviewer", approval_authority: false, task_mutation_authority: false },
      }),
    });
  });

  try {
    const query = new URLSearchParams({ companyId: IDS.company, taskId: IDS.task, runId: IDS.run, artifactId: IDS.artifact });
    await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/review?${query}`, { waitUntil: "domcontentloaded", timeout: 15_000 });

    await page.getByText("broker-authoritative").waitFor({ timeout: 10_000 });
    const collapseNavigation = page.getByRole("button", { name: "Collapse workspace navigation" });
    await collapseNavigation.focus();
    await page.keyboard.press("Enter");
    await page.getByLabel("Workspace navigation collapsed").waitFor({ timeout: 5_000 });
    assert.ok(await page.getByText("Select a contiguous additions-side line range").count());
    assert.equal(await page.getByLabel("Review annotation comment").isDisabled(), true);

    const painted = await page.waitForFunction(() => {
      const pre = document.querySelector('[aria-label="Unified broker patch preview"] diffs-container')?.shadowRoot?.querySelector("pre");
      return pre && /draft|reviewed/.test(pre.textContent ?? "") ? true : null;
    }, { timeout: 10_000 });
    assert.equal(await painted.jsonValue(), true);

    await page.evaluate(() => {
      const root = document.querySelector('[aria-label="Unified broker patch preview"] diffs-container')?.shadowRoot;
      const number = root?.querySelector('[data-column-number="1"][data-line-type="change-addition"]');
      if (!(number instanceof HTMLElement)) throw new Error("addition line number not rendered");
      number.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, composed: true, pointerId: 1, button: 0 }));
      number.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, composed: true, pointerId: 1, button: 0 }));
    });
    await page.getByText("Exact additions-side proof selected.").waitFor({ timeout: 5_000 });
    await page.getByLabel("Review annotation comment").fill("Rotate sk_live_1234567890abcdefghijklmnop before merging.");
    await page.getByRole("button", { name: "Submit annotation" }).click();
    await page.getByText("transient broker readback failure").waitFor({ timeout: 5_000 });
    await page.getByRole("button", { name: "Retry annotation" }).click();
    await page.getByText(/Submitted inert annotation/).waitFor({ timeout: 5_000 });
    assert.equal(annotationBodies.length, 2);
    assert.equal(annotationBodies[0].author_idempotency_key, annotationBodies[1].author_idempotency_key);
    assert.equal(annotationBodies[0].submission_idempotency_key, annotationBodies[1].submission_idempotency_key);
    assert.equal(annotationBodies[0].side, "additions");

    await page.reload({ waitUntil: "domcontentloaded" });
    await page.getByText("Rotate [redacted] before merging.").waitFor({ timeout: 10_000 });
    assert.equal(await page.getByText("Prepare canonical delivery").count(), 1);
    assert.equal(await page.getByText(/No durable annotations/).count(), 0);
    assert.equal(await page.getByText(/sk_live_/).count(), 0);
    assert.equal(
      await page.getByRole("link", { name: "Open governed approvals" }).getAttribute("href"),
      `/workspace/approvals?focus=${IDS.task}`,
      "approval/reject must re-enter governance correlated to the reviewed artifact task",
    );

    await page.getByRole("tab", { name: "Split" }).click();
    assert.ok(await page.getByLabel("Split broker patch preview").count());
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth), 0);
    assert.deepEqual(externalRequests, []);
    assert.equal(logs.filter((entry) => entry.includes("status of 503")).length, 1, "the deliberate transient refusal should be visible once");
    assert.deepEqual(logs.filter((entry) => !entry.includes("status of 503")), []);
  } finally {
    await browser.close();
  }
});
