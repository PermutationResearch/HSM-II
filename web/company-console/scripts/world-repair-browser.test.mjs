import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");
const base = process.env.HSM_CONSOLE_URL;
const chrome = process.env.HSM_CHROME_EXECUTABLE;
const company = "11111111-1111-4111-8111-111111111111";
const builder = "22222222-2222-4222-8222-222222222222";
const episode = "33333333-3333-4333-8333-333333333333";
// Real production page; every API boundary is a local fixture. No provider or
// live company mutation occurs. Backend authority is tested separately in PG.
test("repair UI requires reviewed enrollment and preserves unattended grant on pause", { skip: !base || !chrome, timeout: 120_000 }, async () => {
  assert.equal(new URL(base).hostname, "127.0.0.1", "proof must stay local");
  const browser = await chromium.launch({ executablePath: chrome, headless: true });
  const context = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await context.newPage();
  let enrollment = null;
  const writes = [];
  const errors = [];
  page.on("pageerror", error => errors.push(error.message));
  const json = (route, body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
  await page.route("**/*", async route => {
    const request = route.request();
    const url = new URL(request.url());
    if (url.origin !== new URL(base).origin) return route.abort();
    if (!url.pathname.startsWith("/api/")) return route.continue();
    const path = url.pathname;
    if (request.method() !== "GET") {
      const body = request.postDataJSON();
      writes.push({ path, body });
      if (path.endsWith("/repair-enrollment")) enrollment = { ...body, decision_receipt_id: "review-receipt" };
      return json(route, { enrollment, ok: true });
    }
    if (path === "/api/human-access/memberships") return json(route, { companies: [{ id: company, display_name: "Local repair proof", slug: "local-proof" }] });
    if (path === "/api/company-session") return json(route, { active: true, company_id: company, principal: "proof-owner", role: "owner" });
    if (path.endsWith("/health")) return json(route, { postgres_configured: true, postgres_ok: true });
    if (path.endsWith("/repair-enrollment")) return json(route, { enrollment });
    if (path.endsWith("/repairs/intake")) return json(route, { incidents: [], has_more: false });
    if (path.endsWith("/repairs")) return json(route, { repairs: [{ id: episode, name: "invoice-total", stage: "accepted", occurrence_count: 2, generation: 1, failed_version_id: "old-version", candidate_version_id: "candidate-version", task_id: "task-proof", bead_id: "repair-proof", verification_id: "verification-proof", verifier_run_id: "verifier-proof" }], has_more: false });
    if (path.endsWith(`/repairs/${episode}`)) return json(route, { occurrences: [{ source_event_id: "failure-proof", disposition: "eligible" }], verifications: [{ id: "verification-proof", passed: false, report_sha256: "a".repeat(64) }] });
    return json(route, { definitions: [], versions: [], events: [], entries: [], agents: [], tasks: [], projects: [], companies: [] });
  });
  try {
    await page.goto(`${base}/workspace/world#world-repairs`, { waitUntil: "domcontentloaded" });
    const policy = page.getByRole("region", { name: "Repair enrollment" });
    await policy.getByRole("button", { name: "Enroll repair worker" }).click();
    assert.equal(await policy.getByRole("checkbox").count(), 3);
    for (const checkbox of await policy.getByRole("checkbox").all()) assert.equal(await checkbox.isChecked(), false);
    await policy.getByLabel("Workspace ID", { exact: true }).fill("workspace-proof");
    await policy.getByLabel("Ledger path", { exact: true }).fill("/local-proof/.beads");
    await policy.getByLabel("Builder agent ID", { exact: true }).fill(builder);
    await policy.getByLabel("Observe failures", { exact: true }).check();
    await policy.getByLabel("Publish tracked repair work", { exact: true }).check();
    await policy.getByLabel("Allow unattended builders under this reviewed policy", { exact: true }).check();
    assert.equal(writes.length, 0, "editing cannot grant authority before Save");
    await policy.getByRole("button", { name: "Save reviewed policy" }).click();
    await policy.getByRole("button", { name: "Review enrollment" }).waitFor();
    assert.deepEqual(writes[0].body, { workspace_id: "workspace-proof", ledger_path: "/local-proof/.beads", observe: true, publish: true, unattended: true, builder_agent_id: builder });
    await policy.getByRole("button", { name: "Review enrollment" }).click();
    await policy.getByLabel("Publish tracked repair work", { exact: true }).uncheck();
    await policy.getByRole("button", { name: "Save reviewed policy" }).click();
    await policy.getByText(/Publication paused/).waitFor();
    assert.equal(writes[1].body.unattended, true);
    assert.equal(writes[1].body.publish, false);
    const repair = page.getByRole("article", { name: "Repair invoice-total" });
    await repair.getByText("Accepted; verification required", { exact: true }).waitFor();
    await repair.getByRole("button", { name: "Inspect evidence" }).click();
    await repair.getByText("failure-proof", { exact: true }).waitFor();
    await repair.getByText(/Report.*verification-proof.*Failed/).waitFor();
    assert.equal(await repair.getByRole("button", { name: "Approve another repair attempt" }).isEnabled(), false);
    const dependencyReview = repair.getByRole("checkbox");
    assert.equal(await dependencyReview.isChecked(), false);
    await repair.getByLabel("Review note for invoice-total").fill("Reviewed dependency change");
    await dependencyReview.check();
    await Promise.all([page.waitForResponse(response => response.url().endsWith(`/repairs/${episode}/retry`)), repair.getByRole("button", { name: "Approve another repair attempt" }).click()]);
    assert.deepEqual(writes.at(-1).body, { note: "Reviewed dependency change", rebase_dependencies: true });
    await repair.getByRole("button", { name: "Verify accepted repair" }).click();
    await page.waitForTimeout(100);
    assert.equal(writes.at(-1).path.endsWith("/verification"), true);
    assert.deepEqual(errors, []);
  } finally { await context.close(); await browser.close(); }
});
