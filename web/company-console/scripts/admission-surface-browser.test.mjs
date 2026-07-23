import assert from "node:assert/strict";
import test from "node:test";
import { createRequire } from "node:module";

const baseUrl = process.env.HSM_CONSOLE_URL;
const chromeExecutable = process.env.HSM_CHROME_EXECUTABLE;
const chromeCdpUrl = process.env.HSM_CHROME_CDP_URL;
const requireFromConsole = createRequire(new URL("../package.json", import.meta.url));
const { chromium } = requireFromConsole("playwright");

const companyId = "11111111-1111-4111-8111-111111111111";

/**
 * Presentation proof for the Admission page's parallel-safety evidence
 * (bead hsm-agent-flywheel-operator-rollout-bat): the lease and coordination
 * projections render read-only against a controlled local Company API. Wire
 * authority, tenancy, and receipts are covered by the Rust live-PostgreSQL
 * tests; this pins what the operator actually sees.
 */
test("browser smoke: admission parallel-safety evidence renders lease and coordination projections", {
  skip: !baseUrl || (!chromeExecutable && !chromeCdpUrl),
  timeout: 30_000,
}, async () => {
  const browser = chromeCdpUrl
    ? await chromium.connectOverCDP(chromeCdpUrl, { timeout: 10_000 })
    : await chromium.launch({ headless: true, executablePath: chromeExecutable, timeout: 10_000 });
  const context = await browser.newContext({
    viewport: { width: 390, height: 900 },
    reducedMotion: "reduce",
  });
  const page = await context.newPage();
  const origin = new URL(baseUrl).origin;
  const externalRequests = [];
  const logs = [];
  const mutations = [];

  const json = (route, payload, status = 200) => route.fulfill({
    status,
    contentType: "application/json",
    body: JSON.stringify(payload),
  });

  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type())) logs.push(`${message.type()}: ${message.text()}`);
  });
  page.on("pageerror", (error) => logs.push(`pageerror: ${error.message}`));
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (url.origin !== origin && url.protocol !== "data:") externalRequests.push(request.url());
  });

  const policy = {
    configured: true,
    autonomyEnabled: false,
    killSwitch: false,
    maxConcurrentRuns: 2,
    dailyBudgetCents: 5000,
    activeCompanyRuns: 1,
    dailySpendCents: 100,
    agentRef: "codex",
    agentExists: true,
    agentMonthlyBudgetCents: 20000,
    agentMonthlySpendCents: 400,
    updatedBy: "operator",
    updatedAt: "2026-07-23T00:00:00Z",
  };
  const counts = {
    ready: 1, needs_setup: 0, running: 0, needs_human: 0, blocked: 0, reconcile: 0,
  };

  await page.route("**/api/company/**", async (route) => {
    const request = route.request();
    const { pathname } = new URL(request.url());
    const method = request.method();
    if (method !== "GET") {
      mutations.push(`${method} ${pathname}`);
      return json(route, { error: "read-only proof" }, 405);
    }
    if (pathname === "/api/company/health") {
      return json(route, { postgres_configured: true, postgres_ok: true });
    }
    if (pathname === "/api/company/companies") {
      return json(route, {
        companies: [{
          id: companyId,
          slug: "browser-proof",
          display_name: "Browser proof company",
          created_at: "2026-07-18T00:00:00Z",
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/projects`) return json(route, { projects: [] });
    if (pathname === `/api/company/companies/${companyId}/agents`) return json(route, { agents: [] });
    if (pathname === `/api/company/companies/${companyId}/tasks`) return json(route, { tasks: [] });
    if (pathname === `/api/company/companies/${companyId}/memory/artifacts`) return json(route, { artifacts: [] });
    if (pathname === `/api/company/companies/${companyId}/admission-control`) {
      return json(route, {
        schema: "company_os.admission_control.v1",
        companyId,
        generatedAt: "2026-07-23T00:00:00Z",
        agentRef: "codex",
        authority: "Company OS task admission and receipt ledger",
        policy,
        summary: { total: 1, executableNow: 1, counts },
        decisions: [{
          taskId: "55555555-5555-4555-8555-555555555555",
          beadId: "hsm-proof-1",
          title: "Browser proof task",
          priority: 60,
          taskState: "open",
          agentRef: "codex",
          state: "ready",
          primaryReasonCode: "admission_checks_current",
          nextAction: { kind: "checkout", label: "Start this work" },
          recommendation: null,
          identity: null,
        }],
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/lease-conflicts`) {
      return json(route, {
        schema: "company_os.admission_lease_conflicts.v1",
        active_exclusive: [{
          path: "src/hot.rs",
          agent_id: "coder-a",
          mode: "exclusive",
          expires_at: "2026-07-23T01:00:00Z",
        }],
        recent_conflicts: [{
          path: "src/hot.rs",
          agent_id: "coder-b",
          detail: { holder: "coder-a" },
          at: "2026-07-23T00:30:00Z",
        }],
        truncated: false,
      });
    }
    if (pathname === `/api/company/companies/${companyId}/admission-control/coordination-evidence`) {
      return json(route, {
        schema: "company_os.admission_coordination.v1",
        window_hours: 24,
        ack_deadline_minutes: 15,
        truncated: false,
        channels: [{
          channel_id: "66666666-6666-4666-8666-666666666666",
          kind: "task_thread",
          name: null,
          bead_id: "hsm-proof-1",
          messages: 5,
          distinct_senders: 2,
          head_sequence: 5,
          last_message_at: "2026-07-23T00:45:00Z",
          acked_messages: 3,
          unacked_overdue: 2,
          delivery_cursors: 1,
          max_delivery_lag: 2,
        }],
      });
    }
    return json(route, { error: `unexpected local proof request: ${method} ${pathname}` }, 404);
  });

  try {
    await page.goto(`${baseUrl.replace(/\/$/, "")}/workspace/mission-control`, {
      waitUntil: "domcontentloaded",
      timeout: 15_000,
    });
    await page.getByTestId("admission-parallel-safety").waitFor();

    const lease = page.getByTestId("admission-lease-evidence");
    await lease.getByText("src/hot.rs").first().waitFor();
    await lease.getByText(/held by coder-a until/).waitFor();
    await lease.getByText(/refused for coder-b at/).waitFor();

    const coordination = page.getByTestId("admission-coordination-evidence");
    await coordination.getByText("hsm-proof-1").waitFor();
    await coordination.getByText("2 overdue").waitFor();
    await coordination.getByText(/worst delivery lag 2/).waitFor();
    await coordination.getByText(/last 24 hours/).waitFor();
    await coordination.getByText(/15 minutes/).waitFor();

    // Advisory framing is part of the surface contract.
    await page.getByText("Chat and presence never grant authority; these views change nothing.").waitFor();

    // The evidence surface is read-only: rendering it must not issue any
    // mutation, and the page must be quiet and non-overflowing on mobile.
    assert.deepEqual(mutations, []);
    assert.deepEqual(externalRequests, []);
    assert.deepEqual(logs, []);
    assert.equal(
      await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth),
      0,
      "the mobile admission surface must not overflow horizontally",
    );
  } finally {
    await browser.close();
  }
});
